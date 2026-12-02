use super::{key, CellKey, KeyBuild};
use crate::{
    expressions::{parser::Node, types::CellReferenceIndex},
    functions::Function,
    model::Model,
    types::{Cell, FormulaValue},
};
use std::collections::HashSet;

fn trace(reason: &str) {
    if std::env::var_os("RUSTCEL_TRACE_CALC").is_some() {
        eprintln!("cached calculation: {reason}");
    }
}

#[derive(Clone, Copy)]
struct Area {
    sheet: u32,
    row1: (i32, bool),
    row2: (i32, bool),
    column1: (i32, bool),
    column2: (i32, bool),
}

impl Area {
    fn sees(self, row: i32, column: i32, dirty: &[Vec<(i32, i32)>]) -> bool {
        self.could_see(row, row, column, column, dirty)
    }

    fn could_see(
        self,
        first_row: i32,
        last_row: i32,
        first_column: i32,
        last_column: i32,
        dirty: &[Vec<(i32, i32)>],
    ) -> bool {
        let Some(positions) = dirty.get(self.sheet as usize) else {
            return false;
        };
        if positions.is_empty() {
            return false;
        }
        let coordinate = |(number, absolute), base| if absolute { number } else { number + base };
        let row1 = coordinate(self.row1, first_row).min(coordinate(self.row2, first_row));
        let row2 = coordinate(self.row1, last_row).max(coordinate(self.row2, last_row));
        let column1 =
            coordinate(self.column1, first_column).min(coordinate(self.column2, first_column));
        let column2 =
            coordinate(self.column1, last_column).max(coordinate(self.column2, last_column));
        let first = positions.partition_point(|&(r, _)| r < row1);
        positions[first..]
            .iter()
            .take_while(|&&(r, _)| r <= row2)
            .any(|&(_, c)| (column1..=column2).contains(&c))
    }
}

#[derive(Default)]
struct FormulaPattern {
    seed: bool,
    subtotal: bool,
    structural_seed: bool,
    references: Vec<Area>,
}

impl FormulaPattern {
    fn invalidated_by_visibility(&self, sheet: Option<u32>) -> bool {
        self.seed
            || (self.subtotal
                && sheet.is_some_and(|id| {
                    self.references
                        .iter()
                        .any(|reference| reference.sheet == id)
                }))
    }
}

fn read_pattern(node: &Node, pattern: &mut FormulaPattern) -> Option<()> {
    match node {
        Node::ReferenceKind {
            sheet_index,
            absolute_row,
            absolute_column,
            row,
            column,
            ..
        } => {
            pattern.references.push(Area {
                sheet: *sheet_index,
                row1: (*row, *absolute_row),
                row2: (*row, *absolute_row),
                column1: (*column, *absolute_column),
                column2: (*column, *absolute_column),
            });
        }
        Node::RangeKind {
            sheet_index,
            absolute_row1,
            absolute_row2,
            absolute_column1,
            absolute_column2,
            row1,
            row2,
            column1,
            column2,
            ..
        } => {
            pattern.references.push(Area {
                sheet: *sheet_index,
                row1: (*row1, *absolute_row1),
                row2: (*row2, *absolute_row2),
                column1: (*column1, *absolute_column1),
                column2: (*column2, *absolute_column2),
            });
        }
        Node::FunctionKind { kind, args } => {
            if matches!(kind, Function::Offset | Function::Indirect | Function::Cell) {
                trace("address resolved at runtime");
                return None;
            }
            pattern.subtotal |= matches!(kind, Function::Subtotal);
            pattern.seed |= matches!(
                kind,
                Function::Now
                    | Function::Today
                    | Function::Rand
                    | Function::Randbetween
                    | Function::Randarray
                    | Function::Info
            );
            pattern.structural_seed |= matches!(
                kind,
                Function::Row | Function::Column | Function::Address | Function::Formulatext
            );
            for arg in args {
                read_pattern(arg, pattern)?;
            }
        }
        Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            read_pattern(left, pattern)?;
            read_pattern(right, pattern)?;
        }
        Node::UnaryKind { right, .. } | Node::ImplicitIntersection { child: right, .. } => {
            read_pattern(right, pattern)?;
        }
        Node::BooleanKind(_)
        | Node::NumberKind(_)
        | Node::StringKind(_)
        | Node::WrongReferenceKind { .. }
        | Node::WrongRangeKind { .. }
        | Node::ErrorKind(_)
        | Node::EmptyArgKind => {}
        // A name, dynamic range, spill, or unresolved expression can refer to
        // cells the static plan cannot enumerate safely.
        _ => {
            trace(match node {
                Node::DefinedNameKind(_) => "defined name",
                Node::NamedFunctionKind { .. } => "named function",
                Node::NamedVariableKind { .. } => "named variable",
                Node::ParseErrorKind { .. } => "unsupported formula syntax",
                Node::OpRangeKind { .. } => "range resolved at runtime",
                Node::ArrayKind(_) => "array constant",
                _ => "unsupported dependency shape",
            });
            return None;
        }
    }
    Some(())
}

