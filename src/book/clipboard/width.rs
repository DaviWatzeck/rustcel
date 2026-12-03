use super::{BlockEdit, Book, Cell, CellState, GridRange, HistoryCell, Node, Result};
use crate::{
    book::table::{table_area, truncate_header},
    xlsx_filter::SavedFilter,
};
use ironcalc::base::{
    expressions::{
        lexer::{Lexer, LexerMode},
        parser::{
            new_parser_english,
            stringify::{to_english_string, to_excel_string},
        },
        token::TokenType,
        types::CellReferenceRC,
        utils::number_to_column,
    },
    language::get_language,
    locale::get_locale,
    types::TableColumn,
};
use std::collections::{HashMap, HashSet};

pub(super) struct TableWidthEdit {
    name: String,
    reference: String,
    columns: Vec<TableColumn>,
    filter: Option<SavedFilter>,
    xml: String,
}

impl TableWidthEdit {
    pub(super) fn swap(&mut self, book: &mut Book) {
        let table = book.model.workbook.tables.get_mut(&self.name).unwrap();
        let part = book.table_parts.get_mut(&self.name).unwrap();
        std::mem::swap(&mut table.reference, &mut self.reference);
        std::mem::swap(&mut table.columns, &mut self.columns);
        std::mem::swap(&mut part.filter, &mut self.filter);
        part.swap_column_formulas(&mut self.xml);
    }
}

pub(super) struct TableWidth {
    name: String,
    added: GridRange,
    written: GridRange,
    columns: Vec<TableColumn>,
    totals: bool,
}

impl TableWidth {
    pub(super) fn added_area(&self) -> GridRange {
        self.added
    }

    pub(super) fn heading_at(&self, row: i32, col: i32) -> Option<&str> {
        if row != self.added.top || !(self.added.left..=self.added.right).contains(&col) {
            return None;
        }
        Some(&self.columns[(col - self.added.left) as usize].name)
    }

    pub(super) fn extend(&self, book: &mut Book) -> TableWidthEdit {
        let table = &book.model.workbook.tables[&self.name];
        let part = &book.table_parts[&self.name];
        let left = number_to_column(table_area(table).unwrap().left).unwrap();
        let right = number_to_column(self.added.right).unwrap();
        let mut columns = table.columns.clone();
        columns.extend(self.columns.iter().cloned());
        let mut filter = part.filter.clone();
        if let Some(filter) = &mut filter {
            filter.shift_columns(filter.left, self.added.right);
        }
        let mut edit = TableWidthEdit {
            name: self.name.clone(),
            reference: format!("{left}{}:{right}{}", self.added.top, self.added.bottom),
            columns,
            filter,
            xml: part.column_xml().to_owned(),
        };
        edit.swap(book);
        edit
    }

