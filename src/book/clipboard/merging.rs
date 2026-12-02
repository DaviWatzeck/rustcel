use super::{Book, CellState, GridRange, HistoryCell, MAX_COLUMN, MAX_ROW, Result};
use crate::book::{address, table::table_area};
use ironcalc::base::{
    expressions::types::Area,
    types::{Cell, MergedCell, Worksheet},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MergeAction {
    Center,
    Across,
    Cells,
    Unmerge,
}

pub enum MergeOutcome {
    Confirm(usize),
    Applied(MergeEdit),
    Unchanged,
}

pub struct MergeEdit {
    sheet: u32,
    range: GridRange,
    cells: Vec<HistoryCell>,
    merges: Vec<MergedCell>,
    empty_rows: Vec<i32>,
}

fn stored_rows(sheet: &Worksheet, range: GridRange) -> impl Iterator<Item = i32> + '_ {
    sheet
        .sheet_data
        .row_indices()
        .skip_while(move |&row| row < range.top)
        .take_while(move |&row| row <= range.bottom)
}

fn states(sheet: &Worksheet, range: GridRange) -> BTreeMap<(i32, i32), CellState> {
    let mut cells = BTreeMap::new();
    for row in stored_rows(sheet, range) {
        for (col, cell) in sheet
            .sheet_data
            .cells_in_row_between(row, range.left, range.right)
        {
            cells.insert(
                (row, col),
                CellState {
                    cell: Some(cell.into_owned()),
                    link: None,
                },
            );
        }
    }
    for (&(row, col), link) in &sheet.links {
        if range.contains(row, col) {
            cells.entry((row, col)).or_default().link = Some(link.clone());
        }
    }
    cells
}

fn empty_rows(sheet: &Worksheet, range: GridRange) -> Vec<i32> {
    stored_rows(sheet, range)
        .filter(|&row| {
            sheet
                .sheet_data
                .cells_in_row_between(row, 1, MAX_COLUMN)
                .next()
                .is_none()
        })
        .collect()
}

fn has_value(state: &CellState) -> bool {
    !matches!(state.cell, None | Some(Cell::EmptyCell { .. }))
}

impl MergeEdit {
    pub fn swap(&mut self, book: &mut Book) {
        let sheet = &mut book.workbook.worksheets[self.sheet as usize];
        std::mem::swap(&mut sheet.merged_cells, &mut self.merges);
        if !self.cells.is_empty() {
            let current_empty = empty_rows(sheet, self.range);
            for &row in &current_empty {
                sheet.sheet_data.remove_row(row);
            }
            for cell in &mut self.cells {
                cell.swap(sheet);
            }
            for row in std::mem::replace(&mut self.empty_rows, current_empty) {
                sheet.sheet_data.set_row(row, []);
            }
        }
        book.evaluate();
    }
}

