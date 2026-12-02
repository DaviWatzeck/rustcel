use super::{
    BlockEdit, Book, ClipboardBlock, CopyStyle, GridRange, GridStyles, PasteContent, PasteOptions,
    Result, RichCell, WriteValue, intern_cell_format,
};
use ironcalc::base::{
    cell::CellValue,
    expressions::{
        parser::{Node, stringify::to_localized_string},
        token::Error,
        types::CellReferenceRC,
    },
    language::Language,
    locale::Locale,
    types::{Cell, FormulaValue, SpillValue},
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl PasteOperation {
    fn symbol(self) -> char {
        match self {
            Self::Add => '+',
            Self::Subtract => '-',
            Self::Multiply => '*',
            Self::Divide => '/',
        }
    }

    fn calculate(self, target: f64, source: f64) -> std::result::Result<f64, Error> {
        let value = match self {
            Self::Add => target + source,
            Self::Subtract => target - source,
            Self::Multiply => target * source,
            Self::Divide if source == 0. => return Err(Error::DIV),
            Self::Divide => target / source,
        };
        value.is_finite().then_some(value).ok_or(Error::NUM)
    }
}

pub(super) struct ArithmeticWrite<'a> {
    pub(super) source: &'a RichCell,
    pub(super) formatting: CopyStyle,
    operation: PasteOperation,
    keep_formulas: bool,
}

enum Operand<'a> {
    Formula(&'a Node),
    Number(f64),
    Error(Error),
}

impl Operand<'_> {
    fn expression(&self, at: &CellReferenceRC, locale: &Locale, language: &Language) -> String {
        match self {
            Self::Formula(node) => to_localized_string(node, at, locale, language),
            Self::Number(value) => {
                to_localized_string(&Node::NumberKind(*value), at, locale, language)
            }
            Self::Error(error) => error.to_localized_error_string(language),
        }
    }
}

impl Book {
    pub fn paste_arithmetic(
        &mut self,
        sheet: u32,
        selection: GridRange,
        data: &ClipboardBlock,
        content: PasteContent,
        options: PasteOptions,
        operation: PasteOperation,
    ) -> Result<(BlockEdit, GridRange)> {
        selection.validate()?;
        let origin = (selection.top, selection.left);
        let pattern = data.target_at(origin, options.transpose)?;
        let height = pattern.bottom - pattern.top + 1;
        let width = pattern.right - pattern.left + 1;
        let selected_rows = selection.bottom - selection.top + 1;
        let selected_columns = selection.right - selection.left + 1;
        let target = if selected_rows % height == 0 && selected_columns % width == 0 {
            selection
        } else {
            pattern
        };
        let worksheet = self.workbook.worksheet(sheet)?;
        data.check_target(worksheet, target, options.transpose)?;
        let inherited = if content == PasteContent::All {
            None
        } else {
            Some(GridStyles::new(
                worksheet,
                target,
                target.left..=target.right,
            )?)
        };
        if !self.formula_values_current {
            self.evaluate();
        }
        let keep_formulas = !matches!(
            content,
            PasteContent::Values | PasteContent::ValuesAndNumberFormats
        );
        let keep_number_formats = matches!(
            content,
            PasteContent::ValuesAndNumberFormats | PasteContent::FormulasAndNumberFormats
        );
        let source_at = |row: i32, column: i32| {
            data.cell_at(
                origin,
                origin.0 + (row - origin.0) % height,
                origin.1 + (column - origin.1) % width,
                options.transpose,
            )
        };
        let includes = |row, column| !options.skip_blanks || source_at(row, column).has_value();
        let inherited = inherited.as_ref();
        let writes = (target.top..=target.bottom).flat_map(|row| {
            (target.left..=target.right).filter_map(move |column| {
                if !includes(row, column) {
                    return None;
                }
                let source = source_at(row, column);
                let formatting = if let Some(styles) = inherited {
                    CopyStyle::Destination {
                        inherited: styles.inherited(row, (column - target.left) as usize),
                        number_format_source: keep_number_formats.then_some(source.style),
                    }
                } else {
                    CopyStyle::Source
                };
                let update = ArithmeticWrite {
                    source,
                    formatting,
                    operation,
                    keep_formulas,
                };
                Some((row, column, WriteValue::Arithmetic(update)))
            })
        });
        let mut edit = self.write_block(sheet, writes, &[], &[])?;
        if content == PasteContent::All
            && !edit.is_empty()
            && (data.validations.is_some() || self.data_validations.contains_key(&sheet))
        {
            let prior = self
                .data_validations
                .get(&sheet)
                .cloned()
                .unwrap_or_default();
            let copied = data.validations_for(options.transpose);
            let tiled = if target != pattern {
                copied.as_deref().map(|rules| {
                    rules.tiled(
                        height,
                        width,
                        selected_rows / height,
                        selected_columns / width,
                    )
                })
            } else {
                None
            };
            let source = tiled.as_ref().or(copied.as_deref());
            let updated = if options.skip_blanks {
                prior.pasted_sparse(target, source, includes)
            } else {
                prior.pasted(target, source, false)
            };
            if updated != prior {
                self.replace_block_rules(&mut edit, updated);
            }
        }
        Ok((edit, target))
    }

