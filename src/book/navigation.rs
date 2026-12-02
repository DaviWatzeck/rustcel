use super::{Book, GridRange, LAST_COLUMN, LAST_ROW, Result, sort::current_region};
use ironcalc::base::types::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialSelection {
    CurrentRegion,
    CurrentArray,
    LastCell,
}

impl Book {
    pub fn special_selection(
        &self,
        sheet: u32,
        active: (i32, i32),
        selection: SpecialSelection,
    ) -> Result<GridRange> {
        let worksheet = self
            .workbook
            .worksheets
            .get(sheet as usize)
            .ok_or("Planilha não encontrada.")?;
        if !(1..=LAST_ROW).contains(&active.0) || !(1..=LAST_COLUMN).contains(&active.1) {
            return Err("Célula fora dos limites da planilha.".into());
        }
        match selection {
            SpecialSelection::CurrentRegion => Ok(current_region(worksheet, active)),
            SpecialSelection::CurrentArray => {
                let anchor = match worksheet.cell(active.0, active.1).as_deref() {
                    Some(Cell::SpillCell { a, .. }) => *a,
                    _ => active,
                };
                let cell = worksheet.cell(anchor.0, anchor.1);
                let Some(Cell::ArrayFormula {
                    r: (width, height), ..
                }) = cell.as_deref()
                else {
                    return Err("A célula ativa não faz parte de uma matriz.".into());
                };
                Ok(GridRange::between(
                    anchor,
                    (anchor.0 + height - 1, anchor.1 + width - 1),
                ))
            }
            SpecialSelection::LastCell => {
                let dimension = worksheet.dimension();
                let last = (dimension.max_row, dimension.max_column);
                Ok(GridRange::between(last, last))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, blank};

    #[test]
    fn special_selection_uses_data_regions_array_anchors_and_formatted_extents() {
        use SpecialSelection::*;

        let mut book = blank();
        let range = |start, end| GridRange::between(start, end);
        assert_eq!(
            book.special_selection(0, (8, 8), LastCell).unwrap(),
            range((1, 1), (1, 1))
        );
        book.paste_text(0, (2, 2), "Produto\tValor\nItem\t9\nTotal\t9")
            .unwrap();
        book.update_cell_with_number(0, 2, 5, 10.).unwrap();
        book.format_grid(
            0,
            range((15, 7), (15, 7)),
            &FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.set_language("en").unwrap();
        book.set_user_input(0, 10, 2, "=SEQUENCE(3)".to_owned())
            .unwrap();
        book.evaluate();

        assert_eq!(
            book.special_selection(0, (3, 3), CurrentRegion).unwrap(),
            range((2, 2), (4, 3))
        );
        for active in [(10, 2), (12, 2)] {
            assert_eq!(
                book.special_selection(0, active, CurrentArray).unwrap(),
                range((10, 2), (12, 2))
            );
        }
        assert_eq!(
            book.special_selection(0, (3, 3), LastCell).unwrap(),
            range((15, 7), (15, 7))
        );
        assert!(book.special_selection(0, (3, 3), CurrentArray).is_err());
        assert!(book.special_selection(0, (0, 1), CurrentRegion).is_err());
        assert!(book.special_selection(9, (1, 1), LastCell).is_err());
    }
}
