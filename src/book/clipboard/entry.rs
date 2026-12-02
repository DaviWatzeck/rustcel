use super::{
    Book, CellReferenceRC, GridRange, Result, ValidationConfirmation, ValueEntry, WriteValue,
    get_language, get_locale, to_localized_string,
};
use crate::{book::CellScope, xlsx_filter::ListRule};

fn cell_count(range: GridRange) -> u64 {
    u64::from((range.bottom - range.top + 1) as u32)
        * u64::from((range.right - range.left + 1) as u32)
}

impl Book {
    pub fn prepare_selection_entry(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        scope: CellScope<'_>,
        entry: &str,
    ) -> Result<ValueEntry> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let range = scope.bounds(worksheet);
        range.validate()?;
        GridRange::between(origin, origin).validate()?;
        let areas = match scope {
            CellScope::Areas(areas) => Some(areas),
            _ => None,
        };
        let selected_count = |target| {
            range.intersection(target).map_or(0, |overlap| {
                areas.map_or_else(|| cell_count(overlap), |areas| areas.cells_in(overlap))
            })
        };
        let mut merges = Vec::new();
        for merge in &worksheet.merged_cells {
            let extent = GridRange::between(
                (merge.row, merge.column),
                (merge.last_row(), merge.last_column()),
            );
            let selected = selected_count(extent);
            if selected != 0 {
                if selected != cell_count(extent) {
                    return Err("Inclua a célula mesclada inteira na seleção.".into());
                }
                merges.push(*merge);
            }
        }
        let includes = |row, column| {
            areas.is_none_or(|areas| areas.contains(row, column))
                && !merges.iter().any(|merge| {
                    merge.contains(row, column) && (row, column) != (merge.row, merge.column)
                })
        };
        if entry.is_empty() {
            let edit = self.clear_stored_cells(sheet, range, false, includes)?;
            return Ok(ValueEntry::Applied(Some(edit)));
        }

