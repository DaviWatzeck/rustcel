use ironcalc::base::outline::{AxisOutline, OutlineGroup, WorksheetOutline};

use super::{Book, GridTransform, Result, set_hidden_rows};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineAxis {
    Rows,
    Columns,
}

impl OutlineAxis {
    pub fn list(self, outline: &WorksheetOutline) -> &AxisOutline {
        match self {
            Self::Rows => &outline.rows,
            Self::Columns => &outline.columns,
        }
    }

    pub fn summary_after(self, outline: &WorksheetOutline) -> bool {
        match self {
            Self::Rows => outline.summary_below,
            Self::Columns => outline.summary_right,
        }
    }

    fn put(self, outline: &mut WorksheetOutline, list: AxisOutline) {
        match self {
            Self::Rows => outline.rows = list,
            Self::Columns => outline.columns = list,
        }
    }

    fn limit(self) -> i32 {
        match self {
            Self::Rows => 1_048_576,
            Self::Columns => 16_384,
        }
    }
}

#[derive(Clone, Copy)]
pub enum OutlineAction {
    Group(i32, i32),
    Ungroup(i32, i32),
    Toggle(OutlineGroup),
    ShowLevel(u8),
    Clear,
}

pub struct OutlineEdit {
    sheet: u32,
    other: WorksheetOutline,
}

impl OutlineEdit {
    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let current = &mut book.workbook.worksheet_mut(self.sheet)?.outline;
        let update_rows = current.rows.hidden_spans() != self.other.rows.hidden_spans();
        std::mem::swap(current, &mut self.other);
        if update_rows {
            book.recalculate_filter_dependents(self.sheet);
        }
        Ok(())
    }
}