    pub(super) fn fill(&self, book: &mut Book, edit: &mut BlockEdit) -> Result<()> {
        let sheet = edit.sheet;
        self.qualify_written_formulas(book, sheet)?;
        let first = self.added.top + 1;
        let last = self.added.bottom - i32::from(self.totals);
        let mut columns = self.columns.clone();
        let mut formulas = Vec::with_capacity(columns.len());
        for (offset, column) in columns.iter_mut().enumerate() {
            let col = self.added.left + offset as i32;
            if !self.written.contains(self.added.top, col) {
                let row = self.added.top;
                let previous = CellState::read(book, sheet, row, col)?;
                edit.cells.push(HistoryCell {
                    row,
                    column: col,
                    previous,
                });
                book.write_table_heading(sheet, row, col, &column.name)?;
            }

            let mut formula = None;
            let mut consistent = true;
            let worksheet = &book.workbook.worksheets[sheet as usize];
            for row in first.max(self.written.top)..=last.min(self.written.bottom) {
                let Some(cell) = worksheet.cell(row, col) else {
                    continue;
                };
                match cell.as_ref() {
                    Cell::EmptyCell { .. } => {}
                    Cell::CellFormula { f, .. } if formula.is_none_or(|prior| prior == *f) => {
                        formula = Some(*f);
                    }
                    _ => {
                        consistent = false;
                        break;
                    }
                }
            }
            let formula = formula.filter(|_| consistent);
            let calculated = formula.and_then(|index| formula_text(book, sheet, first, col, index));
            if let (Some(index), Some(_)) = (formula, &calculated) {
                for row in first..=last {
                    let worksheet = &book.workbook.worksheets[sheet as usize];
                    if worksheet
                        .cell(row, col)
                        .is_some_and(|cell| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
                    {
                        continue;
                    }
                    if !self.written.contains(row, col) {
                        let previous = CellState::read(book, sheet, row, col)?;
                        edit.cells.push(HistoryCell {
                            row,
                            column: col,
                            previous,
                        });
                    }
                    let style = book.get_cell_style_index(sheet, row, col)?;
                    book.model.workbook.worksheets[sheet as usize]
                        .set_cell_with_formula(row, col, index, style)?;
                }
            }

            let total = if self.totals {
                let row = self.added.bottom;
                let worksheet = &book.workbook.worksheets[sheet as usize];
                if let Some(index) = worksheet.cell(row, col).and_then(|cell| cell.get_formula()) {
                    column.totals_row_function = Some("custom".into());
                    formula_text(book, sheet, row, col, index)
                } else {
                    let label = book.get_formatted_cell_value(sheet, row, col)?;
                    if !label.is_empty() {
                        book.write_table_heading(sheet, row, col, &label)?;
                    }
                    column.totals_row_label = (!label.is_empty()).then_some(label);
                    None
                }
            } else {
                None
            };
            formulas.push((calculated, total));
        }
        let table = book.model.workbook.tables.get_mut(&self.name).unwrap();
        let count = table.columns.len();
        let start = count - columns.len();
        table.columns[start..].clone_from_slice(&columns);
        book.table_parts
            .get_mut(&self.name)
            .unwrap()
            .append_columns(count, &columns, &formulas)
    }

    fn qualify_written_formulas(&self, book: &mut Book, sheet: u32) -> Result<()> {
        let mut translations = HashMap::new();
        let mut parser = None;
        let sheet_name = book.workbook.worksheets[sheet as usize].name.clone();
        for row in (self.added.top + 1).max(self.written.top)..=self.written.bottom {
            for column in self.added.left..=self.added.right {
                let worksheet = &book.workbook.worksheets[sheet as usize];
                let Some((index, style)) = worksheet
                    .cell(row, column)
                    .and_then(|cell| cell.get_formula().map(|index| (index, cell.get_style())))
                else {
                    continue;
                };
                let qualified = match translations.entry(index) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let context = CellReferenceRC {
                            sheet: sheet_name.clone(),
                            row,
                            column,
                        };
                        let node = &book.parsed_formulas[sheet as usize][index as usize].0;
                        let formula = to_english_string(node, &context);
                        let result =
                            if let Some(formula) = qualify_table_formula(&formula, &self.name)? {
                                let parser = parser.get_or_insert_with(|| {
                                    new_parser_english(
                                        book.workbook.get_worksheet_names(),
                                        book.workbook.get_defined_names_with_scope(),
                                        book.workbook.tables.clone(),
                                    )
                                });
                                let node = parser.parse(&formula, &context);
                                if matches!(node, Node::ParseErrorKind { .. }) {
                                    return Err(
                                        "A referência da nova coluna não pôde ser gravada.".into(),
                                    );
                                }
                                book.model.register_shared_formula(sheet, node)?
                            } else {
                                index
                            };
                        *entry.insert(result)
                    }
                };
                if qualified != index {
                    book.model.workbook.worksheets[sheet as usize]
                        .set_cell_with_formula(row, column, qualified, style)?;
                }
            }
        }
        Ok(())
    }
}

