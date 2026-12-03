use super::{
    Book, DeletedRows, FormulaEdits, GridRange, GridTransform, Result, RowDataEdit, RowEdit,
    SortTarget, TableBandEdit, TableEdit, address, number_to_column, remap_sort, resize_filter,
    table_limits,
};
use std::collections::{HashMap, HashSet};

pub struct DuplicateRemoval {
    pub edit: Option<RowEdit>,
    pub removed: usize,
    pub remaining: usize,
}

impl Book {
    pub fn remove_duplicates(
        &mut self,
        target: SortTarget,
        columns: &[i32],
    ) -> Result<DuplicateRemoval> {
        let sheet = target.sheet;
        let area = target.area;
        area.validate()?;
        let first = area.top + i32::from(target.has_header || target.fixed_header);
        if first > area.bottom
            || columns.is_empty()
            || columns
                .iter()
                .any(|col| !(area.left..=area.right).contains(col))
        {
            return Err("Escolha pelo menos uma coluna e inclua as linhas de dados.".into());
        }

        if !self.formula_values_current {
            self.evaluate();
        }
        let (removed, offsets, count) = duplicate_rows(self, sheet, area, first, columns)?;
        let mut result = DuplicateRemoval {
            edit: None,
            removed: count as usize,
            remaining: (area.bottom - first + 1 - count) as usize,
        };
        if count == 0 {
            return Ok(result);
        }
        let first_removed = removed
            .iter()
            .position(|flag| *flag)
            .expect("duplicate row") as i32;
        let worksheet = self.workbook.worksheet(sheet)?;
        let table = target
            .table
            .as_ref()
            .map(|name| {
                table_limits(self, sheet, area.top, area.left)
                    .filter(|table| &table.name == name)
                    .ok_or("A tabela da seleção não está mais disponível.")
            })
            .transpose()?;
        let bottom = table
            .as_ref()
            .map_or(area.bottom, |table| table.area.bottom);
        let affected = GridRange {
            top: first_removed,
            bottom,
            ..area
        };
        if worksheet.merged_cells.iter().any(|merge| {
            merge.intersects(
                first,
                area.left,
                area.right - area.left + 1,
                bottom - first + 1,
            )
        }) {
            return Err("Remover Duplicatas exige um intervalo sem células mescladas.".into());
        }
        if worksheet.comments.iter().any(|comment| {
            address(&comment.cell_ref).is_some_and(|(row, col)| affected.contains(row, col))
        }) {
            return Err("Remover Duplicatas ainda não move células com comentários.".into());
        }
        let deleted = DeletedRows::new(sheet, &removed, &offsets, count).bounded_to(bottom);
        let columns = (area.left, area.right);
        let transform = GridTransform::delete_rows(&deleted, Some(columns));
        let cell_ranges = self.remapped_cell_ranges(sheet, &transform)?;
        let formulas = FormulaEdits::prepare(self, &transform)?;
        let remap_rows = |a, b| transform.map_physical_range(a, b);
        let previous_sort = self.saved_sorts.get(&sheet);
        let saved_sort = previous_sort
            .map(|sort| sort.remap_rows_in_band(affected, remap_rows))
            .transpose()?
            .flatten();
        let clear_sheet_sort = previous_sort != saved_sort.as_ref();

        let table_name = target.table.as_deref();
        let part = table_name.and_then(|name| self.table_parts.get(name));
        let sheet_filter = self.saved_filters.get(&sheet).filter(|filter| {
            GridRange::between((filter.top, filter.left), (filter.bottom, filter.right))
                .intersection(affected)
                .is_some()
        });
        let filter = if table_name.is_some() {
            part.and_then(|part| part.filter.as_ref())
        } else {
            sheet_filter
        };
        let shrink_filter = filter.is_some_and(|filter| {
            table_name.is_some()
                || (filter.top, filter.left, filter.bottom, filter.right)
                    == (area.top, area.left, area.bottom, area.right)
        });
        let active_filter = filter.filter(|filter| filter.column.is_some());
        if let Some(filter) = active_filter {
            if filter.criteria.is_none() {
                return Err("Limpe o filtro do Excel que não pode ser reaplicado.".into());
            }
            if self.active_filters(sheet).any(|(name, other)| {
                name != table_name && other.top < filter.bottom && other.bottom > filter.top
            }) {
                return Err(
                    "Limpe o outro filtro ativo que compartilha as linhas da seleção.".into(),
                );
            }
        }
        let mut updated_filter = filter.cloned();
        if let Some(filter) = updated_filter.as_mut().filter(|_| shrink_filter) {
            resize_filter(filter, count, true);
        }
        let mut rows = worksheet.rows.clone();
        if let Some(filter) = active_filter.filter(|_| shrink_filter) {
            for row in rows
                .iter_mut()
                .filter(|row| (filter.bottom - count + 1..=filter.bottom).contains(&row.r))
            {
                row.hidden = false;
            }
        }
        let mut tables = Vec::new();
        let mut saved_filter = None;
        if let Some(table) = table {
            let alternate_xml = part
                .map(|part| {
                    super::rewrite_table_templates(
                        self, part, sheet, &table, &transform, &transform,
                    )
                })
                .transpose()?
                .flatten();
            let left = number_to_column(area.left).unwrap();
            let right = number_to_column(area.right).unwrap();
            tables.push(TableEdit {
                name: table.name,
                reference: format!("{left}{}:{right}{}", area.top, bottom - count),
                filter: updated_filter,
                sort: remap_sort(part.and_then(|part| part.sort.as_ref()), &transform)?,
                empty: false,
                alternate_xml,
            });
        } else if filter.is_some() {
            saved_filter = Some(updated_filter);
        }
        let refresh_filter = active_filter.map(|filter| (filter.top, filter.left));
        let mut edit = RowEdit {
            sheet: sheet as usize,
            frozen_rows: worksheet.frozen_rows,
            data: RowDataEdit::TableBand(TableBandEdit::new(
                &worksheet.sheet_data,
                columns,
                &transform,
            )),
            rows,
            tables,
            saved_filter,
            saved_sort,
            clear_sheet_sort,
            cell_ranges,
            formulas,
            applied: false,
        };
        edit.swap(self)?;
        if let Some((row, column)) = refresh_filter
            && let Err(error) = self.edit_reapply_filter(sheet, row, column)
        {
            edit.swap(self)?;
            return Err(error);
        }
        result.edit = Some(edit);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, NumberFormat, NumberPreset, TotalFunction, blank};

