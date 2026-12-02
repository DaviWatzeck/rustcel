use super::{Book, GridRange, LAST_COLUMN, LAST_ROW, Result, sort::current_region};
use ironcalc::base::types::{Cell, FormulaValue, Worksheet};
use std::ops::RangeInclusive;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialSelection {
    CurrentRegion,
    CurrentArray,
    LastCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialCriteria {
    Formulas,
    Constants,
}

pub enum CellScope<'a> {
    Sheet,
    Range(GridRange),
    Areas(&'a CellAreas),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellKinds {
    pub numbers: bool,
    pub text: bool,
    pub logical: bool,
    pub errors: bool,
}

impl Default for CellKinds {
    fn default() -> Self {
        Self {
            numbers: true,
            text: true,
            logical: true,
            errors: true,
        }
    }
}

#[derive(Debug)]
struct RowBand {
    rows: RangeInclusive<i32>,
    columns: Vec<RangeInclusive<i32>>,
}

/// A selection represented by column runs shared by consecutive rows.
#[derive(Debug)]
pub struct CellAreas {
    bands: Vec<RowBand>,
    count: usize,
    columns: Vec<bool>,
    bounds: GridRange,
}

impl CellAreas {
    fn from_sorted_cells(cells: impl Iterator<Item = (i32, i32)>) -> Option<Self> {
        let mut bands: Vec<RowBand> = Vec::new();
        let mut selected_columns = vec![false; LAST_COLUMN as usize + 1];
        let mut count = 0;
        let mut cells = cells.peekable();
        while let Some((row, column)) = cells.next() {
            count += 1;
            selected_columns[column as usize] = true;
            let mut columns = vec![column..=column];
            while let Some((_, column)) = cells.next_if(|&(next_row, _)| next_row == row) {
                count += 1;
                selected_columns[column as usize] = true;
                let run = columns.last_mut().unwrap();
                if *run.end() + 1 == column {
                    *run = *run.start()..=column;
                } else {
                    columns.push(column..=column);
                }
            }
            if let Some(last) = bands.last_mut()
                && *last.rows.end() + 1 == row
                && last.columns == columns
            {
                last.rows = *last.rows.start()..=row;
            } else {
                bands.push(RowBand {
                    rows: row..=row,
                    columns,
                });
            }
        }
        let first = bands.first()?;
        let last = bands.last()?;
        let left = selected_columns
            .iter()
            .position(|&selected| selected)
            .unwrap() as i32;
        let right = selected_columns
            .iter()
            .rposition(|&selected| selected)
            .unwrap() as i32;
        let bounds = GridRange::between((*first.rows.start(), left), (*last.rows.end(), right));
        Some(Self {
            bands,
            count,
            columns: selected_columns,
            bounds,
        })
    }

    pub fn count(&self) -> usize {
        self.count
    }

    fn columns_at(&self, row: i32) -> &[RangeInclusive<i32>] {
        let index = self.bands.partition_point(|band| *band.rows.end() < row);
        self.bands
            .get(index)
            .filter(|band| band.rows.contains(&row))
            .map_or(&[], |band| band.columns.as_slice())
    }

    pub fn contains(&self, row: i32, column: i32) -> bool {
        let runs = self.columns_at(row);
        let index = runs.partition_point(|run| *run.end() < column);
        runs.get(index).is_some_and(|run| run.contains(&column))
    }

    pub fn has_row(&self, row: i32) -> bool {
        !self.columns_at(row).is_empty()
    }

    pub fn has_column(&self, column: i32) -> bool {
        self.columns.get(column as usize).copied().unwrap_or(false)
    }

    pub fn next_row_at(&self, row: i32) -> Option<i32> {
        let index = self.bands.partition_point(|band| *band.rows.end() < row);
        self.bands
            .get(index)
            .map(|band| row.max(*band.rows.start()))
    }

    pub fn first_range(&self) -> GridRange {
        let band = &self.bands[0];
        let run = &band.columns[0];
        GridRange::between(
            (*band.rows.start(), *run.start()),
            (*band.rows.end(), *run.end()),
        )
    }

    pub fn rectangle(&self) -> Option<GridRange> {
        (self.bands.len() == 1 && self.bands[0].columns.len() == 1).then(|| self.first_range())
    }

    pub(super) fn has_matching_columns(&self) -> bool {
        self.bands
            .iter()
            .all(|band| band.columns == self.bands[0].columns)
    }

    pub fn bounds(&self) -> GridRange {
        self.bounds
    }

    pub fn coordinates(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.bands.iter().flat_map(|band| {
            band.rows.clone().flat_map(|row| {
                band.columns
                    .iter()
                    .flat_map(move |run| run.clone().map(move |column| (row, column)))
            })
        })
    }
}

impl Book {
    pub fn special_selection(
        &self,
        sheet: u32,
        active: (i32, i32),
        selection: SpecialSelection,
    ) -> Result<GridRange> {
        let worksheet = self
            .workbook
            .worksheets
            .get(sheet as usize)
            .ok_or("Planilha não encontrada.")?;
        if !(1..=LAST_ROW).contains(&active.0) || !(1..=LAST_COLUMN).contains(&active.1) {
            return Err("Célula fora dos limites da planilha.".into());
        }
        match selection {
            SpecialSelection::CurrentRegion => Ok(current_region(worksheet, active)),
            SpecialSelection::CurrentArray => {
                let anchor = match worksheet.cell(active.0, active.1).as_deref() {
                    Some(Cell::SpillCell { a, .. }) => *a,
                    _ => active,
                };
                let cell = worksheet.cell(anchor.0, anchor.1);
                let Some(Cell::ArrayFormula {
                    r: (width, height), ..
                }) = cell.as_deref()
                else {
                    return Err("A célula ativa não faz parte de uma matriz.".into());
                };
                Ok(GridRange::between(
                    anchor,
                    (anchor.0 + height - 1, anchor.1 + width - 1),
                ))
            }
            SpecialSelection::LastCell => {
                let dimension = worksheet.dimension();
                let last = (dimension.max_row, dimension.max_column);
                Ok(GridRange::between(last, last))
            }
        }
    }

    pub fn select_by_type(
        &mut self,
        sheet: u32,
        scope: CellScope<'_>,
        criteria: SpecialCriteria,
        kinds: CellKinds,
    ) -> Result<CellAreas> {
        if !(kinds.numbers || kinds.text || kinds.logical || kinds.errors) {
            return Err("Marque pelo menos um tipo de valor.".into());
        }
        if let CellScope::Range(range) = scope {
            range.validate()?;
        }
        self.workbook.worksheet(sheet)?;
        let all_kinds = kinds == CellKinds::default();
        if criteria == SpecialCriteria::Formulas && !all_kinds && !self.formula_values_current {
            self.evaluate();
        }
        let worksheet: &Worksheet = self.workbook.worksheet(sheet)?;
        let area = match scope {
            CellScope::Sheet => {
                let d = worksheet.dimension();
                GridRange::between((d.min_row, d.min_column), (d.max_row, d.max_column))
            }
            CellScope::Range(range) => range,
            CellScope::Areas(areas) => areas.bounds(),
        };
        let includes = |row, column| match scope {
            CellScope::Areas(areas) => areas.contains(row, column),
            _ => true,
        };
        let data = &worksheet.sheet_data;
        let selected = match criteria {
            SpecialCriteria::Formulas => CellAreas::from_sorted_cells(
                data.calculation_cells()
                    .skip_while(|(row, _, _)| *row < area.top)
                    .take_while(|(row, _, _)| *row <= area.bottom)
                    .filter_map(|(row, column, cell)| match cell {
                        Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => {
                            let matches = match v {
                                FormulaValue::Number(_) => kinds.numbers,
                                FormulaValue::Text(_) => kinds.text,
                                FormulaValue::Boolean(_) => kinds.logical,
                                FormulaValue::Error { .. } => kinds.errors,
                                FormulaValue::Unevaluated => all_kinds,
                            };
                            (matches && area.contains(row, column) && includes(row, column))
                                .then_some((row, column))
                        }
                        _ => None,
                    }),
            ),
            SpecialCriteria::Constants => CellAreas::from_sorted_cells(
                data.row_indices()
                    .skip_while(|row| *row < area.top)
                    .take_while(|row| *row <= area.bottom)
                    .flat_map(|row| {
                        data.cells_in_row_between(row, area.left, area.right)
                            .filter_map(move |(column, cell)| {
                                let matches = match cell.as_ref() {
                                    Cell::NumberCell { .. } => kinds.numbers,
                                    Cell::SharedString { .. } => kinds.text,
                                    Cell::BooleanCell { .. } => kinds.logical,
                                    Cell::ErrorCell { .. } => kinds.errors,
                                    _ => false,
                                };
                                (matches && includes(row, column)).then_some((row, column))
                            })
                    }),
            ),
        };
        selected.ok_or_else(|| "Nenhuma célula atende aos critérios selecionados.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, blank};

    #[test]
    fn special_cell_types_follow_results_and_the_scope_of_the_selection() {
        let mut book = blank();
        book.set_language("en").unwrap();
        for (column, formula) in [(1, "=1+1"), (3, "=\"\""), (5, "=1=1"), (7, "=1/0")] {
            book.set_user_input(0, 2, column, formula.into()).unwrap();
        }
        book.update_cell_with_number(0, 1, 1, 0.).unwrap();
        book.update_cell_with_text(0, 1, 3, "Item").unwrap();
        book.update_cell_with_bool(0, 1, 5, true).unwrap();
        book.set_user_input(0, 1, 7, "#N/A".into()).unwrap();
        book.set_user_input(0, 6, 1, "=SEQUENCE(2)".into()).unwrap();

        let no_kinds = CellKinds {
            numbers: false,
            text: false,
            logical: false,
            errors: false,
        };
        for (kinds, column) in [
            (
                CellKinds {
                    numbers: true,
                    ..no_kinds
                },
                1,
            ),
            (
                CellKinds {
                    text: true,
                    ..no_kinds
                },
                3,
            ),
            (
                CellKinds {
                    logical: true,
                    ..no_kinds
                },
                5,
            ),
            (
                CellKinds {
                    errors: true,
                    ..no_kinds
                },
                7,
            ),
        ] {
            for (row, criteria) in [
                (1, SpecialCriteria::Constants),
                (2, SpecialCriteria::Formulas),
            ] {
                let selection = book
                    .select_by_type(
                        0,
                        CellScope::Range(GridRange::between((1, 1), (2, 7))),
                        criteria,
                        kinds,
                    )
                    .unwrap();
                assert_eq!(
                    selection.coordinates().collect::<Vec<_>>(),
                    vec![(row, column)]
                );
            }
        }
        let selection = book
            .select_by_type(
                0,
                CellScope::Sheet,
                SpecialCriteria::Formulas,
                CellKinds::default(),
            )
            .unwrap();
        assert_eq!(selection.count(), 5);
        assert!(selection.contains(6, 1));
        assert!(!selection.contains(7, 1));
        assert!(
            book.select_by_type(
                0,
                CellScope::Areas(&selection),
                SpecialCriteria::Constants,
                CellKinds::default(),
            )
            .is_err()
        );
        assert!(
            book.select_by_type(0, CellScope::Sheet, SpecialCriteria::Formulas, no_kinds,)
                .is_err()
        );
        // A mixed selection containing an array is rolled back if any cell can't be cleared.
        assert!(book.clear_cell_areas(0, &selection).is_err());
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "2");
    }

    #[test]
    fn special_selection_uses_data_regions_array_anchors_and_formatted_extents() {
        use SpecialSelection::*;

        let mut book = blank();
        let range = |start, end| GridRange::between(start, end);
        assert_eq!(
            book.special_selection(0, (8, 8), LastCell).unwrap(),
            range((1, 1), (1, 1))
        );
        book.paste_text(0, (2, 2), "Produto\tValor\nItem\t9\nTotal\t9")
            .unwrap();
        book.update_cell_with_number(0, 2, 5, 10.).unwrap();
        book.format_grid(
            0,
            range((15, 7), (15, 7)),
            &FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.set_language("en").unwrap();
        book.set_user_input(0, 10, 2, "=SEQUENCE(3)".to_owned())
            .unwrap();
        book.evaluate();

        assert_eq!(
            book.special_selection(0, (3, 3), CurrentRegion).unwrap(),
            range((2, 2), (4, 3))
        );
        for active in [(10, 2), (12, 2)] {
            assert_eq!(
                book.special_selection(0, active, CurrentArray).unwrap(),
                range((10, 2), (12, 2))
            );
        }
        assert_eq!(
            book.special_selection(0, (3, 3), LastCell).unwrap(),
            range((15, 7), (15, 7))
        );
        assert!(book.special_selection(0, (3, 3), CurrentArray).is_err());
        assert!(book.special_selection(0, (0, 1), CurrentRegion).is_err());
        assert!(book.special_selection(9, (1, 1), LastCell).is_err());
    }
}