// Excel writes an explicit table name and the long form of the current-row specifier.
fn qualify_table_formula(formula: &str, owner: &str) -> Result<Option<String>> {
    if !formula.contains('[') {
        return Ok(None);
    }
    let language = get_language("en")?;
    let locale = get_locale("en")?;
    let mut lexer = Lexer::new(formula, LexerMode::A1, locale, language);
    let offsets: Vec<_> = formula
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(formula.len()))
        .collect();
    let mut updated = String::new();
    let mut previous = 0;
    loop {
        match lexer.next_token() {
            TokenType::EOF => break,
            TokenType::Illegal(_) => return Ok(None),
            TokenType::StructuredReference {
                text, table_name, ..
            } => {
                let bracket = &text[table_name.len()..];
                let name = if table_name.is_empty() {
                    owner
                } else {
                    &table_name
                };
                let replacement = if let Some(body) = bracket
                    .strip_prefix("[@")
                    .and_then(|short| short.strip_suffix(']'))
                {
                    if body.is_empty() {
                        format!("{name}[#This Row]")
                    } else if body.starts_with('[') {
                        format!("{name}[[#This Row],{body}]")
                    } else {
                        format!("{name}[[#This Row],[{body}]]")
                    }
                } else if table_name.is_empty() {
                    format!("{owner}{bracket}")
                } else {
                    continue;
                };
                let end = offsets[lexer.get_position() as usize];
                let start = end - text.len();
                updated.push_str(&formula[previous..start]);
                updated.push_str(&replacement);
                previous = end;
            }
            _ => {}
        }
    }
    if previous == 0 {
        return Ok(None);
    }
    updated.push_str(&formula[previous..]);
    Ok(Some(updated))
}

fn formula_text(book: &Book, sheet: u32, row: i32, column: i32, index: i32) -> Option<String> {
    let (node, _) = book
        .parsed_formulas
        .get(sheet as usize)?
        .get(index as usize)?;
    (!matches!(node.as_ref(), Node::ParseErrorKind { .. })).then(|| {
        to_excel_string(
            node,
            &CellReferenceRC {
                sheet: book.workbook.worksheets[sheet as usize].name.clone(),
                row,
                column,
            },
        )
    })
}

fn series_header(previous: &str, last: &str) -> Option<String> {
    fn suffix(name: &str) -> Option<(&str, u32, usize)> {
        let prefix = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
        let digits = &name[prefix.len()..];
        let padded = if digits.len() > 1 && digits.starts_with('0') {
            digits.len()
        } else {
            0
        };
        Some((prefix, digits.parse().ok()?, padded))
    }
    let (prefix, a, _) = suffix(previous)?;
    let (same_prefix, b, width) = suffix(last)?;
    let next = b.checked_add(1)?;
    (prefix == same_prefix && a.checked_add(1) == Some(b))
        .then(|| format!("{prefix}{next:0width$}"))
}

