use super::{BlockEdit, Book, CellRangeEdit, GridRange, Result, address, sort::current_region};
use crate::{
    formula_rows::GridTransform,
    xlsx_filter::{SavedFilter, SavedTable},
};
use ironcalc::base::{
    Model,
    expressions::utils::number_to_column,
    language::get_language,
    types::{Cell, SheetData, Table, TableColumn, TableStyleInfo},
};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub struct TableOutline {
    pub area: GridRange,
    pub header: bool,
    pub striped: bool,
    pub filter: bool,
}

pub struct CreateTableEdit {
    pub name: String,
    pub area: GridRange,
    sheet: u32,
    headers: BlockEdit,
    table: Option<(Table, SavedTable)>,
    previous_filter: Option<SavedFilter>,
    moved: Vec<(i32, i32)>,
    empty_rows: Vec<i32>,
    cell_ranges: CellRangeEdit,
    applied: bool,
}

impl CreateTableEdit {
    pub fn swap(&mut self, book: &mut Book) {
        book.swap_cell_ranges(self.sheet, &mut self.cell_ranges);
        let data = &mut book.model.workbook.worksheets[self.sheet as usize].sheet_data;
        if self.applied {
            let table = book
                .model
                .workbook
                .tables
                .remove(&self.name)
                .expect("table created by this edit");
            let part = book.table_parts.remove(&self.name).expect("table metadata");
            self.table = Some((table, part));
            if let Some(filter) = self.previous_filter.take() {
                book.saved_filters.insert(self.sheet, filter);
            }
            self.headers.swap_states(book);
            let data = &mut book.model.workbook.worksheets[self.sheet as usize].sheet_data;
            shift_cells(data, &self.moved, false);
            restore_empty_rows(data, &self.empty_rows);
        } else {
            shift_cells(data, &self.moved, true);
            self.headers.swap_states(book);
            let (table, part) = self.table.take().expect("table held by this edit");
            if part.filter.as_ref().is_some_and(|filter| {
                book.saved_filters
                    .get(&self.sheet)
                    .is_some_and(|old| filter_area(old) == filter_area(filter))
            }) {
                self.previous_filter = book.saved_filters.remove(&self.sheet);
            }
            book.model.workbook.tables.insert(self.name.clone(), table);
            book.table_parts.insert(self.name.clone(), part);
        }
        book.refresh_table_parser();
        self.applied = !self.applied;
    }
}

pub(super) fn shift_cells(data: &mut SheetData, moved: &[(i32, i32)], down: bool) {
    let mut shift = |(row, column): (i32, i32)| {
        let (source, dest) = if down { (row, row + 1) } else { (row + 1, row) };
        if let Some(cell) = data.remove_cell(source, column) {
            data.set_cell(dest, column, cell);
        }
    };
    if down {
        moved.iter().rev().copied().for_each(&mut shift);
    } else {
        moved.iter().copied().for_each(&mut shift);
    }
}

pub(super) fn restore_empty_rows(data: &mut SheetData, rows: &[i32]) {
    for &row in rows {
        if data.cells_in_row_between(row, 1, 16_384).next().is_none() {
            data.set_row(row, []);
        }
    }
}

fn filter_area(filter: &SavedFilter) -> GridRange {
    GridRange::between((filter.top, filter.left), (filter.bottom, filter.right))
}

pub(super) fn table_area(table: &Table) -> Option<GridRange> {
    let (start, end) = table.reference.split_once(':')?;
    address(start)
        .zip(address(end))
        .map(|(a, b)| GridRange::between(a, b))
}

fn overlap(a: GridRange, b: GridRange) -> bool {
    a.top <= b.bottom && b.top <= a.bottom && a.left <= b.right && b.left <= a.right
}

pub(super) fn truncate_header(text: &str, max: usize) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= max
        })
        .collect()
}

