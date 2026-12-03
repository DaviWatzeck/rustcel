use super::{
    Book, Result, RowDataEdit, RowEdit, Scope, WholeRowsEdit, address, deletion_with_filter,
    visible_row_span,
};
use crate::formula_rows::{DeletedRows, FormulaEdits, GridTransform, LAST_ROW};
use ironcalc::base::types::{Cell, Row, SheetData, Worksheet};

pub(super) struct InsertedRowsEdit {
    first: i32,
    count: i32,
    moved: Vec<i32>,
    styles: Vec<(i32, Cell)>,
}

impl InsertedRowsEdit {
    pub(super) fn swap(&mut self, data: &mut SheetData, undo: bool) {
        if undo {
            if !self.styles.is_empty() {
                for row in self.first..self.first + self.count {
                    data.remove_row(row);
                }
            }
            for &row in &self.moved {
                data.move_row(row + self.count, row);
            }
        } else {
            for &row in self.moved.iter().rev() {
                data.move_row(row, row + self.count);
            }
            if !self.styles.is_empty() {
                for row in self.first..self.first + self.count {
                    data.set_row(row, self.styles.iter().cloned());
                }
            }
        }
    }
}

pub(super) fn validate_rows(
    book: &Book,
    sheet: u32,
    first: i32,
    last: i32,
    insert: bool,
) -> Result<&Worksheet> {
    if !(1..=LAST_ROW).contains(&first) || !(first..=LAST_ROW).contains(&last) {
        return Err("A seleção ultrapassa os limites da planilha.".into());
    }
    let worksheet = book.workbook.worksheet(sheet)?;
    if book.workbook.tables.values().any(|table| {
        table.sheet_name == worksheet.name
            && table
                .reference
                .split_once(':')
                .and_then(|(_, end)| address(end))
                .is_none_or(|(bottom, _)| bottom >= first)
    }) {
        return Err("A edição de linhas inteiras nesta área exige uma área sem tabelas. Use a exclusão de registros para editar uma tabela filtrada.".into());
    }
    if !worksheet.comments.is_empty() || (insert && !worksheet.conditional_formatting.is_empty()) {
        return Err(
            "A edição desta área exige linhas sem comentários ou regras vinculadas.".into(),
        );
    }
    Ok(worksheet)
}

pub(super) fn prepare_formulas(book: &Book, transform: &GridTransform<'_>) -> Result<FormulaEdits> {
    let has_formulas = book
        .workbook
        .worksheets
        .iter()
        .any(|worksheet| !worksheet.shared_formulas.is_empty());
    let deleting_rows = matches!(transform, GridTransform::Delete(_));
    let conditional_rules = book.has_conditional_rules();
    if has_formulas && (!book.workbook.tables.is_empty() || (!deleting_rows && conditional_rules)) {
        return Err("O ajuste de fórmulas na edição de linhas e colunas exige uma pasta sem tabelas ou formatação condicional.".into());
    }
    if has_formulas
        || !book.workbook.defined_names.is_empty()
        || (deleting_rows && conditional_rules)
    {
        FormulaEdits::prepare(book, transform)
    } else {
        Ok(FormulaEdits::default())
    }
}