    #[test]
    fn duplicates_compare_displayed_values_and_leave_neighbor_cells_in_place() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tNome\tTotal\tVizinho\n10\tAna\t=10+5\t1\n11\tana\t15\t2\n12\tBia\t15\t3\n13\tBia\t15\t4\n14\tBia\t15\t5\n99\tLimite\t100\t6",
        )
        .unwrap();
        book.format_grid(
            0,
            GridRange::between((5, 3), (5, 3)),
            &FormatPatch {
                number: Some(NumberFormat {
                    preset: NumberPreset::Number,
                    decimals: 2,
                    grouping: false,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        book.paste_text(0, (1, 6), "=A4\n=A7").unwrap();
        let selection = GridRange::between((1, 1), (6, 3));
        let mut target = book.sort_target(0, selection, (1, 1)).unwrap();
        target.has_header = true;
        let result = book.remove_duplicates(target, &[2, 3]).unwrap();
        assert_eq!((result.removed, result.remaining), (2, 3));

        let shown = |book: &Book, row, col| book.get_formatted_cell_value(0, row, col).unwrap();
        assert_eq!(shown(&book, 1, 1), "ID");
        assert_eq!(shown(&book, 2, 1), "10");
        assert_eq!(shown(&book, 3, 1), "12");
        assert_eq!(shown(&book, 4, 1), "13");
        assert_eq!(shown(&book, 5, 1), "");
        assert_eq!(shown(&book, 6, 1), "");
        assert_eq!(shown(&book, 7, 1), "99");
        assert_eq!(shown(&book, 3, 4), "2");
        assert_eq!(book.get_localized_cell_content(0, 1, 6).unwrap(), "=A3");
        assert_eq!(book.get_localized_cell_content(0, 2, 6).unwrap(), "=A7");
        assert_eq!(book.get_style_for_cell(0, 4, 3).unwrap().num_fmt, "0.00");

        let mut edit = result.edit.unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(shown(&book, 3, 1), "11");
        assert_eq!(shown(&book, 6, 1), "14");
        assert_eq!(book.get_localized_cell_content(0, 1, 6).unwrap(), "=A4");
        edit.swap(&mut book).unwrap();
        assert_eq!(shown(&book, 3, 1), "12");
    }

    #[test]
    fn duplicates_resize_a_filtered_table_and_move_totals_with_xlsx_roundtrip() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Nome\tValor\nAna\t10\nana\t20\nBia\t30\nCaio\t40",
        )
        .unwrap();
        let area = GridRange::between((1, 1), (5, 2));
        book.create_table(0, area, "Registros", true).unwrap();
        book.edit_totals(0, (2, 2), true, Some(TotalFunction::Sum))
            .unwrap()
            .unwrap();
        book.paste_text(0, (7, 1), "Rodapé").unwrap();
        let filter = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(filter, vec!["Bia".into(), "Caio".into()])
            .unwrap();

        let target = book
            .sort_target(0, GridRange::between((4, 1), (4, 1)), (4, 1))
            .unwrap();
        assert!(target.fixed_header);
        let result = book.remove_duplicates(target, &[1]).unwrap();
        assert_eq!((result.removed, result.remaining), (1, 3));
        assert_eq!(book.workbook.tables["Registros"].reference, "A1:B5");
        let visible = |book: &Book| book.saved_view_at(0, 1, 1).unwrap().1;
        assert_eq!(visible(&book), [3, 4]);
        assert_eq!(book.get_formatted_cell_value(0, 5, 2).unwrap(), "70");
        assert_eq!(book.get_formatted_cell_value(0, 7, 1).unwrap(), "Rodapé");

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("deduplicada.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(reopened.workbook.tables["Registros"].reference, "A1:B5");
        assert_eq!(visible(&reopened), [3, 4]);
        assert_eq!(reopened.get_formatted_cell_value(0, 5, 2).unwrap(), "70");

        let mut edit = result.edit.unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.tables["Registros"].reference, "A1:B6");
        assert_eq!(visible(&book), [4, 5]);
        edit.swap(&mut book).unwrap();
        assert_eq!(visible(&book), [3, 4]);
        assert_eq!(book.get_formatted_cell_value(0, 5, 2).unwrap(), "70");
    }
}

fn duplicate_rows(
    book: &Book,
    sheet: u32,
    area: GridRange,
    first: i32,
    columns: &[i32],
) -> Result<(Vec<bool>, Vec<i32>, i32)> {
    let mut values = HashMap::<String, u32>::new();
    let mut shared = HashMap::new();
    let mut seen = HashSet::<Box<[u32]>>::new();
    let mut key = Vec::with_capacity(columns.len());
    let mut removed = vec![false; first as usize];
    let mut offsets = vec![0; first as usize];
    let mut count = 0;
    for row in first..=area.bottom {
        key.clear();
        for &column in columns {
            let mut intern = |text: &str| {
                let index = values.len() as u32;
                *values.entry(text.to_lowercase()).or_insert(index)
            };
            let index = if let Some((id, text)) = book.shared_filter_label(sheet, row, column) {
                *shared.entry(id).or_insert_with(|| intern(text))
            } else {
                intern(&book.get_formatted_cell_value(sheet, row, column)?)
            };
            key.push(index);
        }
        let duplicate = seen.contains(key.as_slice());
        if duplicate {
            count += 1;
        } else {
            seen.insert(key.as_slice().into());
        }
        removed.push(duplicate);
        offsets.push(count);
    }
    Ok((removed, offsets, count))
}
