use super::{Book, GridRange, Result, SearchAddress, WatchCells};
use std::collections::HashMap;

const MAX_ADDITION: usize = 10_000;

pub struct WatchEdit {
    sheets: HashMap<u32, WatchCells>,
}

impl WatchEdit {
    pub fn swap(&mut self, book: &mut Book) {
        for (&sheet, cells) in &mut self.sheets {
            book.swap_watches(sheet, cells);
        }
    }
}

impl Book {
    pub fn watch_addresses(&self) -> Vec<SearchAddress> {
        let mut addresses: Vec<_> = self
            .watched_cells
            .iter()
            .flat_map(|(&sheet, cells)| {
                cells
                    .iter()
                    .map(move |&(row, column)| SearchAddress { sheet, row, column })
            })
            .collect();
        addresses.sort_unstable();
        addresses
    }

    /// Adds one inspection for each distinct cell. The change is atomic.
    pub fn add_watches(
        &mut self,
        sheet: u32,
        cells: impl IntoIterator<Item = (i32, i32)>,
    ) -> Result<(usize, Option<WatchEdit>)> {
        self.workbook.worksheet(sheet)?;
        let mut updated = self.watched_cells.get(&sheet).cloned().unwrap_or_default();
        let before = updated.len();
        for (index, (row, column)) in cells.into_iter().enumerate() {
            if index >= MAX_ADDITION {
                return Err("Selecione até 10.000 células por vez para inspecionar.".into());
            }
            GridRange::between((row, column), (row, column)).validate()?;
            updated.insert((row, column));
        }
        let added = updated.len() - before;
        if added == 0 {
            return Ok((0, None));
        }
        let mut edit = WatchEdit {
            sheets: HashMap::from([(sheet, updated)]),
        };
        edit.swap(self);
        Ok((added, Some(edit)))
    }

    pub fn remove_watches(
        &mut self,
        addresses: impl IntoIterator<Item = SearchAddress>,
    ) -> Option<WatchEdit> {
        let mut sheets = HashMap::new();
        for SearchAddress { sheet, row, column } in addresses {
            if let Some(existing) = self
                .watched_cells
                .get(&sheet)
                .filter(|cells| cells.contains(&(row, column)))
            {
                sheets
                    .entry(sheet)
                    .or_insert_with(|| existing.clone())
                    .remove(&(row, column));
            }
        }
        let mut edit = WatchEdit { sheets };
        if edit.sheets.is_empty() {
            return None;
        }
        edit.swap(self);
        Some(edit)
    }

    pub(super) fn swap_watches(&mut self, sheet: u32, cells: &mut WatchCells) {
        let previous = self.watched_cells.remove(&sheet).unwrap_or_default();
        if !cells.is_empty() {
            self.watched_cells.insert(sheet, std::mem::take(cells));
        }
        *cells = previous;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{TabAction, blank, open, save};
    use std::{fs::File, io::Read};

    #[test]
    fn watch_cells_round_trip_xlsx_and_follow_tab_moves() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "7\t=A1*6").unwrap();
        assert_eq!(book.add_watches(0, [(1, 2), (1, 2)]).unwrap().0, 1);
        assert_eq!(book.add_watches(0, [(1, 2)]).unwrap().0, 0);
        assert!(book.add_watches(0, [(2, 2), (0, 1)]).is_err());
        assert_eq!(book.add_watches(1, [(5, 3)]).unwrap().0, 1);
        let mut moved = book
            .edit_tab(TabAction::Move { sheet: 1, to: 0 })
            .unwrap()
            .unwrap();
        let watched = book.watch_addresses();
        assert_eq!(
            watched
                .iter()
                .map(|cell| (cell.sheet, cell.row, cell.column))
                .collect::<Vec<_>>(),
            [(0, 5, 3), (1, 1, 2)]
        );
        moved.swap(&mut book).unwrap();
        moved.swap(&mut book).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Inspeções.xlsx");
        save(&book, &path).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains(r#"<cellWatches><cellWatch r="C5"/></cellWatches>"#));
        let (mut saved, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(saved.watch_addresses(), watched);
        let mut removed = saved.remove_watches(watched.clone()).unwrap();
        assert!(saved.watch_addresses().is_empty());
        removed.swap(&mut saved);
        assert_eq!(saved.watch_addresses(), watched);
    }

    #[test]
    fn watches_follow_inserted_rows_and_columns_and_return_on_undo() {
        let mut book = blank();
        book.paste_text(0, (2, 2), "7").unwrap();
        book.add_watches(0, [(2, 2), (4, 3)]).unwrap();
        let original = book.watch_addresses();
        let mut rows = crate::book::insertion(&book, 0, 2, 2).unwrap();
        rows.swap(&mut book).unwrap();
        let mut columns = crate::book::column_edit(&book, 0, 2, 2, true).unwrap();
        columns.swap(&mut book).unwrap();
        assert_eq!(
            book.watch_addresses()
                .iter()
                .map(|at| (at.row, at.column))
                .collect::<Vec<_>>(),
            [(3, 3), (5, 4)]
        );
        columns.swap(&mut book).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(book.watch_addresses(), original);
        let mut deletion = crate::book::column_edit(&book, 0, 2, 2, false).unwrap();
        deletion.swap(&mut book).unwrap();
        assert_eq!(
            book.watch_addresses()
                .iter()
                .map(|at| (at.row, at.column))
                .collect::<Vec<_>>(),
            [(4, 2)]
        );
        deletion.swap(&mut book).unwrap();
        assert_eq!(book.watch_addresses(), original);
    }
}