    fn paste_operand<'a>(
        &self,
        cell: Option<&Cell>,
        formula: Option<&'a Node>,
        language: &Language,
    ) -> Result<Operand<'a>> {
        if let Some(formula) = formula {
            return Ok(Operand::Formula(formula));
        }
        let Some(cell) = cell else {
            return Ok(Operand::Number(0.));
        };
        match cell {
            Cell::ErrorCell { ei, .. }
            | Cell::CellFormula {
                v: FormulaValue::Error { ei, .. },
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Error { ei, .. },
                ..
            }
            | Cell::SpillCell {
                v: SpillValue::Error(ei),
                ..
            } => return Ok(Operand::Error(ei.clone())),
            Cell::CellFormula {
                v: FormulaValue::Unevaluated,
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Unevaluated,
                ..
            } => {
                return Err("A fórmula usada na operação ainda não foi calculada.".into());
            }
            _ => {}
        }
        Ok(match cell.value(&self.workbook.shared_strings, language) {
            CellValue::None => Operand::Number(0.),
            CellValue::Number(number) => Operand::Number(number),
            CellValue::Boolean(value) => Operand::Number(f64::from(u8::from(value))),
            CellValue::String(text) => self
                .model
                .cast_number(&text)
                .map_or(Operand::Error(Error::VALUE), Operand::Number),
        })
    }

    pub(super) fn write_arithmetic(
        &mut self,
        sheet: u32,
        (row, column): (i32, i32),
        target: Option<&Cell>,
        update: ArithmeticWrite<'_>,
        language: &Language,
        locale: &Locale,
        unquoted: &mut HashMap<i32, i32>,
    ) -> Result<()> {
        let style = match update.formatting {
            CopyStyle::Source => update.source.style,
            CopyStyle::Destination { inherited, .. } => target.map_or(inherited, Cell::get_style),
        };
        let formats = &mut self.model.workbook.styles.cell_xfs;
        let format = formats
            .get(style as usize)
            .ok_or("Formato de célula inválido.")?;
        let style = if !format.quote_prefix {
            style
        } else if let Some(&index) = unquoted.get(&style) {
            index
        } else {
            let mut format = format.clone();
            format.quote_prefix = false;
            let index = intern_cell_format(formats, format);
            unquoted.insert(style, index);
            index
        };

        let dest_formula = if update.keep_formulas {
            target
                .and_then(Cell::get_formula)
                .map(|index| {
                    self.parsed_formulas[sheet as usize]
                        .get(index as usize)
                        .map(|(node, _)| node.as_ref())
                        .ok_or("Fórmula de destino ausente.")
                })
                .transpose()?
        } else {
            None
        };
        let source_formula = update
            .source
            .formula
            .as_deref()
            .filter(|_| update.keep_formulas);
        let left = self.paste_operand(target, dest_formula, language)?;
        let right = self.paste_operand(update.source.value.as_ref(), source_formula, language)?;
        let result = match (left, right) {
            (Operand::Error(error), _) | (_, Operand::Error(error)) => {
                Some(Cell::new_error(error, style))
            }
            (Operand::Number(left), Operand::Number(right)) => {
                Some(match update.operation.calculate(left, right) {
                    Ok(value) => Cell::new_number(value, style),
                    Err(error) => Cell::new_error(error, style),
                })
            }
            (left, right) => {
                let at = CellReferenceRC {
                    sheet: self.workbook.worksheet(sheet)?.name.clone(),
                    row,
                    column,
                };
                let left = left.expression(&at, locale, language);
                let right = right.expression(&at, locale, language);
                let operator = update.operation.symbol();
                self.model.update_cell_with_formula(
                    sheet,
                    row,
                    column,
                    format!("=({left}){operator}({right})"),
                )?;
                None
            }
        };
        let worksheet = self.model.workbook.worksheet_mut(sheet)?;
        if let Some(result) = result {
            worksheet.sheet_data.set_cell(row, column, result);
        } else {
            worksheet.set_cell_style(row, column, style)?;
        }
        if let (CopyStyle::Source, Some(link)) = (update.formatting, &update.source.link) {
            worksheet.links.insert((row, column), link.clone());
        } else {
            worksheet.links.remove(&(row, column));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{ListAlert, ListOrigin, ListSettings, blank, open, save};

    #[test]
    fn arithmetic_broadcasts_a_scalar_to_numbers_text_booleans_and_empty_cells() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 3, 4, 40.).unwrap();
        book.set_user_input(0, 4, 4, "'12".into()).unwrap();
        book.update_cell_with_bool(0, 6, 4, true).unwrap();
        let mut style = book.get_style_for_cell(0, 3, 4).unwrap();
        style.num_fmt = "0.00".into();
        style.font.b = true;
        book.set_cell_style(0, 3, 4, &style).unwrap();
        let source = book
            .copy_grid(0, GridRange::between((1, 1), (1, 1)))
            .unwrap();
        let destination = GridRange::between((3, 4), (6, 4));
        let (mut edit, result) = book
            .paste_arithmetic(
                0,
                destination,
                &source,
                PasteContent::Values,
                PasteOptions::default(),
                PasteOperation::Multiply,
            )
            .unwrap();
        assert_eq!(result, destination);
        assert_eq!(edit.len(), 4);
        let check = |book: &Book| {
            for (row, expected) in [(3, 80.), (4, 24.), (5, 0.), (6, 2.)] {
                assert_eq!(
                    book.get_cell_value_by_index(0, row, 4).unwrap(),
                    CellValue::Number(expected)
                );
            }
            assert_eq!(book.get_style_for_cell(0, 3, 4).unwrap(), style);
            assert!(!book.get_style_for_cell(0, 4, 4).unwrap().quote_prefix);
        };
        check(&book);
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 4).unwrap(),
            CellValue::String("12".into())
        );
        assert!(book.is_empty_cell(0, 5, 4).unwrap());
        edit.swap(&mut book);
        check(&book);
    }

    #[test]
    fn arithmetic_combines_rebased_formulas_and_persists_the_numeric_format() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 1, 3, 4.).unwrap();
        book.update_cell_with_number(0, 4, 4, 3.).unwrap();
        book.set_user_input(0, 2, 2, "=A1+$A$1".into()).unwrap();
        book.set_user_input(0, 5, 5, "=$C$1*2".into()).unwrap();
        let mut source_style = book.get_style_for_cell(0, 2, 2).unwrap();
        source_style.num_fmt = "0.0%".into();
        source_style.font.i = true;
        book.set_cell_style(0, 2, 2, &source_style).unwrap();
        let mut target_style = book.get_style_for_cell(0, 5, 5).unwrap();
        target_style.font.b = true;
        book.set_cell_style(0, 5, 5, &target_style).unwrap();
        book.evaluate();
        let copy = book
            .copy_grid(0, GridRange::between((2, 2), (2, 2)))
            .unwrap();
        book.paste_arithmetic(
            0,
            GridRange::between((5, 5), (5, 5)),
            &copy,
            PasteContent::FormulasAndNumberFormats,
            PasteOptions::default(),
            PasteOperation::Multiply,
        )
        .unwrap();
        let formula = book.get_cell_formula(0, 5, 5).unwrap().unwrap();
        assert!(formula.contains("$C$1") && formula.contains("D4") && formula.contains("$A$1"));
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 5).unwrap(),
            CellValue::Number(40.)
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("operacao.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(
            reopened.get_cell_formula(0, 5, 5).unwrap().as_deref(),
            Some(formula.as_str())
        );
        let style = reopened.get_style_for_cell(0, 5, 5).unwrap();
        assert_eq!(style.num_fmt, "0.0%");
        assert!(style.font.b && !style.font.i);
        reopened.update_cell_with_number(0, 1, 3, 5.).unwrap();
        reopened.evaluate();
        assert_eq!(
            reopened.get_cell_value_by_index(0, 5, 5).unwrap(),
            CellValue::Number(50.)
        );
    }

    #[test]
    fn arithmetic_tiles_a_transposed_block_and_keeps_skipped_cells() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 2, 1, 0.).unwrap();
        book.update_cell_with_text(0, 2, 2, "Texto").unwrap();
        for row in 5..=6 {
            for col in 4..=7 {
                book.update_cell_with_number(0, row, col, 10.).unwrap();
            }
        }
        let copy = book
            .copy_grid(0, GridRange::between((1, 1), (2, 2)))
            .unwrap();
        let range = GridRange::between((5, 4), (6, 7));
        let options = PasteOptions {
            transpose: true,
            skip_blanks: true,
        };
        let (edit, _) = book
            .paste_arithmetic(
                0,
                range,
                &copy,
                PasteContent::Values,
                options,
                PasteOperation::Divide,
            )
            .unwrap();
        assert_eq!(edit.len(), 6);
        for (col, code) in [(5, Error::DIV), (7, Error::DIV)] {
            let tab = book.workbook.worksheet(0).unwrap();
            assert!(
                matches!(tab.cell(5, col).as_deref(), Some(Cell::ErrorCell { ei, .. }) if *ei == code)
            );
            assert!(matches!(
                tab.cell(6, col).as_deref(),
                Some(Cell::ErrorCell {
                    ei: Error::VALUE,
                    ..
                })
            ));
        }
        for col in [4, 6] {
            assert_eq!(
                book.get_cell_value_by_index(0, 5, col).unwrap(),
                CellValue::Number(5.)
            );
            assert_eq!(
                book.get_cell_value_by_index(0, 6, col).unwrap(),
                CellValue::Number(10.)
            );
        }
    }

    #[test]
    fn arithmetic_tiles_source_validation_only_over_written_positions() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, 3.).unwrap();
        let settings = |label: &str| ListSettings {
            origin: ListOrigin::Values(vec![label.into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        };
        let target = GridRange::between((5, 4), (8, 5));
        book.edit_validation_list(
            0,
            GridRange::between((1, 1), (1, 1)),
            Some(settings("Nova")),
        )
        .unwrap();
        book.edit_validation_list(0, target, Some(settings("Anterior")))
            .unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 1), (2, 1)))
            .unwrap();
        let options = PasteOptions {
            skip_blanks: true,
            ..Default::default()
        };
        let (mut edit, _) = book
            .paste_arithmetic(
                0,
                target,
                &copy,
                PasteContent::All,
                options,
                PasteOperation::Add,
            )
            .unwrap();
        assert_eq!(edit.len(), 4);
        for col in [4, 5] {
            for (row, label) in [(5, "Nova"), (6, "Anterior"), (7, "Nova"), (8, "Anterior")] {
                assert_eq!(book.list_choices(0, row, col).unwrap().items[0].0, label);
            }
        }
        edit.swap(&mut book);
        assert_eq!(book.list_choices(0, 5, 4).unwrap().items[0].0, "Anterior");
    }
}
