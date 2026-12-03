use super::{Book, GridRange, Result};
use crate::{
    formula_rows::GridTransform,
    xlsx_filter::{PageBreak, PageBreakAxisEdit, PageBreaks},
};

#[derive(Clone, Copy)]
pub enum PageBreakAction {
    Insert,
    Remove,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageBreakDirection {
    Horizontal,
    Vertical,
}

pub struct PageBreakEdit {
    sheet: u32,
    other: PageBreaks,
}

impl PageBreakEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        book.workbook.worksheet(self.sheet)?;
        let layout = book.print_layouts.entry(self.sheet).or_default();
        std::mem::swap(&mut layout.breaks, &mut self.other);
        if layout.is_empty() {
            book.print_layouts.remove(&self.sheet);
        }
        Ok(())
    }
}

impl Book {
    pub fn page_breaks(&self, sheet: u32) -> (&[PageBreak], &[PageBreak]) {
        self.print_layouts.get(&sheet).map_or((&[], &[]), |layout| {
            (
                layout.breaks.rows.entries.as_slice(),
                layout.breaks.columns.as_slice(),
            )
        })
    }

    pub(super) fn has_subtotal_page_breaks(&self, sheet: u32, header: i32) -> bool {
        self.print_layouts
            .get(&sheet)
            .is_some_and(|layout| layout.breaks.rows.has_subtotals(header))
    }

    pub(super) fn prepare_subtotal_page_breaks(
        &self,
        sheet: u32,
        removed: Option<i32>,
        added: Option<(i32, Vec<i32>)>,
        transform: Option<&GridTransform<'_>>,
    ) -> Result<Option<PageBreakAxisEdit>> {
        let original = self
            .print_layouts
            .get(&sheet)
            .map(|layout| &layout.breaks.rows);
        let mut updated = original.cloned().unwrap_or_default();
        if let Some(header) = removed {
            updated.remove_subtotals(header);
        }
        if let Some(transform) = transform {
            updated = updated.remap(transform);
        }
        if let Some((header, boundaries)) = added {
            updated.insert_subtotal_breaks(header, boundaries)?;
        }
        Ok((original != Some(&updated)).then_some(PageBreakAxisEdit::Rows(updated)))
    }

    pub(super) fn swap_page_break_axis(&mut self, sheet: u32, breaks: &mut PageBreakAxisEdit) {
        breaks.swap(&mut self.print_layouts.entry(sheet).or_default().breaks);
    }

    pub fn edit_page_breaks(
        &mut self,
        sheet: u32,
        selection: GridRange,
        action: PageBreakAction,
    ) -> Result<Option<PageBreakEdit>> {
        self.workbook.worksheet(sheet)?;
        selection.validate()?;
        let original = self.print_layouts.get(&sheet).map(|layout| &layout.breaks);
        let mut updated = original.cloned().unwrap_or_default();
        match action {
            PageBreakAction::Insert => updated.change(selection, true)?,
            PageBreakAction::Remove => updated.change(selection, false)?,
            PageBreakAction::Reset => updated.clear_manual(),
        }
        self.apply_page_breaks(sheet, updated)
    }

    pub fn move_page_break(
        &mut self,
        sheet: u32,
        direction: PageBreakDirection,
        area: GridRange,
        before: i32,
        manual_at: Option<i32>,
        destination: Option<i32>,
    ) -> Result<Option<PageBreakEdit>> {
        self.workbook.worksheet(sheet)?;
        area.validate()?;
        if self.print_fits_to_pages(sheet) || destination == Some(before) {
            return Ok(None);
        }
        let interior = match direction {
            PageBreakDirection::Horizontal => area.top + 1..=area.bottom,
            PageBreakDirection::Vertical => area.left + 1..=area.right,
        };
        if !interior.contains(&before)
            || destination.is_some_and(|target| !interior.contains(&target))
        {
            return Ok(None);
        }
        let mut updated = self
            .print_layouts
            .get(&sheet)
            .map(|layout| layout.breaks.clone())
            .unwrap_or_default();
        updated.reposition(direction, area, manual_at, destination)?;
        self.apply_page_breaks(sheet, updated)
    }

