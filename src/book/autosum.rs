use super::{BlockEdit, Book, GridRange, Result};
use crate::formula_rows::{LAST_COLUMN, LAST_ROW};
use ironcalc::base::{
    expressions::utils::number_to_column,
    language::get_language,
    locale::get_locale,
    types::{Cell, CellType, Worksheet},
};

const NO_NUMBERS: &str = "A AutoSoma não encontrou números nessa seleção.";

impl Book {
    pub fn autosum_preview(
        &self,
        sheet: u32,
        cell: (i32, i32),
    ) -> Result<(String, Option<GridRange>)> {
        if !(1..=LAST_ROW).contains(&cell.0) || !(1..=LAST_COLUMN).contains(&cell.1) {
            return Err("A célula da AutoSoma está fora da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let range = neighboring_numbers(worksheet, cell);
        Ok((self.autosum_prefix(sheet, range)?, range))
    }

    pub fn autosum_selection(&mut self, sheet: u32, selection: GridRange) -> Result<BlockEdit> {
        if selection.top < 1
            || !(selection.top..=LAST_ROW).contains(&selection.bottom)
            || selection.left < 1
            || !(selection.left..=LAST_COLUMN).contains(&selection.right)
        {
            return Err("A seleção da AutoSoma está fora da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let formulas = totals(worksheet, selection)?;
        let mut changes = Vec::with_capacity(formulas.len());
        for ((row, column), range) in formulas {
            if !empty_cell(worksheet, row, column) {
                return Err("O destino da AutoSoma já está preenchido. Selecione células vazias para os totais.".into());
            }
            changes.push((
                row,
                column,
                format!(
                    "{}{})",
                    self.autosum_prefix(sheet, Some(range))?,
                    address(range)
                ),
            ));
        }
        let edit = self.write_replacements(sheet, changes)?;
        self.evaluate();
        Ok(edit)
    }

    fn autosum_prefix(&self, sheet: u32, range: Option<GridRange>) -> Result<String> {
        let functions = &get_language(&self.get_language())?.functions;
        let filtered = range.is_some_and(|range| {
            range.left == range.right
                && self.active_filters(sheet).any(|(_, filter)| {
                    (filter.left..=filter.right).contains(&range.left)
                        && filter.top < range.bottom
                        && range.top <= filter.bottom
                })
        });
        if filtered {
            let locale = get_locale(&self.get_locale())?;
            let separator = if locale.numbers.symbols.decimal == "." {
                ','
            } else {
                ';'
            };
            Ok(format!("={}(9{separator}", functions.subtotal))
        } else {
            Ok(format!("={}(", functions.sum))
        }
    }
}

fn summable(cell: &Cell) -> bool {
    !matches!(cell, Cell::EmptyCell { .. })
        && matches!(cell.get_type(), CellType::Number | CellType::ErrorValue)
}

fn empty_cell(worksheet: &Worksheet, row: i32, column: i32) -> bool {
    worksheet
        .cell(row, column)
        .is_none_or(|cell| matches!(cell.as_ref(), Cell::EmptyCell { .. }))
}

fn neighboring_numbers(worksheet: &Worksheet, origin: (i32, i32)) -> Option<GridRange> {
    for (dr, dc) in [(-1, 0), (0, -1), (1, 0), (0, 1)] {
        let first = (origin.0 + dr, origin.1 + dc);
        let mut cell = first;
        while (1..=LAST_ROW).contains(&cell.0)
            && (1..=LAST_COLUMN).contains(&cell.1)
            && worksheet
                .cell(cell.0, cell.1)
                .is_some_and(|value| summable(&value))
        {
            cell = (cell.0 + dr, cell.1 + dc);
        }
        if cell != first {
            return Some(GridRange::between(first, (cell.0 - dr, cell.1 - dc)));
        }
    }
    None
}

fn address(range: GridRange) -> String {
    let first = format!("{}{}", number_to_column(range.left).unwrap(), range.top);
    let last = format!("{}{}", number_to_column(range.right).unwrap(), range.bottom);
    format!("{first}:{last}")
}

type Total = ((i32, i32), GridRange);

fn totals(worksheet: &Worksheet, mut selection: GridRange) -> Result<Vec<Total>> {
    let extent = worksheet.dimension();
    if selection.top == 1 && selection.bottom == LAST_ROW {
        selection.bottom = extent.max_row;
    }
    if selection.left == 1 && selection.right == LAST_COLUMN {
        selection.right = extent.max_column;
    }
    let GridRange {
        top,
        left,
        bottom,
        right,
    } = selection;
    let bottom_empty = worksheet
        .sheet_data
        .cells_in_row_between(bottom, left, right)
        .all(|(_, cell)| matches!(cell.as_ref(), Cell::EmptyCell { .. }));
    let right_empty =
        (top..=bottom.min(extent.max_row)).all(|row| empty_cell(worksheet, row, right));
    let single_line = top == bottom || left == right;
    if single_line && bottom_empty && right_empty {
        let totals: Vec<_> = (top..=bottom)
            .flat_map(|row| (left..=right).map(move |column| (row, column)))
            .filter_map(|cell| neighboring_numbers(worksheet, cell).map(|range| (cell, range)))
            .collect();
        if !totals.is_empty() {
            return Ok(totals);
        }
    }

    let across = left < right && (top == bottom || right_empty);
    let down = top < bottom && (!across || bottom_empty);
    let target_row = if bottom_empty { bottom } else { bottom + 1 };
    let target_column = if right_empty { right } else { right + 1 };
    if down && target_row > LAST_ROW || across && target_column > LAST_COLUMN {
        return Err("Não há espaço na planilha para os totais.".into());
    }
    let data_bottom = if down { target_row - 1 } else { bottom };
    let data_right = if across { target_column - 1 } else { right };
    let mut column_bounds = vec![None::<(i32, i32)>; (data_right - left + 1).max(0) as usize];
    let mut totals = Vec::new();
    let mut row_totals = false;
    for row in top..=data_bottom.min(extent.max_row) {
        let mut row_bounds = None::<(i32, i32)>;
        for (column, cell) in worksheet
            .sheet_data
            .cells_in_row_between(row, left, data_right)
        {
            if !summable(&cell) {
                continue;
            }
            if across {
                row_bounds = Some((row_bounds.map_or(column, |(first, _)| first), column));
            }
            if down {
                let bounds = &mut column_bounds[(column - left) as usize];
                *bounds = Some((bounds.map_or(row, |(first, _)| first), row));
            }
        }
        if let Some((first, last)) = row_bounds {
            totals.push((
                (row, target_column),
                GridRange::between((row, first), (row, last)),
            ));
            row_totals = true;
        }
    }
    let mut columns = column_bounds
        .into_iter()
        .enumerate()
        .filter_map(|(offset, bounds)| {
            let column = left + offset as i32;
            bounds.map(|(first, last)| {
                (
                    (target_row, column),
                    GridRange::between((first, column), (last, column)),
                )
            })
        })
        .peekable();
    if row_totals && columns.peek().is_some() && target_row == bottom && target_column == right {
        totals.push((
            (target_row, target_column),
            GridRange::between((target_row, left), (target_row, data_right)),
        ));
    }
    totals.extend(columns);
    if totals.is_empty() {
        Err(NO_NUMBERS.into())
    } else {
        Ok(totals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};

    #[test]
    fn autosum_fills_both_blank_edges_with_excel_formulas_and_undoes_in_one_step() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "1\t2\n2\t4\n3\t6").unwrap();
        let mut edit = book
            .autosum_selection(0, GridRange::between((1, 1), (4, 3)))
            .unwrap();
        let expected = [
            (1, 3, "=SUM(A1:B1)", "3"),
            (2, 3, "=SUM(A2:B2)", "6"),
            (3, 3, "=SUM(A3:B3)", "9"),
            (4, 1, "=SUM(A1:A3)", "6"),
            (4, 2, "=SUM(B1:B3)", "12"),
            (4, 3, "=SUM(A4:B4)", "18"),
        ];
        let check = |book: &Book| {
            for (row, column, formula, value) in expected {
                assert_eq!(
                    book.get_cell_formula(0, row, column).unwrap().as_deref(),
                    Some(formula)
                );
                assert_eq!(
                    book.get_formatted_cell_value(0, row, column).unwrap(),
                    value
                );
            }
        };
        check(&book);
        edit.swap(&mut book);
        for (row, column, _, _) in expected {
            assert!(book.get_cell_formula(0, row, column).unwrap().is_none());
        }
        edit.swap(&mut book);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autosoma.xlsx");
        save(&book, &path).unwrap();
        let (book, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        check(&book);
    }

    #[test]
    fn autosum_uses_subtotal_for_active_filters_and_preserves_filled_destinations() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Valor\tStatus\n2\tMostrar\n3\tOcultar\n4\tMostrar",
        )
        .unwrap();
        let filter = book.filter_target(0, 1, 2).unwrap();
        book.apply_filter_values(filter, vec!["Mostrar".into()])
            .unwrap();
        let range = GridRange::between((1, 1), (5, 1));
        book.autosum_selection(0, range).unwrap();
        assert_eq!(
            book.get_cell_formula(0, 5, 1).unwrap().as_deref(),
            Some("=SUBTOTAL(9;A2:A4)")
        );
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "6");
        assert!(
            book.autosum_selection(0, GridRange::between((1, 1), (4, 1)))
                .is_err()
        );
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "6");
    }
}