impl Book {
    pub fn edit_merge(
        &mut self,
        sheet: u32,
        range: GridRange,
        action: MergeAction,
        confirmed: bool,
    ) -> Result<MergeOutcome> {
        if !(1..=range.bottom).contains(&range.top)
            || range.bottom > MAX_ROW
            || !(1..=range.right).contains(&range.left)
            || range.right > MAX_COLUMN
        {
            return Err("A seleção ultrapassa os limites da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let width = range.right - range.left + 1;
        let height = range.bottom - range.top + 1;
        let intersects_merge = worksheet
            .merged_cells
            .iter()
            .any(|m| m.intersects(range.top, range.left, width, height));
        let area = Area {
            sheet,
            row: range.top,
            column: range.left,
            width,
            height,
        };
        if action == MergeAction::Unmerge {
            if !intersects_merge {
                return Ok(MergeOutcome::Unchanged);
            }
            let edit = MergeEdit {
                sheet,
                range,
                cells: Vec::new(),
                merges: worksheet.merged_cells.clone(),
                empty_rows: Vec::new(),
            };
            self.model.unmerge_cells(&area)?;
            self.evaluate();
            return Ok(MergeOutcome::Applied(edit));
        }
        if width == 1 && (height == 1 || action == MergeAction::Across) {
            return Ok(MergeOutcome::Unchanged);
        }
        if intersects_merge {
            return Err("Desmescle as células existentes antes de mesclar a seleção.".into());
        }
        if self.workbook.tables.values().any(|table| {
            table.sheet_name == worksheet.name
                && table_area(table).is_some_and(|area| {
                    range.top <= area.bottom
                        && area.top <= range.bottom
                        && range.left <= area.right
                        && area.left <= range.right
                })
        }) {
            return Err("Use uma seleção fora da tabela para mesclar células.".into());
        }
        if worksheet.comments.iter().any(|comment| {
            address(&comment.cell_ref).is_some_and(|(row, col)| range.contains(row, col))
        }) {
            return Err("A seleção contém uma anotação vinculada a uma célula.".into());
        }
        let before = states(worksheet, range);
        if before.values().any(CellState::includes_array) {
            return Err("A seleção contém uma fórmula matricial ou seus resultados.".into());
        }
        let mut groups = BTreeMap::<i32, Vec<(i32, i32)>>::new();
        for (&(row, col), state) in &before {
            if has_value(state) || state.link.is_some() {
                let group = if action == MergeAction::Across {
                    row
                } else {
                    range.top
                };
                groups.entry(group).or_default().push((row, col));
            }
        }
        let mut discarded = Vec::new();
        let mut moved_links = Vec::new();
        for (row, occupied) in groups {
            let anchor = (row, range.left);
            if let [cell] = occupied.as_slice() {
                if *cell != anchor
                    && !has_value(&before[cell])
                    && let Some(link) = &before[cell].link
                {
                    moved_links.push((anchor, link.clone()));
                }
            } else {
                discarded.extend(occupied.into_iter().filter(|&cell| cell != anchor));
            }
        }
        if !confirmed && !discarded.is_empty() {
            return Ok(MergeOutcome::Confirm(discarded.len()));
        }
        let mut edit = MergeEdit {
            sheet,
            range,
            cells: Vec::new(),
            merges: worksheet.merged_cells.clone(),
            empty_rows: empty_rows(worksheet, range),
        };
        let worksheet = &mut self.workbook.worksheets[sheet as usize];
        for (row, col) in discarded {
            if let Some(cell) = worksheet.sheet_data.cell_mut(row, col) {
                *cell = Cell::EmptyCell {
                    s: cell.get_style(),
                };
            }
            worksheet.links.remove(&(row, col));
        }
        let result = match action {
            MergeAction::Center => self.model.merge_cells_center(&area),
            MergeAction::Across => self.model.merge_cells_across(&area),
            MergeAction::Cells => self.model.merge_cells(&area),
            MergeAction::Unmerge => unreachable!(),
        };
        let worksheet = &mut self.workbook.worksheets[sheet as usize];
        if result.is_ok() {
            worksheet.links.extend(moved_links);
        }
        let mut after = states(worksheet, range);
        for ((row, column), previous) in before {
            if previous != after.remove(&(row, column)).unwrap_or_default() {
                edit.cells.push(HistoryCell {
                    row,
                    column,
                    previous,
                });
            }
        }
        edit.cells
            .extend(after.into_keys().map(|(row, column)| HistoryCell {
                row,
                column,
                previous: CellState::default(),
            }));
        if let Err(error) = result {
            edit.swap(self);
            return Err(format!("Não foi possível mesclar a seleção. {error}").into());
        }
        self.evaluate();
        Ok(MergeOutcome::Applied(edit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{Link, blank, open, save};
    use ironcalc::base::types::HorizontalAlignment;

    #[test]
    fn merge_confirmation_round_trips_formulas_links_and_styles() {
        let mut book = blank();
        book.update_cell_with_formula(0, 1, 1, "=7+3".into())
            .unwrap();
        book.evaluate();
        book.update_cell_with_text(0, 1, 2, "Anotação".into())
            .unwrap();
        let link = Link::Internal {
            location: "Planilha1!A1".into(),
            tooltip: Some("Detalhes".into()),
        };
        book.workbook.worksheets[0].links.insert((1, 2), link);
        book.workbook.worksheets[0].sheet_data.set_row(2, []);
        let range = GridRange::between((1, 1), (2, 2));
        let original = book.workbook.worksheets[0].clone();
        assert!(matches!(
            book.edit_merge(0, range, MergeAction::Center, false)
                .unwrap(),
            MergeOutcome::Confirm(1)
        ));
        assert_eq!(book.workbook.worksheets[0], original);
        let MergeOutcome::Applied(mut edit) = book
            .edit_merge(0, range, MergeAction::Center, true)
            .unwrap()
        else {
            panic!("expected applied merge")
        };
        assert_eq!(book.get_formatted_cell_value(0, 1, 1).unwrap(), "10");
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), "");
        assert!(book.workbook.worksheets[0].links.is_empty());
        assert_eq!(
            book.get_style_for_cell(0, 1, 1)
                .unwrap()
                .alignment
                .unwrap()
                .horizontal,
            HorizontalAlignment::Center
        );
        edit.swap(&mut book);
        assert_eq!(book.workbook.worksheets[0].sheet_data, original.sheet_data);
        assert_eq!(book.workbook.worksheets[0].links, original.links);
        assert!(book.workbook.worksheets[0].merged_cells.is_empty());
        edit.swap(&mut book);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesclada.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(
            reopened.workbook.worksheets[0].merged_cells,
            book.workbook.worksheets[0].merged_cells
        );
        assert_eq!(reopened.get_formatted_cell_value(0, 1, 1).unwrap(), "10");
        let MergeOutcome::Applied(mut unmerge) = reopened
            .edit_merge(0, range, MergeAction::Unmerge, false)
            .unwrap()
        else {
            panic!("expected unmerge")
        };
        assert!(reopened.workbook.worksheets[0].merged_cells.is_empty());
        assert_eq!(reopened.get_formatted_cell_value(0, 1, 1).unwrap(), "10");
        unmerge.swap(&mut reopened);
        assert_eq!(reopened.workbook.worksheets[0].merged_cells.len(), 1);
    }

    #[test]
    fn merging_across_preserves_one_value_per_row_and_refuses_tables() {
        let mut book = blank();
        book.paste_text(0, (1, 2), "Primeira\t\nManter\tApagar")
            .unwrap();
        let range = GridRange::between((1, 1), (2, 3));
        assert!(matches!(
            book.edit_merge(0, range, MergeAction::Across, false)
                .unwrap(),
            MergeOutcome::Confirm(2)
        ));
        let MergeOutcome::Applied(mut edit) = book
            .edit_merge(0, range, MergeAction::Across, true)
            .unwrap()
        else {
            panic!("expected merge across")
        };
        assert_eq!(book.get_formatted_cell_value(0, 1, 1).unwrap(), "Primeira");
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "");
        assert_eq!(book.workbook.worksheets[0].merged_cells.len(), 2);
        edit.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "Manter");
        let data = GridRange::between((4, 1), (5, 2));
        book.paste_text(0, (4, 1), "Nome\tTotal\nAna\t4").unwrap();
        book.create_table(0, data, "Registros", true).unwrap();
        assert!(book.edit_merge(0, data, MergeAction::Cells, true).is_err());
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "Ana");
    }
}