        let sheet_name = worksheet.name.clone();
        let format = self
            .model
            .get_style_for_cell(sheet, origin.0, origin.1)?
            .num_fmt;
        let force_text = format == "@" && !entry.starts_with('\'');
        let formula = if force_text {
            None
        } else {
            self.model
                .parse_user_input_formula(sheet, origin.0, origin.1, entry)
                .map_err(|_| "Revise a fórmula antes de preencher a seleção.")?
        };
        let language = get_language(&self.get_language())?;
        let locale = get_locale(&self.get_locale())?;
        let appends = self.table_appends(sheet, range, |target| selected_count(target) > 0)?;
        let widths = self.table_widths(
            sheet,
            range,
            |target| selected_count(target) > 0,
            |column| {
                includes(range.top, column).then_some(entry.strip_prefix('\'').unwrap_or(entry))
            },
        )?;
        let coordinates: Box<dyn Iterator<Item = (i32, i32)> + '_> = if let Some(areas) = areas {
            Box::new(areas.coordinates())
        } else {
            Box::new(
                (range.top..=range.bottom)
                    .flat_map(|row| (range.left..=range.right).map(move |column| (row, column))),
            )
        };
        let writes = coordinates
            .filter(|&(row, column)| includes(row, column))
            .map(|(row, column)| {
                let value = if (row, column) == origin {
                    entry.to_owned()
                } else if force_text {
                    format!("'{entry}")
                } else if let Some(formula) = &formula {
                    let target = CellReferenceRC {
                        sheet: sheet_name.clone(),
                        row,
                        column,
                    };
                    format!(
                        "={}",
                        to_localized_string(formula, &target, locale, language)
                    )
                } else {
                    entry.to_owned()
                };
                (row, column, WriteValue::Input(value))
            });
        let mut edit = self.write_block(sheet, writes, &appends, &widths)?;
        if !self.data_validations.contains_key(&sheet) {
            return Ok(ValueEntry::Applied(Some(edit)));
        }
        let rejected = (|| -> Result<Option<ListRule>> {
            let mut confirmation = None;
            for cell in &edit.cells {
                if !range.contains(cell.row, cell.column) || !includes(cell.row, cell.column) {
                    continue;
                }
                let Some(rule) = self
                    .list_rule(sheet, cell.row, cell.column)
                    .filter(|rule| rule.flag("showErrorMessage"))
                else {
                    continue;
                };
                let actual = self.get_cell_value_by_index(sheet, cell.row, cell.column)?;
                if self.list_accepts(sheet, rule, &actual) {
                    continue;
                }
                if !matches!(rule.property("errorStyle"), Some("warning" | "information")) {
                    return Ok(Some(rule.clone()));
                }
                confirmation.get_or_insert_with(|| rule.clone());
            }
            Ok(confirmation)
        })();
        match rejected {
            Ok(None) => Ok(ValueEntry::Applied(Some(edit))),
            result => {
                edit.swap(self);
                ValidationConfirmation::from_rejected_rule(&result?.expect("rejected rule"), edit)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, ListAlert, ListOrigin, ListSettings, blank};

    #[test]
    fn entry_fills_separate_blanks_with_relative_formulas_and_one_undo() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "11\t\t\t2\n22\tmanter\n33\n44")
            .unwrap();
        let range = GridRange::between((1, 2), (4, 2));
        let styled = GridRange::between((3, 2), (3, 2));
        book.format_grid(
            0,
            styled,
            &FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let blanks = book.select_blank_cells(0, CellScope::Range(range)).unwrap();
        let ValueEntry::Applied(Some(mut edit)) = book
            .prepare_selection_entry(0, (1, 2), CellScope::Areas(&blanks), "=A1+$D$1")
            .unwrap()
        else {
            panic!("entrada em bloco esperada")
        };
        assert_eq!(edit.len(), 3);
        let column = |book: &Book| {
            (1..=4)
                .map(|row| book.get_formatted_cell_value(0, row, 2).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(column(&book), ["13", "manter", "35", "46"]);
        assert_eq!(
            book.get_localized_cell_content(0, 4, 2).unwrap(),
            "=A4+$D$1"
        );
        assert!(book.get_style_for_cell(0, 3, 2).unwrap().font.b);
        edit.swap(&mut book);
        assert_eq!(column(&book), ["", "manter", "", ""]);
        assert!(book.get_style_for_cell(0, 3, 2).unwrap().font.b);
        edit.swap(&mut book);
        assert_eq!(column(&book), ["13", "manter", "35", "46"]);
    }

    #[test]
    fn entry_rolls_back_the_whole_selection_on_stop_and_accepts_warning_as_one_edit() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Original\nManter").unwrap();
        let range = GridRange::between((1, 1), (2, 1));
        let ruled = GridRange::between((2, 1), (2, 1));
        let rule = |alert| ListSettings {
            origin: ListOrigin::Values(vec!["Manter".into()]),
            allow_blank: true,
            show_dropdown: true,
            alert,
        };
        book.edit_validation_list(0, ruled, Some(rule(ListAlert::Stop)))
            .unwrap();
        assert!(
            book.prepare_selection_entry(0, (1, 1), CellScope::Range(range), "Novo")
                .is_err()
        );
        let values = |book: &Book| {
            (1..=2)
                .map(|row| book.get_formatted_cell_value(0, row, 1).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(values(&book), ["Original", "Manter"]);
        book.edit_validation_list(0, ruled, Some(rule(ListAlert::Warning)))
            .unwrap();
        let ValueEntry::Confirm(confirmation) = book
            .prepare_selection_entry(0, (1, 1), CellScope::Range(range), "Novo")
            .unwrap()
        else {
            panic!("aviso de validação esperado")
        };
        assert!(confirmation.warning);
        assert_eq!(values(&book), ["Original", "Manter"]);
        let mut edit = confirmation.accept(&mut book);
        assert_eq!(values(&book), ["Novo", "Novo"]);
        edit.swap(&mut book);
        assert_eq!(values(&book), ["Original", "Manter"]);
    }
}