impl Book {
    pub(super) fn table_widths<'a>(
        &self,
        sheet: u32,
        written: GridRange,
        has_value: impl Fn(GridRange) -> bool,
        heading: impl Fn(i32) -> Option<&'a str>,
    ) -> Result<Vec<TableWidth>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let tables: Vec<_> = self
            .workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == worksheet.name)
            .filter_map(|table| table_area(table).map(|area| (table, area)))
            .collect();
        let mut widths = Vec::new();
        for &(table, current) in &tables {
            if table.header_row_count != 1
                || !(current.left..=current.right + 1).contains(&written.left)
                || written.right <= current.right
                || written.top < current.top
                || written.bottom > current.bottom
            {
                continue;
            }
            let added = GridRange {
                left: current.right + 1,
                right: written.right,
                ..current
            };
            let touched = GridRange {
                top: written.top,
                bottom: written.bottom,
                ..added
            };
            if !has_value(touched)
                || tables.iter().any(|(other, area)| {
                    other.name != table.name
                        && area.top <= added.bottom
                        && added.top <= area.bottom
                        && area.left <= added.right
                        && added.left <= area.right
                })
                || worksheet.merged_cells.iter().any(|merged| {
                    merged.intersects(
                        added.top,
                        added.left,
                        added.right - added.left + 1,
                        added.bottom - added.top + 1,
                    )
                })
                || worksheet
                    .sheet_data
                    .row_indices()
                    .skip_while(|row| *row < added.top)
                    .take_while(|row| *row <= added.bottom)
                    .any(|row| {
                        worksheet
                            .sheet_data
                            .cells_in_row_between(row, added.left, added.right)
                            .any(|(col, cell)| {
                                !written.contains(row, col)
                                    && !matches!(cell.as_ref(), Cell::EmptyCell { .. })
                            })
                    })
            {
                continue;
            }
            if !self.table_parts.contains_key(&table.name) {
                return Err("Metadados da tabela ausentes.".into());
            }
            let mut used: HashSet<_> = table
                .columns
                .iter()
                .map(|col| col.name.to_lowercase())
                .collect();
            let headers: Vec<_> = (added.left..=added.right)
                .map(|col| {
                    if current.top == written.top {
                        heading(col).unwrap_or_default()
                    } else {
                        ""
                    }
                })
                .collect();
            let reserved: HashSet<_> = headers
                .iter()
                .filter(|name| !name.is_empty())
                .map(|name| truncate_header(name, 255).to_lowercase())
                .collect();
            let mut columns = Vec::with_capacity(headers.len());
            let mut id = table
                .columns
                .iter()
                .map(|col| col.id)
                .max()
                .unwrap_or_default();
            let mut generated = 1;
            for value in headers {
                if value
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
                {
                    return Err(
                        "Um cabeçalho contém caracteres incompatíveis com o arquivo .xlsx.".into(),
                    );
                }
                let free = |name: &str| {
                    let key = name.to_lowercase();
                    !used.contains(&key) && !reserved.contains(&key)
                };
                let name = if value.is_empty() {
                    let mut previous = table.columns.iter().chain(&columns).rev();
                    let suggestion = previous
                        .next()
                        .zip(previous.next())
                        .and_then(|(last, before)| series_header(&before.name, &last.name));
                    suggestion.filter(|name| free(name)).unwrap_or_else(|| {
                        loop {
                            let proposed = format!("Coluna{generated}");
                            generated += 1;
                            if free(&proposed) {
                                break proposed;
                            }
                        }
                    })
                } else {
                    let value = truncate_header(value, 255);
                    if used.contains(&value.to_lowercase()) {
                        (2..)
                            .map(|n| {
                                let suffix = n.to_string();
                                format!("{}{suffix}", truncate_header(&value, 255 - suffix.len()))
                            })
                            .find(|name| free(name))
                            .unwrap()
                    } else {
                        value
                    }
                };
                used.insert(name.to_lowercase());
                id = id
                    .checked_add(1)
                    .ok_or("Excesso de identificadores de coluna na tabela.")?;
                columns.push(TableColumn {
                    id,
                    name,
                    ..Default::default()
                });
            }
            widths.push(TableWidth {
                name: table.name.clone(),
                added,
                written,
                columns,
                totals: table.totals_row_count != 0,
            });
        }
        Ok(widths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book;

    #[test]
    fn calculated_column_survives_undo_reopen_and_new_records() {
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        let mut edit = book
            .edit_value(0, 3, 3, "=[@Valor]*2".into())
            .unwrap()
            .unwrap();
        let cell =
            |book: &Book, row, column| book.get_formatted_cell_value(0, row, column).unwrap();
        assert!(edit.resized_table());
        edit.swap(&mut book);
        assert_eq!(book.workbook.tables["Registros"].reference, "A1:B3");
        assert_eq!(cell(&book, 1, 3), "");
        edit.swap(&mut book);
        assert_eq!(cell(&book, 1, 3), "Coluna1");
        assert_eq!(cell(&book, 2, 3), "20");
        assert_eq!(cell(&book, 3, 3), "40");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Cálculos.xlsx");
        book::save(&book, &path).unwrap();
        let (mut reopened, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty());
        reopened.paste_text(0, (4, 1), "3\t30").unwrap();
        assert_eq!(cell(&reopened, 4, 3), "60");
        reopened
            .paste_text(0, (7, 1), "=SUM(Registros[Coluna1])")
            .unwrap();
        assert_eq!(cell(&reopened, 7, 1), "120");
    }
}
