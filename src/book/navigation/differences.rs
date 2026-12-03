use super::{
    Book, CellAreas, CellScope, GridRange, LAST_COLUMN, LAST_ROW, Result, RowBand, intersect_runs,
    push_band,
};
use ironcalc::base::{
    expressions::token::Error,
    types::{ArrayKind, Cell, SpillValue},
};
use std::{borrow::Cow, ops::RangeInclusive, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifferenceAxis {
    Rows,
    Columns,
}

#[derive(PartialEq)]
enum Content<'a> {
    Blank,
    Number(f64),
    Text(Cow<'a, str>),
    Logical(bool),
    Error(Error),
    Formula(&'a str, Option<ArrayKind>),
}

impl Content<'_> {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(left), Self::Text(right)) => {
                left.eq_ignore_ascii_case(right)
                    || left
                        .chars()
                        .flat_map(char::to_lowercase)
                        .eq(right.chars().flat_map(char::to_lowercase))
            }
            _ => self == other,
        }
    }
}

fn content<'a>(cell: Option<&Cell>, strings: &'a [String], formulas: &'a [String]) -> Content<'a> {
    // Shared formulas use relative R1C1 coordinates within the worksheet.
    let pattern = |index: i32| formulas.get(index as usize).map_or("", String::as_str);
    match cell {
        None | Some(Cell::EmptyCell { .. }) => Content::Blank,
        Some(Cell::NumberCell { v, .. }) => Content::Number(*v),
        Some(Cell::BooleanCell { v, .. }) => Content::Logical(*v),
        Some(Cell::ErrorCell { ei, .. }) => Content::Error(ei.clone()),
        Some(Cell::SharedString { si, .. }) => Content::Text(Cow::Borrowed(
            strings.get(*si as usize).map_or("", String::as_str),
        )),
        Some(Cell::CellFormula { f, .. }) => Content::Formula(pattern(*f), None),
        Some(Cell::ArrayFormula { f, kind, .. }) => {
            Content::Formula(pattern(*f), Some(kind.clone()))
        }
        Some(Cell::SpillCell { v, .. }) => match v {
            SpillValue::Number(value) => Content::Number(*value),
            SpillValue::Boolean(value) => Content::Logical(*value),
            SpillValue::Error(value) => Content::Error(value.clone()),
            SpillValue::Text(value) => Content::Text(Cow::Owned(value.clone())),
        },
    }
}

fn append_run(runs: &mut Vec<RangeInclusive<i32>>, left: i32, right: i32) {
    if left > right {
        return;
    }
    if let Some(last) = runs.last_mut()
        && *last.end() + 1 == left
    {
        *last = *last.start()..=right;
    } else {
        runs.push(left..=right);
    }
}

/// Apply corrections for stored cells to the result for an otherwise blank row.
fn difference_runs(
    baseline: &Arc<[RangeInclusive<i32>]>,
    changes: impl Iterator<Item = (i32, bool)>,
) -> Arc<[RangeInclusive<i32>]> {
    let mut changes = changes.peekable();
    if changes.peek().is_none() {
        return baseline.clone();
    }
    let mut result = Vec::new();
    for run in baseline.iter() {
        let mut left = *run.start();
        while let Some((column, include)) = changes.next_if(|&(column, _)| column < left) {
            if include {
                append_run(&mut result, column, column);
            }
        }
        let right = *run.end();
        while let Some((column, include)) = changes.next_if(|&(column, _)| column <= right) {
            if !include {
                append_run(&mut result, left, column - 1);
                left = column + 1;
            }
        }
        append_run(&mut result, left, right);
    }
    for (column, include) in changes {
        if include {
            append_run(&mut result, column, column);
        }
    }
    result.into()
}

