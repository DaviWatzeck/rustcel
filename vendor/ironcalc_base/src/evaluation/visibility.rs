use super::{key, CellKey, KeyBuild};
use crate::{
    expressions::{parser::Node, types::CellReferenceIndex},
    functions::Function,
    model::Model,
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
        let templates = patterns.get(sheet)?;
        if templates.is_empty() {
            continue;
        }
        let changed_input = |area: &Area, first_row, last_row| {
            let resolve = |(index, absolute), row| if absolute { index } else { row + index };
            let first = resolve(area.row1, first_row).min(resolve(area.row2, first_row));
            let last = resolve(area.row1, last_row).max(resolve(area.row2, last_row));
            let before = through(first - 1);
            through(last) != before
                || (last >= LAST_ROW && (first_row != last_row || last == LAST_ROW) && before > 0)
        };
        for (base, spans) in worksheet.sheet_data.scalar_formula_spans() {
            for &span in spans? {
                let formula = templates.get(span.template)?;
                let (first, last) = span.rows(base);
                let on_deleted_sheet = sheet_idx == affected_sheet;
                if on_deleted_sheet && through(last) - through(first - 1) == last - first + 1 {
                    continue;
                }
                let forced = formula.invalidated_by_visibility(Some(affected_sheet))
                    || formula.structural_seed;
                let may_change = |area: &Area| {
                    area.sheet == affected_sheet
                        && (!on_deleted_sheet
                            || last == LAST_ROW
                            || area.row1 != (0, false)
                            || area.row2 != (0, false))
                        && changed_input(area, first, last)
                };
                if !forced && !formula.references.iter().any(may_change) {
                    continue;
                }
                for row in first..=last {
                    if on_deleted_sheet && removed.get(row as usize).copied().unwrap_or(false) {
                        continue;
                    }
                    if forced
                        || formula.references.iter().any(|area| {
                            area.sheet == affected_sheet && changed_input(area, row, row)
                        })
                    {
                        let destination = if on_deleted_sheet {
                            row - through(row)
                        } else {
                            row
                        };
                        dirty.push((sheet_idx, destination, span.column));
                        if dirty.len() > 4096 {
                            trace("large set of deleted-row readers");
                            return None;
                        }
                    }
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
        for (sheet, (worksheet, templates)) in
            model.workbook.worksheets.iter().zip(&patterns).enumerate()
        {
            if templates.is_empty() {
                continue;
            }
            for (base, spans) in worksheet.sheet_data.scalar_formula_spans() {
                for &span in spans? {
                    let formula = templates.get(span.template)?;
                    let (first, last) = span.rows(base);
                    let column = span.column;
                    if round == 0 && !formula.invalidated_by_visibility(affected_sheet)
                        || round != 0
                            && !formula.references.iter().any(|area| {
                                area.could_see(first, last, column, column, &dirty_positions)
                            })
                    {
                        continue;
                    }
                    for row in first..=last {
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
                            if dirty.len() > 16_384 {
                                trace("large dependent-formula set");
                                return None;
                            }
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
