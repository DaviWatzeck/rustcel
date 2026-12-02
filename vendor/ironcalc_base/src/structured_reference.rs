use crate::{
    calc_result::CalcResult,
    expressions::{
        token::{Error, TableReference, TableSpecifier},
        types::CellReferenceIndex,
        utils::parse_reference_a1,
    },
    types::Table,
    Model,
};

impl Model<'_> {
    pub(crate) fn structured_range(
        &self,
        table_name: &str,
        specifier: Option<&TableSpecifier>,
        columns: Option<&TableReference>,
        cell: CellReferenceIndex,
    ) -> CalcResult {
        let Some(table) = self.structured_table(table_name, cell) else {
            let error = if table_name.is_empty() {
                Error::VALUE
            } else {
                Error::NAME
            };
            return CalcResult::new_error(error, cell, format!("Table {table_name} not found"));
        };
        let Some(sheet) = self.get_sheet_index_by_name(&table.sheet_name) else {
            return CalcResult::new_error(Error::REF, cell, "Table sheet not found".into());
        };
        let Some((left, top, right, bottom)) = table_bounds(table) else {
            return CalcResult::new_error(Error::REF, cell, "Invalid table range".into());
        };
        let data_first = top + table.header_row_count as i32;
        let data_last = bottom - table.totals_row_count as i32;
        let (first_row, last_row) = match specifier {
            Some(TableSpecifier::ThisRow) if (data_first..=data_last).contains(&cell.row) => {
                (cell.row, cell.row)
            }
            Some(TableSpecifier::ThisRow) => {
                return CalcResult::new_error(
                    Error::VALUE,
                    cell,
                    "No data on this table row".into(),
                );
            }
            Some(TableSpecifier::All) => (top, bottom),
            Some(TableSpecifier::Headers) if top < data_first => (top, data_first - 1),
            Some(TableSpecifier::Totals) if data_last < bottom => (data_last + 1, bottom),
            Some(TableSpecifier::Headers | TableSpecifier::Totals) => {
                return CalcResult::new_error(Error::REF, cell, "Table section is missing".into());
            }
            Some(TableSpecifier::Data) | None => (data_first, data_last),
        };
        let column_index = |name: &str| {
            table
                .columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(name))
                .or_else(|| {
                    let folded = name.to_uppercase();
                    table
                        .columns
                        .iter()
                        .position(|column| column.name.to_uppercase() == folded)
                })
                .map(|offset| left + offset as i32)
        };
        let column_range = match columns {
            None => Some((left, right)),
            Some(TableReference::ColumnReference(name)) => column_index(name).map(|col| (col, col)),
            Some(TableReference::RangeReference((first, last))) => {
                column_index(first).zip(column_index(last))
            }
        };
        let Some((first_col, last_col)) = column_range else {
            return CalcResult::new_error(Error::REF, cell, "Table column not found".into());
        };
        if first_row > last_row {
            return CalcResult::EmptyCell;
        }
        CalcResult::Range {
            left: CellReferenceIndex {
                sheet,
                row: first_row,
                column: first_col.min(last_col),
            },
            right: CellReferenceIndex {
                sheet,
                row: last_row,
                column: first_col.max(last_col),
            },
        }
    }

    fn structured_table(&self, table_name: &str, cell: CellReferenceIndex) -> Option<&Table> {
        if !table_name.is_empty() {
            return self.workbook.tables.get(table_name).or_else(|| {
                let name = table_name.to_uppercase();
                self.workbook
                    .tables
                    .values()
                    .find(|table| table.name.to_uppercase() == name)
            });
        }
        let sheet = self.workbook.worksheets.get(cell.sheet as usize)?;
        self.workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == sheet.name)
            .find(|table| {
                table_bounds(table).is_some_and(|(left, top, right, bottom)| {
                    (left..=right).contains(&cell.column) && (top..=bottom).contains(&cell.row)
                })
            })
    }
}

fn table_bounds(table: &Table) -> Option<(i32, i32, i32, i32)> {
    let (first, last) = table
        .reference
        .split_once(':')
        .unwrap_or((&table.reference, &table.reference));
    let first = parse_reference_a1(first)?;
    let last = parse_reference_a1(last)?;
    Some((first.column, first.row, last.column, last.row))
}