impl Book {
    pub fn select_differences(
        &self,
        sheet: u32,
        scope: CellScope<'_>,
        active: (i32, i32),
        axis: DifferenceAxis,
    ) -> Result<CellAreas> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let area = scope.bounds(worksheet);
        area.validate()?;
        if !(1..=LAST_ROW).contains(&active.0) || !(1..=LAST_COLUMN).contains(&active.1) {
            return Err("Célula de referência fora dos limites da planilha.".into());
        }
        let data = &worksheet.sheet_data;
        let cell_content = |cell: Option<&Cell>| {
            content(
                cell,
                &self.workbook.shared_strings,
                &worksheet.shared_formulas,
            )
        };
        let compare_by_column = axis == DifferenceAxis::Columns;
        let references: Vec<_> = if compare_by_column {
            (area.left..=area.right)
                .map(|column| cell_content(data.cell(active.0, column).as_deref()))
                .collect()
        } else {
            Vec::new()
        };
        let mut nonblank_columns = Vec::new();
        for (offset, reference) in references.iter().enumerate() {
            if *reference != Content::Blank {
                let column = area.left + offset as i32;
                append_run(&mut nonblank_columns, column, column);
            }
        }
        let rectangle = [RowBand {
            rows: area.top..=area.bottom,
            columns: Arc::from([area.left..=area.right]),
        }];
        let selected = match scope {
            CellScope::Areas(areas) => areas.bands.as_slice(),
            _ => &rectangle,
        };
        let mut stored_rows = data
            .row_indices()
            .skip_while(|&row| row < area.top)
            .take_while(|&row| row <= area.bottom)
            .peekable();
        let no_columns: Arc<[RangeInclusive<i32>]> = Arc::from([]);
        let mut result = Vec::new();
        for band in selected {
            let mut first = *band.rows.start();
            let last = *band.rows.end();
            let blank_row = if compare_by_column {
                intersect_runs(&band.columns, &nonblank_columns)
            } else {
                no_columns.clone()
            };
            while stored_rows.next_if(|&row| row < first).is_some() {}
            while let Some(row) = stored_rows.next_if(|&row| row <= last) {
                push_band(&mut result, first..=row - 1, blank_row.clone());
                let row_reference = if compare_by_column {
                    Content::Blank
                } else {
                    cell_content(data.cell(row, active.1).as_deref())
                };
                let baseline = if compare_by_column {
                    &blank_row
                } else if row_reference == Content::Blank {
                    &no_columns
                } else {
                    &band.columns
                };
                let changes = band
                    .columns
                    .iter()
                    .flat_map(|run| data.cells_in_row_between(row, *run.start(), *run.end()))
                    .filter_map(|(column, cell)| {
                        let reference = if compare_by_column {
                            &references[(column - area.left) as usize]
                        } else {
                            &row_reference
                        };
                        let different = !cell_content(Some(&cell)).matches(reference);
                        (different != (*reference != Content::Blank)).then_some((column, different))
                    });
                push_band(&mut result, row..=row, difference_runs(baseline, changes));
                first = row + 1;
            }
            push_band(&mut result, first..=last, blank_row);
        }
        CellAreas::from_bands(result)
            .ok_or_else(|| "Nenhuma diferença encontrada na seleção.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::blank;

    #[test]
    fn differences_follow_the_active_axes_and_keep_separate_areas() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "1\t2\t1\n1\t2\t\n3\t2\t3")
            .unwrap();
        let area = GridRange::between((1, 1), (3, 3));
        let rows = book
            .select_differences(0, CellScope::Range(area), (2, 2), DifferenceAxis::Rows)
            .unwrap();
        assert_eq!(
            rows.coordinates().collect::<Vec<_>>(),
            [(1, 1), (1, 3), (2, 1), (2, 3), (3, 1), (3, 3)]
        );
        let separate = CellAreas::from_sorted_cells([(1, 3), (2, 2), (3, 1)].into_iter()).unwrap();
        let columns = book
            .select_differences(
                0,
                CellScope::Areas(&separate),
                (2, 2),
                DifferenceAxis::Columns,
            )
            .unwrap();
        assert_eq!(columns.coordinates().collect::<Vec<_>>(), [(1, 3), (3, 1)]);
        let one = GridRange::between((2, 2), (2, 2));
        assert!(
            book.select_differences(0, CellScope::Range(one), (2, 2), DifferenceAxis::Rows)
                .is_err()
        );
    }

    #[test]
    fn differences_compare_relative_formula_patterns_and_typed_contents() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "5\t9\n=A1+1\t=B1+1\t=5+1\t6")
            .unwrap();
        book.update_cell_with_text(0, 3, 1, "JOÃO").unwrap();
        book.update_cell_with_text(0, 3, 2, "João").unwrap();
        book.update_cell_with_text(0, 3, 3, " João").unwrap();
        book.update_cell_with_text(0, 3, 4, "JOÃO").unwrap();
        book.update_cell_with_number(0, 4, 2, 0.).unwrap();
        book.update_cell_with_text(0, 4, 3, "0").unwrap();
        book.update_cell_with_bool(0, 4, 4, false).unwrap();
        let area = GridRange::between((2, 1), (4, 4));
        let result = book
            .select_differences(0, CellScope::Range(area), (2, 1), DifferenceAxis::Rows)
            .unwrap();
        assert_eq!(
            result.coordinates().collect::<Vec<_>>(),
            [(2, 3), (2, 4), (3, 3), (4, 2), (4, 3), (4, 4)]
        );
        let row = GridRange::between((4, 1), (4, 4));
        let compared_to_zero = book
            .select_differences(0, CellScope::Range(row), (4, 2), DifferenceAxis::Rows)
            .unwrap();
        assert_eq!(
            compared_to_zero.coordinates().collect::<Vec<_>>(),
            [(4, 1), (4, 3), (4, 4)]
        );
    }

    #[test]
    fn differences_of_sparse_whole_sheet_stay_in_row_bands() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 2, 7.).unwrap();
        book.update_cell_with_number(0, LAST_ROW, 4, 8.).unwrap();
        let area = GridRange::between((1, 1), (LAST_ROW, LAST_COLUMN));
        let rows = book
            .select_differences(0, CellScope::Range(area), (1, 2), DifferenceAxis::Rows)
            .unwrap();
        assert_eq!(rows.count(), LAST_COLUMN as u64);
        assert_eq!(rows.bands.len(), 2);
        assert!(rows.contains(1, LAST_COLUMN));
        assert!(!rows.contains(2, 1));
        let columns = book
            .select_differences(0, CellScope::Range(area), (1, 2), DifferenceAxis::Columns)
            .unwrap();
        assert_eq!(columns.count(), LAST_ROW as u64);
        assert_eq!(columns.bands.len(), 2);
        assert!(!columns.contains(1, 2));
        assert!(columns.contains(LAST_ROW, 4));
        assert!(!columns.contains(LAST_ROW - 1, 4));
    }
}