pub fn insertion(book: &Book, sheet: u32, first: i32, last: i32) -> Result<RowEdit> {
    let worksheet = validate_rows(book, sheet, first, last, true)?;
    let count = last - first + 1;
    let moved: Vec<_> = worksheet
        .sheet_data
        .row_indices()
        .filter(|row| *row >= first)
        .collect();
    if moved.last().is_some_and(|row| row + count > LAST_ROW)
        || worksheet
            .links
            .keys()
            .any(|&(row, _)| row >= first && row + count > LAST_ROW)
        || worksheet
            .rows
            .iter()
            .any(|row| row.r >= first && row.r + count > LAST_ROW)
        || book
            .saved_filters
            .get(&sheet)
            .is_some_and(|filter| first <= filter.bottom && filter.bottom + count > LAST_ROW)
    {
        return Err(
            "A inserção deslocaria células, hiperlinks ou formatação para além da última linha."
                .into(),
        );
    }
    let transform = GridTransform::Insert {
        sheet,
        first,
        count,
    };
    let template = first - 1;
    let styles = worksheet
        .sheet_data
        .cells_in_row_between(template, 1, 16_384)
        .filter_map(|(column, cell)| {
            let s = cell.get_style();
            (s != 0).then_some((column, Cell::EmptyCell { s }))
        })
        .collect();
    let mut rows: Vec<_> = worksheet
        .rows
        .iter()
        .map(|row| {
            let mut adjusted = row.clone();
            if adjusted.r >= first {
                adjusted.r += count;
            }
            adjusted
        })
        .collect();
    if let Some(donor) = worksheet
        .rows
        .iter()
        .find(|r| r.r == template && (r.custom_format || r.custom_height))
    {
        rows.extend((first..=last).map(|r| Row {
            r,
            hidden: false,
            ..donor.clone()
        }));
    }
    let saved_filter = book.saved_filters.get(&sheet).map(|saved| {
        let mut filter = saved.clone();
        let (top, bottom) = transform
            .map_physical_range(filter.top, filter.bottom)
            .expect("filter fits worksheet");
        filter.set_rows(top, bottom);
        Some(filter)
    });
    Ok(RowEdit {
        sheet: sheet as usize,
        frozen_rows: if first <= worksheet.frozen_rows {
            (worksheet.frozen_rows + count).min(LAST_ROW - 1)
        } else {
            worksheet.frozen_rows
        },
        data: RowDataEdit::InsertedRows(InsertedRowsEdit {
            first,
            count,
            moved,
            styles,
        }),
        rows,
        tables: Vec::new(),
        cell_ranges: book.remapped_cell_ranges(sheet, &transform)?,
        saved_filter,
        saved_sort: book
            .saved_sorts
            .get(&sheet)
            .map(|sort| sort.remap_rows(|a, b| transform.map_physical_range(a, b)))
            .transpose()?
            .flatten(),
        clear_sheet_sort: true,
        formulas: prepare_formulas(book, &transform)?,
        applied: false,
    })
}

pub fn selected_row_deletion(
    book: &Book,
    sheet: u32,
    first: i32,
    last: i32,
) -> Result<(RowEdit, usize)> {
    let worksheet = validate_rows(book, sheet, first, last, false)?;
    let saved = book.saved_filters.get(&sheet);
    let active = saved.filter(|filter| filter.column.is_some());
    if let Some(active) = active
        && book.range_filter_contains_rows(sheet, first, last)
    {
        let filter = book.describe_filter(sheet, None, active);
        let visible = book.visible_filter_rows(&filter);
        let selected = &visible[visible_row_span(&visible, first, last)];
        return deletion_with_filter(book, &filter, selected, Scope::Sheet, true)
            .map(|edit| (edit, selected.len()));
    }
    let mut removed = vec![false; last as usize + 1];
    removed[first as usize..=last as usize].fill(true);
    if let Some(filter) = active {
        for row in worksheet.rows.iter().filter(|row| row.hidden) {
            if (first.max(filter.top + 1)..=last.min(filter.bottom)).contains(&row.r) {
                removed[row.r as usize] = false;
            }
        }
    }
    delete_row_mask(book, sheet, worksheet, &removed, None, None)
}

