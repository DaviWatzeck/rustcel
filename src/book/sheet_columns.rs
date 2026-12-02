use super::{Book, CellRangeEdit, Result, address, set_hidden_rows, sheet_rows::prepare_formulas};
use crate::{
    formula_rows::{FormulaEdits, GridTransform, LAST_COLUMN},
    xlsx_filter::{SavedFilter, SavedSort},
};
use ironcalc::base::types::{Cell, Col, Row, SheetData};

pub struct ColumnEdit {
    sheet: u32,
    frozen_columns: i32,
    first: i32,
    last: i32,
    insert: bool,
    row_indices: Vec<i32>,
    removed: Vec<(i32, i32, Cell)>,
    columns: Vec<Col>,
    filter: Option<SavedFilter>,
    sort: Option<SavedSort>,
    cell_ranges: CellRangeEdit,
    refresh_filter_at: Option<(i32, i32)>,
    previous_hidden_rows: Option<Vec<Row>>,
    formulas: FormulaEdits,
    applied: bool,
}

impl ColumnEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        self.swap_columns(book, undo);
        if let Err(error) = self.formulas.apply(&mut book.model, undo) {
            self.formulas.restore_after_failed_edit(&mut book.model);
            self.swap_columns(book, !undo);
            book.evaluate();
            return Err(error);
        }
        if let Some((first, last)) = self.refresh_filter_at {
            let rows = &mut book.model.workbook.worksheets[self.sheet as usize].rows;
            if let Some(previous) = &mut self.previous_hidden_rows {
                std::mem::swap(rows, previous);
            } else {
                self.previous_hidden_rows = Some(rows.clone());
                let mut rules = book
                    .saved_filters
                    .get(&self.sheet)
                    .and_then(|filter| filter.criteria.as_ref())
                    .map_or_else(Vec::new, |criteria| book.compile_criteria(criteria, None));
                let styles = book.date_styles_for(&rules);
                let hidden = (first..=last)
                    .map(|row| !book.matches_criteria(self.sheet, row, &mut rules, &styles))
                    .collect();
                set_hidden_rows(
                    &mut book.workbook.worksheets[self.sheet as usize].rows,
                    first,
                    hidden,
                );
            }
        }
        self.applied = !undo;
        Ok(())
    }

    fn swap_columns(&mut self, book: &mut Book, undo: bool) {
        book.swap_cell_ranges(self.sheet, &mut self.cell_ranges);
        let sheet = &mut book.model.workbook.worksheets[self.sheet as usize];
        std::mem::swap(&mut sheet.frozen_columns, &mut self.frozen_columns);
        self.move_cells(&mut sheet.sheet_data, undo);
        std::mem::swap(&mut sheet.cols, &mut self.columns);
        let original = book.saved_filters.remove(&self.sheet);
        if let Some(filter) = std::mem::replace(&mut self.filter, original) {
            book.saved_filters.insert(self.sheet, filter);
        }
        let original = book.saved_sorts.remove(&self.sheet);
        if let Some(sort) = std::mem::replace(&mut self.sort, original) {
            book.saved_sorts.insert(self.sheet, sort);
        }
    }

    fn move_cells(&mut self, data: &mut SheetData, undo: bool) {
        let amount = self.last - self.first + 1;
        let left = self.first;
        let right = self.last;
        let moves_right = self.insert != undo;
        let restores_deleted_cells = !self.insert && undo;
        let deletes_current_cells = !self.insert && !undo;
        let inherit_style = self.insert && !undo && left > 1;
        if deletes_current_cells {
            self.removed.clear();
        }
        let mut saved = std::mem::take(&mut self.removed);
        let mut restore = if restores_deleted_cells {
            std::mem::take(&mut saved).into_iter().peekable()
        } else {
            Vec::new().into_iter().peekable()
        };

        for &row in &self.row_indices {
            let donor = if inherit_style {
                data.cell(row, left - 1).map_or(0, |cell| cell.get_style())
            } else {
                0
            };
            let mut cells = Vec::new();
            for (column, cell) in data.cells_in_row_between(row, 1, LAST_COLUMN) {
                if moves_right {
                    if column >= left
                        && donor != 0
                        && cells.last().is_none_or(|(col, _)| *col < left)
                    {
                        cells.extend(
                            (left..=right).map(|column| (column, Cell::EmptyCell { s: donor })),
                        );
                    }
                    let destination = if column >= left {
                        column + amount
                    } else {
                        column
                    };
                    cells.push((destination, cell.into_owned()));
                } else if (left..=right).contains(&column) {
                    if deletes_current_cells {
                        saved.push((row, column, cell.into_owned()));
                    }
                } else {
                    let destination = if column > right {
                        column - amount
                    } else {
                        column
                    };
                    cells.push((destination, cell.into_owned()));
                }
            }
            if donor != 0 && cells.last().is_none_or(|(column, _)| *column < left) {
                cells.extend((left..=right).map(|column| (column, Cell::EmptyCell { s: donor })));
            }
            while restore.peek().is_some_and(|entry| entry.0 == row) {
                let (_, column, cell) = restore.next().expect("row has saved cells");
                cells.push((column, cell));
            }
            data.set_row(row, cells);
        }
        self.removed = saved;
    }
}

