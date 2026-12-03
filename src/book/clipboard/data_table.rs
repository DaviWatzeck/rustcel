use super::{BlockEdit, Book, Cell, CellState, GridRange, HistoryCell, Result};
use crate::{book::AdvancedFilterOptions, formula_rows::GridTransform};
use ironcalc::base::{
    DataTableDefinition, DataTableInput, expressions::utils::number_to_column, locale::get_locale,
    types::ArrayKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataTableOptions {
    pub range: GridRange,
    pub row_input: Option<(i32, i32)>,
    pub column_input: Option<(i32, i32)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, column_edit, insertion, open, save};
    use ironcalc::base::cell::CellValue;
    use std::{fs::File, io::Read};

    fn options(top: i32, bottom: i32, row: bool, column: bool) -> DataTableOptions {
        DataTableOptions {
            range: GridRange::between((top, 4), (bottom, 6)),
            row_input: row.then_some((1, 1)),
            column_input: column.then_some((1, if row { 2 } else { 1 })),
        }
    }

    fn values(book: &Book, top: i32) -> Vec<CellValue> {
        (top..=top + 1)
            .flat_map(|row| {
                (5..=6).map(move |column| book.get_cell_value_by_index(0, row, column).unwrap())
            })
            .collect()
    }

    #[test]
    fn partial_calculation_defers_each_data_table_until_explicit_calculation() {
        use crate::book::{CalculationMode, CalculationOptions};
        let mut book = blank();
        book.paste_text(0, (1, 1), "100\t200\t1").unwrap();
        book.paste_text(0, (2, 4), "=A1*B1+C1\t2\t3\n4\n5").unwrap();
        let plan = book.plan_data_table(0, options(2, 4, true, true)).unwrap();
        book.apply_data_table(plan, false).unwrap();
        book.paste_text(0, (3, 7), "=E3+F4").unwrap();
        book.swap_calculation_options(&mut CalculationOptions {
            mode: CalculationMode::Partial,
            on_save: true,
        });
        book.paste_text(0, (1, 3), "10").unwrap();
        assert_eq!(values(&book, 3), [9., 13., 11., 16.].map(CellValue::Number));
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 4).unwrap(),
            CellValue::Number(20_010.)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 7).unwrap(),
            CellValue::Number(25.)
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("parcial.xlsx");
        save(&book, &path).unwrap();
        let (mut restored, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(restored.calculation_mode(), CalculationMode::Partial);
        assert_eq!(
            values(&restored, 3),
            [9., 13., 11., 16.].map(CellValue::Number)
        );
        restored.calculate_now(None).unwrap();
        assert_eq!(
            values(&restored, 3),
            [18., 22., 20., 25.].map(CellValue::Number)
        );
        assert_eq!(
            restored.get_cell_value_by_index(0, 3, 7).unwrap(),
            CellValue::Number(43.)
        );
        assert!(!restored.calculation_pending());
    }

    #[test]
    fn two_inputs_recalculate_dependents_and_round_trip_in_native_xlsx() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "100\t200\t1").unwrap();
        book.paste_text(0, (2, 4), "=A1*B1+C1\t2\t3\n4\n5\t\t88")
            .unwrap();
        let options = options(2, 4, true, true);
        let plan = book.plan_data_table(0, options).unwrap();
        assert_eq!(plan.overwrites, 1);
        assert!(book.apply_data_table(plan, false).is_err());
        let plan = book.plan_data_table(0, options).unwrap();
        let (mut edit, body) = book.apply_data_table(plan, true).unwrap();
        assert_eq!(body, GridRange::between((3, 5), (4, 6)));
        assert_eq!(values(&book, 3), [9., 13., 11., 16.].map(CellValue::Number));
        assert_eq!(
            book.get_cell_value_by_index(0, 1, 1).unwrap(),
            CellValue::Number(100.)
        );
        assert!(book.edit_value(0, 3, 5, "99".into()).is_err());
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 6).unwrap(),
            CellValue::Number(88.)
        );
        assert!(book.data_table_at(0, (3, 5)).is_none());
        edit.swap(&mut book);
        book.paste_text(0, (3, 7), "=E3+F4").unwrap();
        book.paste_text(0, (1, 3), "10").unwrap();
        assert_eq!(
            values(&book, 3),
            [18., 22., 20., 25.].map(CellValue::Number)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 7).unwrap(),
            CellValue::Number(43.)
        );

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tabela_de_dados.xlsx");
        save(&book, &path).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(
            xml.contains(r#"<f t="dataTable" ref="E3:F4" dt2D="1" r1="A1" r2="B1"/>"#),
            "{xml}"
        );
        let (mut book, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(book.data_table_at(0, (4, 6)).unwrap().options, options);
        book.paste_text(0, (2, 5), "4").unwrap();
        assert_eq!(
            values(&book, 3),
            [26., 22., 30., 25.].map(CellValue::Number)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 7).unwrap(),
            CellValue::Number(51.)
        );
        let mut remove = book.clear_grid(0, body).unwrap();
        assert!(book.data_table_at(0, (4, 6)).is_none());
        remove.swap(&mut book);
        assert_eq!(
            values(&book, 3),
            [26., 22., 30., 25.].map(CellValue::Number)
        );
    }

    #[test]
    fn one_input_supports_multiple_formulas_in_both_orientations() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "100").unwrap();
        book.paste_text(0, (2, 4), "\t=A1*2\t=A1+1\n4\n7").unwrap();
        book.paste_text(0, (7, 4), "\t2\t5\n=A1*3\n=A1^2").unwrap();
        for (options, expected) in [
            (options(2, 4, false, true), [8., 5., 14., 8.]),
            (options(7, 9, true, false), [6., 15., 4., 25.]),
        ] {
            let plan = book.plan_data_table(0, options).unwrap();
            let (_, area) = book.apply_data_table(plan, false).unwrap();
            assert_eq!(values(&book, area.top), expected.map(CellValue::Number));
        }
        assert!(insertion(&book, 0, 3, 3).is_err());
        let mut edit = insertion(&book, 0, 2, 2).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(values(&book, 4), [8., 5., 14., 8.].map(CellValue::Number));
        edit.swap(&mut book).unwrap();
        assert_eq!(values(&book, 3), [8., 5., 14., 8.].map(CellValue::Number));
        let mut edit = column_edit(&book, 0, 1, 1, true).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(
            book.data_table_at(0, (3, 6)).unwrap().options.column_input,
            Some((1, 2))
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 7).unwrap(),
            CellValue::Number(8.)
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(values(&book, 3), [8., 5., 14., 8.].map(CellValue::Number));
    }

    #[test]
    fn accepts_text_trials_and_can_read_the_results_of_another_data_table() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "inicial").unwrap();
        book.paste_text(0, (2, 4), "\t=A1&\"!\"\t=A1&\"?\"\nSul\nNorte")
            .unwrap();
        let layout = options(2, 4, false, true);
        let plan = book.plan_data_table(0, layout).unwrap();
        book.apply_data_table(plan, false).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 5).unwrap(),
            CellValue::String("Sul!".into())
        );
        book.paste_text(0, (7, 4), "\t=E3&A1\t=F4&A1\nX\nY")
            .unwrap();
        let plan = book.plan_data_table(0, options(7, 9, false, true)).unwrap();
        book.apply_data_table(plan, false).unwrap();
        assert_eq!(
            values(&book, 8),
            ["Sul!X", "Norte?X", "Sul!Y", "Norte?Y"].map(|text| CellValue::String(text.into()))
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataTableView {
    pub body: GridRange,
    pub options: DataTableOptions,
    pub has_deleted_input: bool,
}

pub struct DataTablePlan {
    sheet: u32,
    options: DataTableOptions,
    pub body: GridRange,
    pub overwrites: usize,
    replace_table: bool,
}

fn address((row, column): (i32, i32)) -> String {
    format!(
        "{}{row}",
        number_to_column(column).expect("valid data table column")
    )
}

fn definition(options: DataTableOptions) -> DataTableDefinition {
    let axis = |input: Option<(i32, i32)>| {
        input.map_or(DataTableInput::Unused, |(r, c)| DataTableInput::Cell(r, c))
    };
    DataTableDefinition {
        row: axis(options.row_input),
        column: axis(options.column_input),
    }
}

impl Book {
    pub fn data_table_at(&self, sheet: u32, at: (i32, i32)) -> Option<DataTableView> {
        let worksheet = self.workbook.worksheet(sheet).ok()?;
        let (row, column) = match worksheet.cell(at.0, at.1)?.as_ref() {
            Cell::ArrayFormula { .. } => at,
            Cell::SpillCell { a, .. } => *a,
            _ => return None,
        };
        let anchor = worksheet.cell(row, column)?;
        let Cell::ArrayFormula {
            f,
            r: (width, height),
            kind: ArrayKind::Cse,
            ..
        } = anchor.as_ref()
        else {
            return None;
        };
        let (node, _) = self.parsed_formulas.get(sheet as usize)?.get(*f as usize)?;
        let definition = DataTableDefinition::from_formula(node)?;
        let actual = |input| match input {
            DataTableInput::Cell(row, column) => Some((row, column)),
            _ => None,
        };
        let body = GridRange::between((row, column), (row + height - 1, column + width - 1));
        Some(DataTableView {
            body,
            options: DataTableOptions {
                range: GridRange {
                    top: row - 1,
                    left: column - 1,
                    ..body
                },
                row_input: actual(definition.row),
                column_input: actual(definition.column),
            },
            has_deleted_input: definition.row == DataTableInput::Deleted
                || definition.column == DataTableInput::Deleted,
        })
    }

    pub fn data_table_formula_label(&self, sheet: u32, at: (i32, i32)) -> Option<String> {
        let view = self.data_table_at(sheet, at)?;
        let row = view.options.row_input.map(address).unwrap_or_default();
        let column = view.options.column_input.map(address).unwrap_or_default();
        Some(if view.has_deleted_input {
            "=TABELA(#REF!)".into()
        } else {
            format!("=TABELA({row};{column})")
        })
    }

    pub fn plan_data_table(&self, sheet: u32, options: DataTableOptions) -> Result<DataTablePlan> {
        let range = options.range;
        range.validate()?;
        if range.top == range.bottom || range.left == range.right {
            return Err(
                "Selecione o bloco com os cabeçalhos e pelo menos uma célula de resultado.".into(),
            );
        }
        if options.row_input == options.column_input {
            return Err(if options.row_input.is_none() {
                "Informe pelo menos uma célula de entrada."
            } else {
                "Use células de entrada diferentes para a linha e a coluna."
            }
            .into());
        }
        let body = GridRange {
            top: range.top + 1,
            left: range.left + 1,
            ..range
        };
        let worksheet = self.workbook.worksheet(sheet)?;
        let formula_cells = match (options.row_input, options.column_input) {
            (Some(_), None) => {
                GridRange::between((body.top, range.left), (body.bottom, range.left))
            }
            (None, Some(_)) => GridRange::between((range.top, body.left), (range.top, body.right)),
            (Some(_), Some(_)) => {
                GridRange::between((range.top, range.left), (range.top, range.left))
            }
            (None, None) => unreachable!(),
        };
        for row in formula_cells.top..=formula_cells.bottom {
            for column in formula_cells.left..=formula_cells.right {
                if !worksheet
                    .cell(row, column)
                    .is_some_and(|cell| cell.has_formula())
                    || self.data_table_at(sheet, (row, column)).is_some()
                {
                    return Err(format!(
                        "Informe uma fórmula em {} para calcular os resultados.",
                        address((row, column))
                    ));
                }
            }
        }
        for at in [options.row_input, options.column_input]
            .into_iter()
            .flatten()
        {
            GridRange::between(at, at).validate()?;
            if body.contains(at.0, at.1) || formula_cells.contains(at.0, at.1) {
                return Err(
                    "A entrada deve ficar fora das fórmulas e dos resultados da tabela.".into(),
                );
            }
            if worksheet.is_covered_cell(at.0, at.1)
                || worksheet.cell(at.0, at.1).is_some_and(|cell| {
                    matches!(
                        cell.as_ref(),
                        Cell::ArrayFormula { .. } | Cell::SpillCell { .. }
                    )
                })
            {
                return Err("Selecione uma célula de entrada individual.".into());
            }
        }
        if worksheet.merged_cells.iter().any(|item| {
            item.intersects(
                body.top,
                body.left,
                body.right - body.left + 1,
                body.bottom - body.top + 1,
            )
        }) {
            return Err("A área de resultados inclui células mescladas.".into());
        }
        if self
            .workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == worksheet.name)
            .any(|table| {
                AdvancedFilterOptions::parse_range(&table.reference)
                    .is_some_and(|existing| existing.intersection(body).is_some())
            })
        {
            return Err("A área de resultados já pertence a uma tabela da planilha.".into());
        }
        let replace_table = self
            .data_table_at(sheet, (body.top, body.left))
            .is_some_and(|existing| existing.body == body);
        let mut overwrites = 0;
        for row in worksheet
            .sheet_data
            .row_indices_in_band(body.left, body.right)
            .skip_while(|&row| row < body.top)
            .take_while(|&row| row <= body.bottom)
        {
            for (col, cell) in worksheet
                .sheet_data
                .cells_in_row_between(row, body.left, body.right)
            {
                match cell.as_ref() {
                    Cell::ArrayFormula { .. } | Cell::SpillCell { .. } => {
                        if !replace_table
                            || self
                                .data_table_at(sheet, (row, col))
                                .is_none_or(|table| table.body != body)
                        {
                            return Err("Inclua todos os resultados da Tabela de Dados existente para atualizá-la.".into());
                        }
                    }
                    Cell::EmptyCell { .. } => {}
                    _ => overwrites += 1,
                }
            }
        }
        for &(row, col) in worksheet.links.keys() {
            if body.contains(row, col)
                && worksheet
                    .cell(row, col)
                    .is_none_or(|cell| matches!(cell.as_ref(), Cell::EmptyCell { .. }))
            {
                overwrites += 1;
            }
        }
        Ok(DataTablePlan {
            sheet,
            options,
            body,
            overwrites,
            replace_table,
        })
    }

    pub fn apply_data_table(
        &mut self,
        plan: DataTablePlan,
        replace: bool,
    ) -> Result<(BlockEdit, GridRange)> {
        let DataTablePlan {
            sheet,
            options,
            body,
            overwrites,
            replace_table,
        } = plan;
        if overwrites != 0 && !replace {
            return Err("Confirme a substituição dos dados da área de resultados.".into());
        }
        let locale = get_locale(&self.get_locale())?;
        let separator = if locale.numbers.symbols.decimal == "." {
            ','
        } else {
            ';'
        };
        let expression = definition(options).formula(separator);
        let mut history = self.snapshot_data_table(sheet, body)?;
        if replace_table {
            self.clear_data_table_cells(sheet, body);
        }
        let result = self.model.set_user_array_formula(
            sheet,
            body.top,
            body.left,
            body.right - body.left + 1,
            body.bottom - body.top + 1,
            &expression,
        );
        if let Err(error) = result {
            history.swap(self);
            return Err(error);
        }
        let worksheet = &mut self.model.workbook.worksheets[sheet as usize];
        worksheet
            .links
            .retain(|&(row, col), _| !body.contains(row, col));
        self.evaluate();
        Ok((history, body))
    }

    pub fn remove_data_table(
        &mut self,
        sheet: u32,
        at: (i32, i32),
    ) -> Result<(BlockEdit, GridRange)> {
        let body = self
            .data_table_at(sheet, at)
            .ok_or("Selecione um resultado da Tabela de Dados.")?
            .body;
        let history = self.snapshot_data_table(sheet, body)?;
        self.clear_data_table_cells(sheet, body);
        self.evaluate();
        Ok((history, body))
    }

    fn snapshot_data_table(&self, sheet: u32, range: GridRange) -> Result<BlockEdit> {
        let mut cells = Vec::new();
        for row in range.top..=range.bottom {
            for column in range.left..=range.right {
                cells.push(HistoryCell {
                    row,
                    column,
                    previous: CellState::read(self, sheet, row, column)?,
                });
            }
        }
        Ok(BlockEdit {
            sheet,
            cells,
            tables: Vec::new(),
            extents: Vec::new(),
            widths: Vec::new(),
            changed_table_records: false,
            validations: None,
            shift: None,
        })
    }

    fn clear_data_table_cells(&mut self, sheet: u32, range: GridRange) {
        let worksheet = &mut self.model.workbook.worksheets[sheet as usize];
        for row in range.top..=range.bottom {
            for column in range.left..=range.right {
                let style = worksheet.get_style(row, column);
                if style == 0 {
                    worksheet.sheet_data.remove_cell(row, column);
                } else {
                    worksheet
                        .sheet_data
                        .set_cell(row, column, Cell::EmptyCell { s: style });
                }
                worksheet.links.remove(&(row, column));
            }
        }
    }

    pub(in crate::book) fn validate_moved_data_tables(
        &self,
        sheet: u32,
        transform: &GridTransform<'_>,
    ) -> Result<()> {
        let Some(formulas) = self.parsed_formulas.get(sheet as usize) else {
            return Ok(());
        };
        if !formulas
            .iter()
            .any(|(node, _)| DataTableDefinition::from_formula(node).is_some())
        {
            return Ok(());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        for (row, col, cell) in worksheet.sheet_data.calculation_cells() {
            if !matches!(cell, Cell::ArrayFormula { .. }) {
                continue;
            }
            let Some(table) = self.data_table_at(sheet, (row, col)) else {
                continue;
            };
            let Some((new_row, new_col)) = transform.map_cell(sheet, row, col) else {
                if transform.map_validation_area(table.body).is_empty() {
                    continue;
                }
                return Err(
                    "A alteração separaria parte dos resultados da Tabela de Dados.".into(),
                );
            };
            let layout = table.options.range;
            let (dr, dc) = (new_row - row, new_col - col);
            let preserves = |r, c| transform.map_cell(sheet, r, c) == Some((r + dr, c + dc));
            if !preserves(table.body.bottom, table.body.right) {
                return Err(
                    "A alteração separaria parte dos resultados da Tabela de Dados.".into(),
                );
            }
            for column in layout.left..=layout.right {
                if !preserves(layout.top, column) {
                    return Err(
                        "A alteração separaria o cabeçalho da Tabela de Dados de seus resultados."
                            .into(),
                    );
                }
            }
            for row in layout.top + 1..=layout.bottom {
                if !preserves(row, layout.left) {
                    return Err(
                        "A alteração separaria o cabeçalho da Tabela de Dados de seus resultados."
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }
}