pub(super) fn delete_row_mask(
    book: &Book,
    sheet: u32,
    worksheet: &Worksheet,
    removed: &[bool],
    retained_outline: Option<&ironcalc::base::outline::WorksheetOutline>,
    remove_subtotal_breaks_at: Option<i32>,
) -> Result<(RowEdit, usize)> {
    let saved = book.saved_filters.get(&sheet);
    let active = saved.filter(|filter| filter.column.is_some());
    let mut count = 0;
    let offsets: Vec<_> = removed
        .iter()
        .map(|flag| {
            count += i32::from(*flag);
            count
        })
        .collect();
    if count == 0 {
        return Err("Nenhuma linha visível na seleção.".into());
    }
    let deleted = DeletedRows::new(sheet, removed, &offsets, count);
    let transform = GridTransform::Delete(&deleted);
    let mut cell_ranges = book.remapped_cell_ranges(sheet, &transform)?;
    if let Some(header) = remove_subtotal_breaks_at {
        cell_ranges.breaks =
            book.prepare_subtotal_page_breaks(sheet, Some(header), None, Some(&transform))?;
    }
    if let Some(outline) = retained_outline {
        cell_ranges.outline = Some(
            super::outline::remap_outline(outline, &transform).unwrap_or_else(|| outline.clone()),
        );
    }
    let removes_header = saved.is_some_and(|filter| transform.map_index(filter.top).is_none());
    let rows = worksheet
        .rows
        .iter()
        .filter_map(|row| {
            let mut adjusted = row.clone();
            adjusted.r = transform.map_index(row.r)?;
            if removes_header
                && active.is_some_and(|filter| (filter.top + 1..=filter.bottom).contains(&row.r))
            {
                adjusted.hidden = false;
            }
            Some(adjusted)
        })
        .collect();
    let saved_filter = saved.map(|old| {
        let top = transform.map_index(old.top)?;
        // Filter boundaries describe physical rows, including rows that are now beyond its end.
        let at_bottom = offsets.get(old.bottom as usize).copied().unwrap_or(count);
        let mut filter = old.clone();
        filter.set_rows(top, old.bottom - at_bottom);
        Some(filter)
    });
    Ok((
        RowEdit {
            sheet: sheet as usize,
            frozen_rows: {
                let frozen = worksheet.frozen_rows.max(0);
                frozen - offsets.get(frozen as usize).copied().unwrap_or(count)
            },
            data: RowDataEdit::WholeRows(WholeRowsEdit::new(
                &worksheet.sheet_data,
                removed,
                &offsets,
                count,
            )),
            rows,
            tables: Vec::new(),
            cell_ranges,
            saved_filter,
            saved_sort: book
                .saved_sorts
                .get(&sheet)
                .map(|sort| sort.remap_rows(|a, b| transform.map_physical_range(a, b)))
                .transpose()?
                .flatten(),
            clear_sheet_sort: true,
            formulas: prepare_formulas(book, &transform)?,
            applied: false,
        },
        count as usize,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_row_edits_and_broken_references_survive_reopening() {
        let mut book = super::super::blank();
        let sheet = book.workbook.worksheets[0].name.clone();
        let original = format!("{sheet}!$B$3");
        book.update_cell_with_number(0, 3, 2, 20.0).unwrap();
        book.new_defined_name("Ponto", None, &original).unwrap();

        let mut insert = insertion(&book, 0, 3, 3).unwrap();
        insert.swap(&mut book).unwrap();
        assert!(book.workbook.defined_names[0].formula.ends_with("!$B$4"));
        insert.swap(&mut book).unwrap();
        assert!(book.workbook.defined_names[0].formula.ends_with("!$B$3"));

        book.update_cell_with_formula(0, 1, 3, "=Ponto".into())
            .unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(0, 1, 3).unwrap(), "20");
        let (mut delete, _) = selected_row_deletion(&book, 0, 3, 3).unwrap();
        delete.swap(&mut book).unwrap();
        assert!(book.workbook.defined_names[0].formula.ends_with("!#REF!"));
        assert_eq!(book.get_formatted_cell_value(0, 1, 3).unwrap(), "#REF!");
        delete.swap(&mut book).unwrap();
        assert!(book.workbook.defined_names[0].formula.ends_with("!$B$3"));
        assert_eq!(book.get_formatted_cell_value(0, 1, 3).unwrap(), "20");

        delete.swap(&mut book).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("Nomes.xlsx");
        super::super::save(&book, &destination).unwrap();
        let (reopened, limitations) = super::super::open(&destination).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(reopened.get_formatted_cell_value(0, 1, 3).unwrap(), "#REF!");
        assert!(
            reopened.workbook.defined_names[0]
                .formula
                .ends_with("!#REF!")
        );
    }

    #[test]
    fn rejects_insertion_when_it_would_push_a_cell_out_of_the_sheet() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, LAST_ROW, 1, "Fim").unwrap();
        assert!(insertion(&book, 0, 500, 502).is_err());
        assert_eq!(
            book.get_formatted_cell_value(0, LAST_ROW, 1).unwrap(),
            "Fim"
        );
    }
}
