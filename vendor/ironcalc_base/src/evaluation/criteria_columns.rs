//! An index of the stored values in a column during a scalar calculation pass.
//! Repeated SUMIFS calls can reuse that traversal while each retains its own
//! criterion, sum range and order of addition.

use std::borrow::Cow;
use std::{collections::HashMap, sync::Arc};

use crate::{
    calc_result::CalcResult,
    constants::LAST_ROW,
    expressions::types::CellReferenceIndex,
    model::Model,
    types::{Cell, FormulaValue},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct CriterionColumn {
    start: CellReferenceIndex,
    last_row: i32,
}

pub(super) struct CriterionIndex(Vec<(CalcResult, Arc<[i32]>)>);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum StoredValue<'a> {
    Empty,
    Number(u64),
    Boolean(bool),
    SharedString(i32),
    Text(&'a str),
}

impl<'a> StoredValue<'a> {
    fn from_cell(cell: Option<Cow<'a, Cell>>) -> Option<Self> {
        let Some(cell) = cell else {
            return Some(Self::Empty);
        };
        if let Cow::Borrowed(Cell::CellFormula {
            v: FormulaValue::Text(text),
            ..
        }) = cell
        {
            return Some(Self::Text(text));
        }
        match cell.as_ref() {
            Cell::EmptyCell { .. } => Some(Self::Empty),
            Cell::NumberCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Number(v),
                ..
            } => Some(Self::Number(v.to_bits())),
            Cell::BooleanCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Boolean(v),
                ..
            } => Some(Self::Boolean(*v)),
            Cell::SharedString { si, .. } => Some(Self::SharedString(*si)),
            _ => None,
        }
    }

    fn to_result(self, shared_strings: &[String]) -> Option<CalcResult> {
        Some(match self {
            Self::Empty => CalcResult::EmptyCell,
            Self::Number(bits) => CalcResult::Number(f64::from_bits(bits)),
            Self::Boolean(value) => CalcResult::Boolean(value),
            Self::SharedString(index) => {
                CalcResult::String(shared_strings.get(index as usize)?.clone())
            }
            Self::Text(value) => CalcResult::String(value.to_owned()),
        })
    }
}

fn index_column(model: &Model<'_>, key: CriterionColumn) -> Option<CriterionIndex> {
    const MAX_DISTINCT_VALUES: usize = 8_192;
    let sheet = model.workbook.worksheet(key.start.sheet).ok()?;
    let mut groups = Vec::<(StoredValue<'_>, Vec<i32>)>::new();
    let mut indices = HashMap::new();
    let mut recent = [(StoredValue::Empty, usize::MAX); 2];
    for row in key.start.row..=key.last_row {
        let value = StoredValue::from_cell(sheet.cell(row, key.start.column))?;
        let index = if recent[0].0 == value && recent[0].1 != usize::MAX {
            recent[0].1
        } else if recent[1].0 == value && recent[1].1 != usize::MAX {
            recent.swap(0, 1);
            recent[0].1
        } else {
            let index = *indices.entry(value).or_insert(groups.len());
            if index == groups.len() {
                if index == MAX_DISTINCT_VALUES {
                    return None;
                }
                groups.push((value, Vec::new()));
            }
            recent[1] = recent[0];
            recent[0] = (value, index);
            index
        };
        groups[index].1.push(row);
    }
    groups
        .into_iter()
        .map(|(value, rows)| {
            Some((
                value.to_result(&model.workbook.shared_strings)?,
                Arc::from(rows),
            ))
        })
        .collect::<Option<Vec<_>>>()
        .map(CriterionIndex)
}

impl Model<'_> {
    /// Returns matching physical rows, in order, for a sufficiently long
    /// criteria column whose inputs cannot change during this scalar pass.
    pub(crate) fn cached_criteria_rows(
        &mut self,
        start: CellReferenceIndex,
        row_count: i32,
        criterion: &dyn Fn(&CalcResult) -> bool,
    ) -> Option<Arc<[i32]>> {
        const MIN_ROWS: i32 = 4_096;
        const MAX_COLUMNS: usize = 8;
        let last_row = start.row.checked_add(row_count.checked_sub(1)?)?;
        let subset = self.evaluation.subset.as_ref()?;
        if start.row < 1 || last_row > LAST_ROW || row_count < MIN_ROWS {
            return None;
        }
        let key = CriterionColumn { start, last_row };
        if !self.evaluation.criterion_columns.contains_key(&key) {
            let sheet = self.workbook.worksheet(start.sheet).ok()?;
            // Scalar inputs were already written before this pass. Only formulas
            // or their spill cells can still change while the index is in use.
            if self.evaluation.criterion_columns.len() >= MAX_COLUMNS
                || subset.iter().any(|&(sheet_index, row, column)| {
                    sheet_index == start.sheet
                        && column == start.column
                        && (start.row..=last_row).contains(&row)
                        && sheet.cell(row, column).is_some_and(|cell| {
                            cell.has_formula() || matches!(*cell, Cell::SpillCell { .. })
                        })
                })
            {
                return None;
            }
            let index = index_column(self, key);
            self.evaluation.criterion_columns.insert(key, index);
        }
        let index = self.evaluation.criterion_columns.get(&key)?.as_ref()?;
        let mut matching = index.0.iter().filter(|(value, _)| criterion(value));
        let Some((_, first)) = matching.next() else {
            return Some(Arc::from([]));
        };
        let Some((_, second)) = matching.next() else {
            return Some(Arc::clone(first));
        };
        let mut rows = Vec::with_capacity(first.len() + second.len());
        rows.extend_from_slice(first);
        rows.extend_from_slice(second);
        for (_, positions) in matching {
            rows.extend_from_slice(positions);
        }
        rows.sort_unstable();
        Some(Arc::from(rows))
    }
}