fn patterns(model: &Model<'_>) -> Option<Vec<Vec<FormulaPattern>>> {
    if model
        .workbook
        .worksheets
        .iter()
        .any(|sheet| !sheet.conditional_formatting.is_empty())
    {
        trace("conditional formatting");
        return None;
    }
    model
        .parsed_formulas
        .iter()
        .map(|formulas| {
            formulas
                .iter()
                .map(|(node, _)| {
                    let mut pattern = FormulaPattern::default();
                    read_pattern(node, &mut pattern)?;
                    Some(pattern)
                })
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()
}

fn current_template(cell: &Cell) -> Option<usize> {
    match cell {
        Cell::CellFormula { f, v, .. } if !matches!(v, FormulaValue::Unevaluated) => {
            Some(*f as usize)
        }
        Cell::CellFormula { .. } => {
            trace("uncalculated scalar result");
            None
        }
        _ => {
            trace("array or spill cell in worksheet");
            None
        }
    }
}

struct TemplateUses<'a> {
    pattern: &'a FormulaPattern,
    positions: Vec<(i32, i32)>,
    first_column: i32,
    last_column: i32,
}

impl TemplateUses<'_> {
    fn reaches(&self, dirty: &[Vec<(i32, i32)>]) -> bool {
        let (Some(&(first_row, _)), Some(&(last_row, _))) =
            (self.positions.first(), self.positions.last())
        else {
            return false;
        };
        self.pattern.references.iter().any(|area| {
            area.could_see(
                first_row,
                last_row,
                self.first_column,
                self.last_column,
                dirty,
            )
        })
    }
}

fn template_uses<'a>(
    model: &Model<'_>,
    patterns: &'a [Vec<FormulaPattern>],
) -> Option<Vec<Vec<TemplateUses<'a>>>> {
    model
        .workbook
        .worksheets
        .iter()
        .zip(patterns)
        .map(|(worksheet, patterns)| {
            if worksheet.shared_formulas.is_empty() {
                return Some(Vec::new());
            }
            let mut uses: Vec<_> = patterns
                .iter()
                .map(|pattern| TemplateUses {
                    pattern,
                    positions: Vec::new(),
                    first_column: i32::MAX,
                    last_column: 0,
                })
                .collect();
            for (row, column, cell) in worksheet.sheet_data.calculation_cells() {
                let entry = uses.get_mut(current_template(cell)?)?;
                entry.positions.push((row, column));
                entry.first_column = entry.first_column.min(column);
                entry.last_column = entry.last_column.max(column);
            }
            Some(uses)
        })
        .collect()
}