    fn apply_page_breaks(
        &mut self,
        sheet: u32,
        updated: PageBreaks,
    ) -> Result<Option<PageBreakEdit>> {
        let original = self.print_layouts.get(&sheet).map(|layout| &layout.breaks);
        if original.map_or_else(|| updated.is_empty(), |old| *old == updated) {
            return Ok(None);
        }
        let mut edit = PageBreakEdit {
            sheet,
            other: updated,
        };
        edit.swap(self)?;
        Ok(Some(edit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        book::{blank, column_edit, insertion, open, save, selected_row_deletion},
        formula_rows::{LAST_COLUMN, LAST_ROW},
    };

    fn cell(row: i32, col: i32) -> GridRange {
        GridRange::between((row, col), (row, col))
    }

    #[test]
    fn both_axes_follow_structural_edits_and_history() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nB\t20\nC\t30\nD\t40")
            .unwrap();
        let p = |book: &Book| {
            let (rows, columns) = book.page_breaks(0);
            (
                rows.iter().map(|r| r.before).collect::<Vec<_>>(),
                columns.iter().map(|c| c.before).collect::<Vec<_>>(),
            )
        };
        assert!(
            book.edit_page_breaks(0, cell(1, 1), PageBreakAction::Insert)
                .unwrap()
                .is_none()
        );
        let mut mark = book
            .edit_page_breaks(0, cell(4, 3), PageBreakAction::Insert)
            .unwrap()
            .unwrap();
        assert_eq!(p(&book), (vec![4], vec![3]));
        assert!(
            book.edit_page_breaks(0, cell(4, 3), PageBreakAction::Insert)
                .unwrap()
                .is_none()
        );
        let row = GridRange::between((5, 1), (5, LAST_COLUMN));
        let col = GridRange::between((1, 5), (LAST_ROW, 5));
        let mut row_mark = book
            .edit_page_breaks(0, row, PageBreakAction::Insert)
            .unwrap()
            .unwrap();
        let mut col_mark = book
            .edit_page_breaks(0, col, PageBreakAction::Insert)
            .unwrap()
            .unwrap();
        assert_eq!(p(&book), (vec![4, 5], vec![3, 5]));
        col_mark.swap(&mut book).unwrap();
        row_mark.swap(&mut book).unwrap();
        let mut insert = insertion(&book, 0, 3, 4).unwrap();
        let mut columns = column_edit(&book, 0, 2, 2, true).unwrap();
        insert.swap(&mut book).unwrap();
        columns.swap(&mut book).unwrap();
        assert_eq!(p(&book), (vec![6], vec![4]));
        columns.swap(&mut book).unwrap();
        insert.swap(&mut book).unwrap();
        let (mut delete, _) = selected_row_deletion(&book, 0, 4, 4).unwrap();
        delete.swap(&mut book).unwrap();
        assert_eq!(p(&book), (vec![4], vec![3]));
        assert_eq!(book.get_formatted_cell_value(0, 4, 1).unwrap(), "D");
        delete.swap(&mut book).unwrap();
        mark.swap(&mut book).unwrap();
        assert_eq!(p(&book), (vec![], vec![]));
    }

    #[test]
    fn native_xlsx_breaks_round_trip_and_reset_only_manual_entries() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10").unwrap();
        book.edit_print_area(0, Some(GridRange::between((1, 1), (20, 7))))
            .unwrap();
        let layout = book.print_layouts.get_mut(&0).unwrap();
        layout.elements.read("pageMargins", r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#.into()).unwrap();
        layout.breaks.read("rowBreaks", r#"<s:rowBreaks count="2" manualBreakCount="1"><s:brk id="3" max="16383" man="true"/><s:brk id="12" max="16383"/></s:rowBreaks>"#).unwrap();
        layout.breaks.read("colBreaks", r#"<colBreaks count="1" manualBreakCount="1"><brk id="2" min="0" max="1048575" man="1"/></colBreaks>"#).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quebras.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        let (rows, cols) = book.page_breaks(0);
        assert_eq!(
            rows.iter()
                .map(|r| (r.before, r.manual))
                .collect::<Vec<_>>(),
            vec![(4, true), (13, false)]
        );
        assert_eq!((cols[0].before, cols[0].manual), (3, true));
        let mut edit = book
            .edit_page_breaks(0, cell(4, 3), PageBreakAction::Remove)
            .unwrap()
            .unwrap();
        assert_eq!(book.page_breaks(0).0.len(), 1);
        assert!(book.page_breaks(0).1.is_empty());
        edit.swap(&mut book).unwrap();
        let mut reset = book
            .edit_page_breaks(0, cell(1, 1), PageBreakAction::Reset)
            .unwrap()
            .unwrap();
        let (rows, cols) = book.page_breaks(0);
        assert_eq!(rows[0].before, 13);
        assert!(!rows[0].manual && cols.is_empty());
        save(&book, &path).unwrap();
        let (reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(reopened.page_breaks(0).0, book.page_breaks(0).0);
        assert_eq!(
            reopened.print_area_reference(0).as_deref(),
            Some("$A$1:$G$20")
        );
        assert!(
            reopened.print_layouts[&0]
                .elements
                .render()
                .contains("pageMargins")
        );
        assert_eq!(reopened.get_formatted_cell_value(0, 2, 2).unwrap(), "10");
        reset.swap(&mut book).unwrap();
        assert_eq!(book.page_breaks(0).0.len(), 2);
        assert_eq!(book.page_breaks(0).1.len(), 1);
    }
}