pub fn column_edit(
    book: &Book,
    sheet: u32,
    first: i32,
    last: i32,
    insert: bool,
) -> Result<ColumnEdit> {
    if !(1..=LAST_COLUMN).contains(&first) || !(first..=LAST_COLUMN).contains(&last) {
        return Err("A seleção ultrapassa os limites da planilha.".into());
    }
    let worksheet = book.workbook.worksheet(sheet)?;
    if book.workbook.tables.values().any(|table| {
        table.sheet_name == worksheet.name
            && table
                .reference
                .split_once(':')
                .and_then(|(_, last)| address(last))
                .is_none_or(|(_, right)| right >= first)
    }) {
        return Err("A edição de colunas inteiras exige que as tabelas da aba fiquem à esquerda da seleção.".into());
    }
    if !worksheet.comments.is_empty() || !worksheet.conditional_formatting.is_empty() {
        return Err(
            "A edição desta área exige colunas sem comentários ou regras vinculadas.".into(),
        );
    }
    let amount = last - first + 1;
    let row_indices = worksheet.sheet_data.rows();
    let transform = GridTransform::Columns {
        sheet,
        first,
        last,
        insert,
    };
    let overflow_from = first.max(LAST_COLUMN - amount + 1);
    if insert
        && (row_indices.iter().any(|&row| {
            worksheet
                .sheet_data
                .cells_in_row_between(row, overflow_from, LAST_COLUMN)
                .next()
                .is_some()
        }) || worksheet.links.keys().any(|&(_, col)| col >= overflow_from))
    {
        return Err(
            "A inserção deslocaria células ou hiperlinks para além da última coluna.".into(),
        );
    }

    let mut columns = Vec::new();
    for column in &worksheet.cols {
        if insert && (column.min..=column.max).contains(&first) && column.min < first {
            columns.push(Col {
                max: first - 1,
                ..column.clone()
            });
            if let Some(min) = transform.map_index(first) {
                let max = transform.map_index(column.max).unwrap_or(LAST_COLUMN);
                columns.push(Col {
                    min,
                    max,
                    ..column.clone()
                });
            }
        } else if let Some((min, max)) = transform.map_physical_range(column.min, column.max) {
            columns.push(Col {
                min,
                max,
                ..column.clone()
            });
        }
    }
    if insert
        && let Some(donor) = worksheet
            .cols
            .iter()
            .find(|column| (column.min..=column.max).contains(&(first - 1)))
    {
        columns.push(Col {
            min: first,
            max: last,
            hidden: false,
            ..donor.clone()
        });
    }
    columns.sort_unstable_by_key(|column| column.min);

    let mut filter = None;
    let mut refresh_filter_at = None;
    if let Some(current) = book.saved_filters.get(&sheet) {
        let affected_filter = first <= current.right && (insert || last >= current.left);
        if let Some((left, right)) = transform.map_physical_range(current.left, current.right) {
            if !affected_filter && (left, right) == (current.left, current.right) {
                filter = Some(current.clone());
            } else if let Some(criteria) = &current.criteria {
                let rules = criteria
                    .iter()
                    .filter_map(|(&column, criterion)| {
                        Some((transform.map_index(column)?, criterion.clone()))
                    })
                    .collect::<super::FilterCriteria>();
                if rules.len() != criteria.len() {
                    refresh_filter_at = Some((current.top + 1, current.bottom));
                }
                filter = Some(SavedFilter::for_criteria(
                    current.top,
                    current.bottom,
                    left,
                    right,
                    rules,
                )?);
            } else if current.column.is_none() || right - left == current.right - current.left {
                let mut shifted = current.clone();
                shifted.shift_columns(left, right);
                filter = Some(shifted);
            } else {
                return Err(
                    "Limpe o filtro avançado antes de editar as colunas do intervalo.".into(),
                );
            }
        } else if current.column.is_some() {
            refresh_filter_at = Some((current.top + 1, current.bottom));
        }
    }
    let sort = book
        .saved_sorts
        .get(&sheet)
        .map(|sort| sort.remap_columns(|a, b| transform.map_physical_range(a, b)))
        .transpose()?
        .flatten();

    Ok(ColumnEdit {
        sheet,
        frozen_columns: if first > worksheet.frozen_columns {
            worksheet.frozen_columns
        } else if insert {
            (worksheet.frozen_columns + amount).min(LAST_COLUMN - 1)
        } else {
            worksheet.frozen_columns - (worksheet.frozen_columns.min(last) - first + 1)
        },
        first,
        last,
        insert,
        row_indices,
        removed: Vec::new(),
        columns,
        filter,
        sort,
        cell_ranges: book.remapped_cell_ranges(sheet, &transform)?,
        refresh_filter_at,
        previous_hidden_rows: None,
        formulas: prepare_formulas(book, &transform)?,
        applied: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserting_columns_cannot_discard_a_cell_at_xfd() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, 7, LAST_COLUMN, "Fim")
            .unwrap();
        assert!(column_edit(&book, 0, 1, 2, true).is_err());
        assert_eq!(
            book.get_formatted_cell_value(0, 7, LAST_COLUMN).unwrap(),
            "Fim"
        );
    }
}