fn valid_table_name(name: &str) -> bool {
    let mut chars = name.chars();
    if !chars
        .next()
        .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
        || name.chars().count() > 255
        || chars.any(|ch| !ch.is_alphanumeric() && ch != '_' && ch != '.')
    {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    if matches!(upper.as_str(), "R" | "C" | "RC") {
        return false;
    }
    if address(&upper)
        .is_some_and(|(row, col)| (1..=1_048_576).contains(&row) && (1..=16_384).contains(&col))
    {
        return false;
    }
    let rc = upper
        .strip_prefix('R')
        .and_then(|text| text.split_once('C'))
        .is_some_and(|(row, col)| {
            (!row.is_empty() || !col.is_empty())
                && row.bytes().all(|ch| ch.is_ascii_digit())
                && col.bytes().all(|ch| ch.is_ascii_digit())
        });
    !rc
}

impl Book {
    pub fn table_outlines(&self, sheet: u32) -> Vec<TableOutline> {
        let Ok(worksheet) = self.workbook.worksheet(sheet) else {
            return Vec::new();
        };
        self.workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == worksheet.name)
            .filter_map(|table| {
                Some(TableOutline {
                    area: table_area(table)?,
                    header: table.header_row_count == 1,
                    striped: table.style_info.show_row_stripes,
                    filter: self.table_filter_enabled(&table.name),
                })
            })
            .collect()
    }

    pub fn suggested_table_name(&self) -> String {
        (1..)
            .map(|number| format!("Tabela{number}"))
            .find(|name| !self.table_name_exists(name))
            .unwrap()
    }

    fn table_name_exists(&self, name: &str) -> bool {
        let target = name.to_lowercase();
        self.workbook.tables.values().any(|table| {
            table.name.to_lowercase() == target || table.display_name.to_lowercase() == target
        }) || self
            .workbook
            .defined_names
            .iter()
            .any(|defined| defined.name.to_lowercase() == target)
    }

    pub fn table_selection(&self, sheet: u32, selected: GridRange) -> Result<GridRange> {
        let worksheet = self.workbook.worksheet(sheet)?;
        if selected.top == selected.bottom && selected.left == selected.right {
            Ok(current_region(worksheet, (selected.top, selected.left)))
        } else {
            Ok(selected)
        }
    }

    pub fn create_table(
        &mut self,
        sheet: u32,
        range: GridRange,
        name: &str,
        has_headers: bool,
    ) -> Result<CreateTableEdit> {
        if !valid_table_name(name) {
            return Err(
                "Use um nome que comece por letra ou sublinhado e não seja um endereço de célula."
                    .into(),
            );
        }
        if self.table_name_exists(name) {
            return Err("Já existe uma tabela ou um nome definido com esse nome.".into());
        }
        if !(1..=range.bottom).contains(&range.top)
            || range.top == 1_048_576
            || range.bottom > 1_048_576
            || !(1..=range.right).contains(&range.left)
            || range.right > 16_384
        {
            return Err("O intervalo da tabela ultrapassa os limites da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut area = range;
        if !has_headers || area.bottom == area.top {
            if area.bottom == 1_048_576 {
                return Err("É preciso uma linha abaixo para criar a tabela.".into());
            }
            area.bottom += 1;
        }
        let affected = if has_headers {
            area
        } else {
            GridRange {
                bottom: 1_048_576,
                ..area
            }
        };
        if self.workbook.tables.values().any(|table| {
            table.sheet_name == worksheet.name
                && table_area(table).is_some_and(|existing| overlap(affected, existing))
        }) {
            return Err("O intervalo cruza uma tabela existente.".into());
        }
        let saved_filter = self
            .saved_filters
            .get(&sheet)
            .filter(|filter| overlap(affected, filter_area(filter)));
        if saved_filter.is_some_and(|filter| !has_headers || filter_area(filter) != area) {
            return Err("Use a mesma área do filtro ou limpe o filtro da planilha.".into());
        }
        if worksheet.merged_cells.iter().any(|merged| {
            merged.intersects(
                affected.top,
                affected.left,
                affected.right - affected.left + 1,
                affected.bottom - affected.top + 1,
            )
        }) {
            return Err("O intervalo da tabela tem células mescladas.".into());
        }
        let mut moved = Vec::new();
        if !has_headers {
            if !self.workbook.defined_names.is_empty()
                || !worksheet.comments.is_empty()
                || !worksheet.conditional_formatting.is_empty()
                || self.saved_sorts.contains_key(&sheet)
                || self.workbook.worksheets.iter().any(|w| {
                    !w.shared_formulas.is_empty()
                        && w.sheet_data.cells().any(|(_, _, cell)| cell.has_formula())
                })
                || worksheet.links.keys().any(|&(row, col)| {
                    row >= range.top && (range.left..=range.right).contains(&col)
                })
            {
                return Err("Para gerar cabeçalhos e deslocar as células, use uma área sem fórmulas, links, classificação, comentários ou regras vinculadas.".into());
            }
            let last = worksheet.dimension().max_row;
            for row in range.top..=last {
                for (column, _) in
                    worksheet
                        .sheet_data
                        .cells_in_row_between(row, range.left, range.right)
                {
                    if row == 1_048_576 {
                        return Err("Deslocar as células ultrapassaria a última linha.".into());
                    }
                    moved.push((row, column));
                }
            }
        }
        let empty_rows = worksheet
            .sheet_data
            .rows()
            .into_iter()
            .filter(|&row| {
                (affected.top..=affected.bottom).contains(&row)
                    && worksheet
                        .sheet_data
                        .cells_in_row_between(row, 1, 16_384)
                        .next()
                        .is_none()
            })
            .collect::<Vec<_>>();
        let empty = (range.top + i32::from(has_headers)..=range.bottom).all(|row| {
            !worksheet
                .sheet_data
                .cells_in_row_between(row, range.left, range.right)
                .any(|(_, cell)| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
        });
        if has_headers
            && range.top == range.bottom
            && worksheet
                .sheet_data
                .cells_in_row_between(area.bottom, range.left, range.right)
                .any(|(_, cell)| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
        {
            return Err("Selecione também as linhas de dados abaixo do cabeçalho.".into());
        }

        let mut headings = Vec::new();
        for column in range.left..=range.right {
            let value = if has_headers {
                self.get_formatted_cell_value(sheet, range.top, column)?
            } else {
                String::new()
            };
            let value = truncate_header(&value, 255);
            if value
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            {
                return Err(
                    "Um cabeçalho contém caracteres incompatíveis com o arquivo .xlsx.".into(),
                );
            }
            headings.push(value);
        }
        let reserved: HashSet<_> = headings
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        let mut chosen = HashSet::new();
        for (offset, heading) in headings.iter_mut().enumerate() {
            if heading.is_empty() {
                let start = offset + 1;
                *heading = (start..)
                    .map(|index| format!("Coluna{index}"))
                    .find(|candidate| {
                        let key = candidate.to_lowercase();
                        !reserved.contains(&key) && !chosen.contains(&key)
                    })
                    .unwrap();
            }
            if !chosen.insert(heading.to_lowercase()) {
                for index in 2.. {
                    let suffix = index.to_string();
                    let candidate =
                        format!("{}{suffix}", truncate_header(heading, 255 - suffix.len()));
                    let key = candidate.to_lowercase();
                    if !reserved.contains(&key) && chosen.insert(key) {
                        *heading = candidate;
                        break;
                    }
                }
            }
        }
        let first = number_to_column(area.left).unwrap();
        let last = number_to_column(area.right).unwrap();
        let table = Table {
            name: name.into(),
            display_name: name.into(),
            sheet_name: worksheet.name.clone(),
            reference: format!("{first}{}:{last}{}", area.top, area.bottom),
            totals_row_count: 0,
            header_row_count: 1,
            header_row_dxf_id: None,
            data_dxf_id: None,
            totals_row_dxf_id: None,
            columns: headings
                .iter()
                .enumerate()
                .map(|(index, heading)| TableColumn {
                    id: index as u32 + 1,
                    name: heading.clone(),
                    ..Default::default()
                })
                .collect(),
            style_info: TableStyleInfo {
                name: Some("TableStyleMedium2".into()),
                show_row_stripes: true,
                ..Default::default()
            },
            has_filters: saved_filter.is_some_and(|filter| filter.column.is_some()),
        };
        let part = SavedTable::new(&table, area, saved_filter.cloned(), empty)?;
        let migrate_filter = saved_filter.is_some();
        let mut cell_ranges = if has_headers {
            CellRangeEdit::default()
        } else {
            self.remapped_cell_ranges(
                sheet,
                &GridTransform::TableInsert {
                    sheet,
                    first: area.top,
                    left: area.left,
                    right: area.right,
                },
            )?
        };
        shift_cells(
            &mut self.model.workbook.worksheets[sheet as usize].sheet_data,
            &moved,
            true,
        );
        let headers = match self.write_table_headings(sheet, area.top, area.left, headings) {
            Ok(edit) => edit,
            Err(error) => {
                let data = &mut self.model.workbook.worksheets[sheet as usize].sheet_data;
                shift_cells(data, &moved, false);
                restore_empty_rows(data, &empty_rows);
                return Err(error);
            }
        };
        let previous_filter = migrate_filter
            .then(|| self.saved_filters.remove(&sheet))
            .flatten();
        self.model.workbook.tables.insert(name.into(), table);
        self.table_parts.insert(name.into(), part);
        self.refresh_table_parser();
        self.swap_cell_ranges(sheet, &mut cell_ranges);
        Ok(CreateTableEdit {
            name: name.into(),
            area,
            sheet,
            headers,
            table: None,
            previous_filter,
            moved,
            empty_rows,
            cell_ranges,
            applied: true,
        })
    }

    pub(super) fn refresh_table_parser(&mut self) {
        self.rebuild_table_parser();
        if self
            .model
            .workbook
            .worksheets
            .iter()
            .any(|sheet| !sheet.shared_formulas.is_empty())
        {
            self.evaluate();
        }
    }

    pub(super) fn rebuild_table_parser(&mut self) {
        let language_id = self.model.get_language();
        let language = get_language(&language_id).expect("active model language");
        let placeholder = super::blank().model.workbook;
        let workbook = std::mem::replace(&mut self.model.workbook, placeholder);
        self.model = Model::from_workbook(workbook, &language.code)
            .expect("workbook uses previously validated settings");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_table_is_available_to_the_formula_parser() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, 1, 1, "Valor").unwrap();
        book.update_cell_with_number(0, 2, 1, 15.).unwrap();
        book.update_cell_with_number(0, 3, 1, 20.).unwrap();
        let area = GridRange::between((1, 1), (3, 1));
        let mut edit = book.create_table(0, area, "Registros", true).unwrap();
        edit.swap(&mut book);
        assert!(book.workbook.tables.is_empty());
        edit.swap(&mut book);
        book.update_cell_with_formula(0, 1, 3, "=SUM(Registros[Valor])".into())
            .unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(0, 1, 3).unwrap(), "35");
    }

    #[test]
    fn structured_reference_uses_current_table_bounds_after_reopen() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, 1, 1, "Valor").unwrap();
        book.update_cell_with_text(0, 1, 2, "Dobro").unwrap();
        book.update_cell_with_number(0, 2, 1, 10.).unwrap();
        book.update_cell_with_number(0, 3, 1, 20.).unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        book.add_sheet("Resumo").unwrap();
        for row in 2..=3 {
            book.update_cell_with_formula(0, row, 2, "=[@Valor]*2".into())
                .unwrap();
        }
        let sum = "=SUM(Registros[Valor])";
        book.update_cell_with_formula(1, 1, 1, sum.into()).unwrap();
        book.evaluate();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("registros.xlsx");
        super::super::save(&book, &file).unwrap();
        let (mut book, limitations) = super::super::open(&file).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(book.get_cell_formula(1, 1, 1).unwrap().unwrap(), sum);
        assert_eq!(
            book.get_cell_formula(0, 3, 2).unwrap().unwrap(),
            "=[@Valor]*2"
        );
        assert_eq!(book.get_formatted_cell_value(1, 1, 1).unwrap(), "30");
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "20");
        assert_eq!(book.get_formatted_cell_value(0, 3, 2).unwrap(), "40");
        let copied = book
            .copy_grid(1, GridRange::between((1, 1), (1, 1)))
            .unwrap();
        book.paste_grid(1, (2, 1), &copied).unwrap();
        assert_eq!(book.get_cell_formula(1, 2, 1).unwrap().unwrap(), sum);

        // No new parse: the already loaded formula must follow the table's range.
        book.workbook.tables.get_mut("Registros").unwrap().reference = "A1:B4".into();
        book.update_cell_with_number(0, 4, 1, 4.).unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(1, 1, 1).unwrap(), "34");
        assert_eq!(book.get_formatted_cell_value(1, 2, 1).unwrap(), "34");
    }

    #[test]
    fn deleting_table_records_updates_the_formula_parser_range() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, 1, 1, "Valor").unwrap();
        for (row, value) in [(2, 15.), (3, 20.), (4, 100.)] {
            book.update_cell_with_number(0, row, 1, value).unwrap();
        }
        let area = GridRange::between((1, 1), (3, 1));
        book.create_table(0, area, "Registros", true).unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        let (filter, rows) = book
            .apply_filter_values(target, vec!["15".into()])
            .unwrap()
            .unwrap();
        super::super::deletion(&book, &filter, &rows, super::super::Scope::Table)
            .unwrap()
            .swap(&mut book)
            .unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 3, 1).unwrap(), "100");
        book.update_cell_with_formula(0, 1, 2, "=SUM(Registros[Valor])".into())
            .unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), "20");
    }
}