impl Book {
    pub fn edit_outline(
        &mut self,
        sheet: u32,
        axis: OutlineAxis,
        action: OutlineAction,
    ) -> Result<Option<OutlineEdit>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let current = &worksheet.outline;
        let list = axis.list(current);
        let next = match action {
            OutlineAction::Group(first, last) | OutlineAction::Ungroup(first, last) => {
                let limit = axis.limit();
                if first < 1 || first > last || last > limit {
                    return Err("Selecione um intervalo válido para a estrutura de tópicos.".into());
                }
                let group = matches!(action, OutlineAction::Group(..));
                let after = axis.summary_after(current);
                if group && (after && last == limit || !after && first == 1) {
                    return Err(
                        "Deixe uma linha ou coluna disponível para o botão do grupo.".into(),
                    );
                }
                list.change_depth(first, last, if group { 1 } else { -1 })
                    .ok_or("A estrutura de tópicos suporta até oito níveis.")?
            }
            OutlineAction::Toggle(target) => {
                let mut groups = list.groups().to_vec();
                let Some(group) = groups.iter_mut().find(|group| **group == target) else {
                    return Ok(None);
                };
                group.collapsed = !group.collapsed;
                AxisOutline::from_groups(groups)
            }
            OutlineAction::ShowLevel(level) => {
                if !(1..=list.max_depth() + 1).contains(&level) {
                    return Err("Nível de tópicos inválido.".into());
                }
                AxisOutline::from_groups(
                    list.groups()
                        .iter()
                        .map(|group| OutlineGroup {
                            collapsed: group.depth >= level,
                            ..*group
                        })
                        .collect(),
                )
            }
            OutlineAction::Clear => AxisOutline::default(),
        };
        if next == *list {
            return Ok(None);
        }
        let hidden_count: i32 = next
            .hidden_spans()
            .iter()
            .map(|&(first, last)| last - first + 1)
            .sum();
        if hidden_count != 0 {
            let outside = match axis {
                OutlineAxis::Rows => worksheet
                    .rows
                    .iter()
                    .filter(|row| row.hidden && !next.hides(row.r))
                    .count() as i32,
                OutlineAxis::Columns => {
                    let mut raw_hidden = vec![false; axis.limit() as usize];
                    for col in worksheet.cols.iter().rev() {
                        let first = col.min.max(1);
                        let last = col.max.min(axis.limit());
                        if first <= last {
                            raw_hidden[(first - 1) as usize..last as usize].fill(col.hidden);
                        }
                    }
                    raw_hidden
                        .into_iter()
                        .zip(1..)
                        .filter(|&(hidden, col)| hidden && !next.hides(col))
                        .count() as i32
                }
            };
            if outside + hidden_count >= axis.limit() {
                return Err(
                    "A estrutura precisa manter pelo menos uma linha ou coluna visível.".into(),
                );
            }
        }
        let mut other = current.clone();
        if matches!(action, OutlineAction::Group(..)) {
            other.show_symbols = true;
        }
        axis.put(&mut other, next);
        let mut edit = OutlineEdit { sheet, other };
        edit.swap(self)?;
        Ok(Some(edit))
    }

    pub(super) fn restore_outline_filter_rows(&mut self) {
        for sheet in 0..self.workbook.worksheets.len() as u32 {
            if !std::mem::take(
                &mut self.model.workbook.worksheets[sheet as usize].needs_outline_filter_recovery,
            ) {
                continue;
            }
            let spans = self.workbook.worksheets[sheet as usize]
                .outline
                .rows
                .hidden_spans();
            if spans.is_empty() {
                continue;
            }
            let mut excluded = vec![false; (spans.last().unwrap().1 - spans[0].0 + 1) as usize];
            let origin = spans[0].0;
            let mut changed = false;
            for (_, filter) in self.active_filters(sheet) {
                let Some(criteria) = &filter.criteria else {
                    continue;
                };
                let mut rules = self.compile_criteria(criteria, None);
                if rules.is_empty() {
                    continue;
                }
                let styles = self.date_styles_for(&rules);
                for &(start, end) in spans {
                    for row in start.max(filter.top + 1)..=end.min(filter.bottom) {
                        if !self.matches_criteria(sheet, row, &mut rules, &styles) {
                            excluded[(row - origin) as usize] = true;
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                let rows = &mut self.model.workbook.worksheets[sheet as usize].rows;
                // Keep any raw flags that are outside the outline or came from another filter.
                for row in rows.iter().filter(|row| row.hidden) {
                    if let Some(flag) = excluded.get_mut((row.r - origin) as usize) {
                        *flag = true;
                    }
                }
                set_hidden_rows(rows, origin, excluded);
                self.recalculate_filter_dependents(sheet);
            }
        }
    }
}

pub(super) fn remap_outline(
    outline: &WorksheetOutline,
    transform: &GridTransform<'_>,
) -> Option<WorksheetOutline> {
    let axis = if transform.is_column_edit() {
        OutlineAxis::Columns
    } else if transform.moves_whole_rows() {
        OutlineAxis::Rows
    } else {
        return None;
    };
    let list = axis.list(outline);
    if list.groups().is_empty() {
        return None;
    }
    let mut next = outline.clone();
    let after = axis.summary_after(outline);
    let groups: Vec<_> = list
        .groups()
        .iter()
        .filter_map(|group| {
            let (first, last) = transform.map_physical_range(group.first, group.last)?;
            let mut group = OutlineGroup {
                first,
                last,
                ..*group
            };
            group.collapsed &= (1..=axis.limit()).contains(&group.summary(after));
            Some(group)
        })
        .collect();
    // A deletion can bring formerly separated runs of the same level together.
    let mut combined: Vec<OutlineGroup> = Vec::with_capacity(groups.len());
    for group in groups {
        if let Some(previous) = combined.last_mut()
            && previous.depth == group.depth
            && previous.last + 1 >= group.first
        {
            previous.last = previous.last.max(group.last);
            previous.collapsed &= group.collapsed;
        } else {
            combined.push(group);
        }
    }
    axis.put(&mut next, AxisOutline::from_groups(combined));
    (next != *outline).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{AdvancedFilterOptions, GridRange, blank, insertion, open, save};
    use crate::xlsx_filter::DataValidations;
    use ironcalc::base::cell::CellValue;
    use std::{fs::File, io::Read};

    fn apply(book: &mut Book, axis: OutlineAxis, action: OutlineAction) -> OutlineEdit {
        book.edit_outline(0, axis, action).unwrap().unwrap()
    }

    #[test]
    fn nested_levels_recalculate_subtotals_and_undo() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "10\n20\n30\n40\n50").unwrap();
        for (row, fn_code) in [(1, 9), (2, 109)] {
            book.update_cell_with_formula(0, row, 3, format!("=SUBTOTAL({fn_code};A1:A5)"))
                .unwrap();
        }
        book.evaluate();
        let value = |book: &Book, row| book.get_cell_value_by_index(0, row, 3);
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(2, 5));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(2, 3));
        let mut edit = apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(2));
        assert_eq!(value(&book, 1), Ok(CellValue::Number(150.)));
        assert_eq!(value(&book, 2), Ok(CellValue::Number(100.)));
        edit.swap(&mut book).unwrap();
        assert_eq!(value(&book, 2), Ok(CellValue::Number(150.)));
        edit.swap(&mut book).unwrap();
        assert_eq!(value(&book, 2), Ok(CellValue::Number(100.)));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        assert_eq!(value(&book, 2), Ok(CellValue::Number(10.)));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Clear);
        assert_eq!(value(&book, 2), Ok(CellValue::Number(150.)));
    }

    #[test]
    fn native_round_trip_restores_groups_and_value_filter() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Estado\tValor\nNÃO\t10\nSIM\t20\nNÃO\t30\nSIM\t40",
        )
        .unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (5, 2)))
            .unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(3, 4));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        let view = book
            .edit_filter_values(target, vec!["NÃO".into()])
            .unwrap()
            .0
            .unwrap();
        assert_eq!(view.1, [2]);

        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(8, 9));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::Group(6, 8));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::ShowLevel(1));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tópicos.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let sheet = &reopened.workbook.worksheets[0];
        assert_eq!(sheet.outline, book.workbook.worksheets[0].outline);
        assert!(sheet.is_column_hidden(7).unwrap());
        assert_eq!(reopened.saved_view(0).unwrap().1, [2]);

        apply(
            &mut reopened,
            OutlineAxis::Rows,
            OutlineAction::ShowLevel(2),
        );
        assert_eq!(reopened.saved_view(0).unwrap().1, [2, 4]);
        apply(&mut reopened, OutlineAxis::Columns, OutlineAction::Clear);
        assert!(!reopened.is_column_hidden(0, 7).unwrap());
    }

    #[test]
    fn physical_insertion_and_undo_move_outline_with_the_rows() {
        let mut book = blank();
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(5, 8));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        let original = book.workbook.worksheets[0].outline.clone();
        let mut edit = insertion(&book, 0, 7, 8).unwrap();
        edit.swap(&mut book).unwrap();
        let groups = book.workbook.worksheets[0].outline.rows.groups();
        assert_eq!(
            (groups[0].first, groups[0].last, groups[0].collapsed),
            (5, 10, true)
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].outline, original);
    }

    #[test]
    fn shared_summary_and_manual_visibility_survive_xlsx_with_validation_and_table() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Valor\n10\n20\n30\n40\n50")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (6, 1)), "Registros", true)
            .unwrap();
        let validation = r#"<worksheet><extLst><ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="whole" operator="greaterThan"><x14:formula1><xm:f>0</xm:f></x14:formula1><xm:sqref>A2:A6</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst></worksheet>"#;
        book.data_validations
            .insert(0, DataValidations::read(validation).unwrap().unwrap());
        book.edit_rows_hidden(0, 5, 5, true).unwrap();
        book.edit_columns_hidden(0, 5, 7, true).unwrap();
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(2, 6));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(4, 6));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(2));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::Group(4, 8));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::ShowLevel(1));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("outline-with-validation.xlsx");
        save(&book, &path).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert_eq!(xml.matches("<extLst>").count(), 1);
        assert!(xml.find("<tableParts").unwrap() < xml.find("<extLst>").unwrap());
        assert!(xml.contains("<x14:dataValidations"));
        assert!(xml.contains(r#"<row r="4" hidden="1" outlineLevel="2""#));
        assert!(xml.contains(r#"<row r="7" collapsed="1""#));

        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert!(reopened.has_validation(0));
        assert!(reopened.workbook.tables.contains_key("Registros"));
        assert_eq!(
            reopened.workbook.worksheets[0].outline,
            book.workbook.worksheets[0].outline
        );
        assert!(!reopened.is_row_hidden(0, 2).unwrap());
        let mut expand = apply(
            &mut reopened,
            OutlineAxis::Rows,
            OutlineAction::ShowLevel(3),
        );
        assert!(!reopened.is_row_hidden(0, 4).unwrap());
        assert!(reopened.is_row_hidden(0, 5).unwrap());
        expand.swap(&mut reopened).unwrap();
        assert!(reopened.is_row_hidden(0, 4).unwrap());
        apply(
            &mut reopened,
            OutlineAxis::Columns,
            OutlineAction::ShowLevel(2),
        );
        assert!(!reopened.is_column_hidden(0, 4).unwrap());
        assert!((5..=7).all(|column| reopened.is_column_hidden(0, column).unwrap()));
        assert!(!reopened.is_column_hidden(0, 8).unwrap());
    }

    #[test]
    fn advanced_filter_and_collapsed_outline_keep_independent_visibility() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Nome\nAna\nAna\nBia\nCaio")
            .unwrap();
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(3, 4));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        let plan = book
            .plan_advanced_filter(
                0,
                AdvancedFilterOptions {
                    source: GridRange::between((1, 1), (5, 1)),
                    criteria: None,
                    unique: true,
                },
            )
            .unwrap();
        assert_eq!(
            book.apply_advanced_filter(plan).unwrap().0.unwrap().1,
            [2, 5]
        );

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("outline-advanced.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, _) = open(&path).unwrap();
        assert_eq!(reopened.saved_view(0).unwrap().1, [2, 5]);
        apply(
            &mut reopened,
            OutlineAxis::Rows,
            OutlineAction::ShowLevel(2),
        );
        assert_eq!(reopened.saved_view(0).unwrap().1, [2, 4, 5]);
        assert!(reopened.is_row_hidden(0, 3).unwrap());
    }

    #[test]
    fn opening_preserves_filter_results_until_the_user_reapplies_the_filter() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Estado\nSIM\nNÃO\nSIM").unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (4, 1)))
            .unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        book.edit_filter_values(target, vec!["SIM".into()]).unwrap();
        apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(2, 3));
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        book.update_cell_with_text(0, 3, 1, "SIM").unwrap();

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pending-filter.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, _) = open(&path).unwrap();
        apply(
            &mut reopened,
            OutlineAxis::Rows,
            OutlineAction::ShowLevel(2),
        );
        assert_eq!(reopened.saved_view(0).unwrap().1, [2, 4]);
        let (updated, _) = reopened.edit_reapply_filter(0, 1, 1).unwrap();
        assert_eq!(updated.unwrap().1, [2, 3, 4]);
    }

    #[test]
    fn limits_and_native_summary_above_and_left() {
        let mut book = blank();
        book.workbook.worksheets[0].outline.summary_below = false;
        book.workbook.worksheets[0].outline.summary_right = false;
        assert!(
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(1, 2))
                .is_err()
        );
        for _ in 1..=7 {
            apply(&mut book, OutlineAxis::Rows, OutlineAction::Group(5, 6));
        }
        assert!(
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(5, 6))
                .is_err()
        );
        apply(&mut book, OutlineAxis::Rows, OutlineAction::ShowLevel(1));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::Group(2, 4));
        apply(&mut book, OutlineAxis::Columns, OutlineAction::ShowLevel(1));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("resumos.xlsx");
        save(&book, &path).unwrap();
        let (reopened, _) = open(&path).unwrap();
        let outline = &reopened.workbook.worksheets[0].outline;
        assert!(!outline.summary_below && !outline.summary_right);
        assert!(outline.rows.hides(5) && !outline.rows.hides(4));
        assert!(outline.columns.hides(2) && !outline.columns.hides(1));
        assert_eq!(outline.rows.max_depth(), 7);
    }
}