/// Finds scalar formulas on a deleted-row edit's surviving grid whose old
/// inputs do not all survive, plus formulas that can read physical addresses.
pub(super) fn after_deleting_rows(
    model: &Model<'_>,
    affected_sheet: u32,
    removed: &[bool],
    offsets: &[i32],
) -> Option<Vec<CellKey>> {
    use crate::constants::LAST_ROW;
    let patterns = patterns(model)?;
    let last_offset = *offsets.last()?;
    let through = |row: i32| {
        offsets
            .get(row.max(0) as usize)
            .copied()
            .unwrap_or(last_offset)
    };
    let mut dirty = Vec::new();
    for (sheet, worksheet) in model.workbook.worksheets.iter().enumerate() {
        let sheet_idx = sheet as u32;
        if worksheet.shared_formulas.is_empty() {
            continue;
        }
        let patterns = patterns.get(sheet)?;
        for (row, column, cell) in worksheet.sheet_data.calculation_cells() {
            let formula = patterns.get(current_template(cell)?)?;
            if sheet_idx == affected_sheet && removed.get(row as usize).copied().unwrap_or(false) {
                continue;
            }
            let changed_inputs = formula.references.iter().any(|area| {
                if area.sheet != affected_sheet {
                    return false;
                }
                let resolve = |(index, absolute)| if absolute { index } else { row + index };
                let first = resolve(area.row1);
                let last = resolve(area.row2);
                let before = through(first.min(last) - 1);
                through(first.max(last)) != before || (first.max(last) == LAST_ROW && before > 0)
            });
            if formula.invalidated_by_visibility(Some(affected_sheet))
                || formula.structural_seed
                || changed_inputs
            {
                let destination = if sheet_idx == affected_sheet {
                    row - through(row)
                } else {
                    row
                };
                dirty.push((sheet_idx, destination, column));
                if dirty.len() > 4096 {
                    trace("large set of deleted-row readers");
                    return None;
                }
            }
        }
    }
    Some(dirty)
}

/// Finds formulas whose displayed values can change after filtering or a
/// structural edit, then finds their transitive readers.
pub(super) fn plan(
    model: &Model<'_>,
    initial: &[CellKey],
    affected_sheet: Option<u32>,
) -> Option<HashSet<CellKey, KeyBuild>> {
    let patterns = patterns(model)?;
    let uses = template_uses(model, &patterns)?;
    let mut dirty = HashSet::<CellKey, KeyBuild>::default();
    let mut dirty_positions = vec![Vec::new(); model.workbook.worksheets.len()];
    let has_seeds = !initial.is_empty()
        || patterns
            .iter()
            .flatten()
            .any(|formula| formula.invalidated_by_visibility(affected_sheet));
    for &(sheet, row, column) in initial {
        dirty.insert((sheet, row, column));
        dirty_positions.get_mut(sheet as usize)?.push((row, column));
    }
    for positions in &mut dirty_positions {
        positions.sort_unstable();
    }

    // A bounded number of passes handles the common small set of subtotals
    // and scalar readers. Long dependency chains fall back to the full pass.
    for round in 0..8 {
        let mut changed = Vec::new();
        for (sheet, templates) in uses.iter().enumerate() {
            for used in templates {
                let formula = used.pattern;
                if round == 0 && !formula.invalidated_by_visibility(affected_sheet)
                    || round != 0 && !used.reaches(&dirty_positions)
                {
                    continue;
                }
                for &(row, column) in &used.positions {
                    let position = CellReferenceIndex {
                        sheet: sheet as u32,
                        row,
                        column,
                    };
                    let relevant = round == 0
                        || formula
                            .references
                            .iter()
                            .any(|area| area.sees(row, column, &dirty_positions));
                    if relevant && dirty.insert(key(position)) {
                        changed.push(position);
                        if dirty.len() > 4096 {
                            trace("large dependent-formula set");
                            return None;
                        }
                    }
                }
            }
        }
        if !has_seeds || (changed.is_empty() && (round != 0 || initial.is_empty())) {
            return Some(dirty);
        }
        for position in changed {
            dirty_positions[position.sheet as usize].push((position.row, position.column));
        }
        for positions in &mut dirty_positions {
            positions.sort_unstable();
        }
    }
    trace("dependency closure exceeded the pass limit");
    None
}
