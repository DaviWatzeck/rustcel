use super::{
    BlockEdit, Book, CopyStyle, GridRange, MAX_COLUMN, MAX_ROW, Result, RichCell, WriteValue,
};
use ironcalc::base::types::Cell;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillDirection {
    Down,
    Right,
    Up,
    Left,
}

impl FillDirection {
    fn vertical(self) -> bool {
        matches!(self, Self::Down | Self::Up)
    }

    fn from_start(self) -> bool {
        matches!(self, Self::Down | Self::Right)
    }

    fn source_and_destination(self, selected: GridRange, single: bool) -> (GridRange, GridRange) {
        let mut source = selected;
        let mut destination = selected;
        if self.vertical() {
            let row = if self.from_start() {
                destination.top += i32::from(!single);
                selected.top - i32::from(single)
            } else {
                destination.bottom -= i32::from(!single);
                selected.bottom + i32::from(single)
            };
            (source.top, source.bottom) = (row, row);
        } else {
            let column = if self.from_start() {
                destination.left += i32::from(!single);
                selected.left - i32::from(single)
            } else {
                destination.right -= i32::from(!single);
                selected.right + i32::from(single)
            };
            (source.left, source.right) = (column, column);
        }
        (source, destination)
    }
}

impl Book {
    pub fn fill_grid(
        &mut self,
        sheet: u32,
        range: GridRange,
        direction: FillDirection,
    ) -> Result<BlockEdit> {
        if !(1..=range.bottom).contains(&range.top)
            || range.bottom > MAX_ROW
            || !(1..=range.right).contains(&range.left)
            || range.right > MAX_COLUMN
        {
            return Err("A seleção ultrapassa os limites da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut hidden: Vec<_> = if self.active_saved_filter(sheet).is_some() {
            worksheet
                .rows
                .iter()
                .filter(|row| row.hidden && (range.top..=range.bottom).contains(&row.r))
                .map(|row| row.r)
                .collect()
        } else {
            Vec::new()
        };
        hidden.sort_unstable();
        hidden.dedup();
        let height = (range.bottom - range.top + 1) as usize;
        if hidden.len() == height {
            // An explicitly selected range of only hidden rows is still fillable in Excel.
            hidden.clear();
        }
        let visible = |row: &i32| hidden.binary_search(row).is_err();
        let top = (range.top..=range.bottom)
            .find(&visible)
            .expect("a selection row");
        let bottom = (top..=range.bottom)
            .rfind(&visible)
            .expect("a selection row");
        let vertical = direction.vertical();
        let single = if vertical {
            height - hidden.len() == 1
        } else {
            range.left == range.right
        };
        let (source, destination) = direction.source_and_destination(
            GridRange {
                top,
                bottom,
                ..range
            },
            single,
        );
        if source.top < 1 || source.bottom > MAX_ROW || source.left < 1 || source.right > MAX_COLUMN
        {
            return self.write_block(sheet, std::iter::empty(), &[], &[]);
        }
        if worksheet.merged_cells.iter().any(|merged| {
            [source, destination].into_iter().any(|bounds| {
                merged.intersects(
                    bounds.top,
                    bounds.left,
                    bounds.right - bounds.left + 1,
                    bounds.bottom - bounds.top + 1,
                )
            })
        }) {
            return Err("O preenchimento desta seleção exige células sem mesclagens.".into());
        }
        let row_styles: HashMap<_, _> = worksheet
            .rows
            .iter()
            .filter(|row| row.custom_format && (source.top..=source.bottom).contains(&row.r))
            .map(|row| (row.r, row.s))
            .collect();
        let capture = |row, column| -> Result<RichCell> {
            let mut captured = RichCell::capture(self, sheet, row, column)?
                .ok_or("O preenchimento inclui uma fórmula matricial ou seus resultados.")?;
            if captured.value.is_none() {
                let inherited = row_styles.get(&row).copied().or_else(|| {
                    worksheet
                        .cols
                        .iter()
                        .find(|col| (col.min..=col.max).contains(&column))
                        .and_then(|col| col.style)
                });
                captured.value = inherited
                    .filter(|style| *style != 0)
                    .map(|s| Cell::EmptyCell { s });
            }
            Ok(captured)
        };
        let rows = (destination.top..=destination.bottom).filter(visible);
        let mut edit = if vertical {
            let cells = (source.left..=source.right)
                .map(|column| capture(source.top, column))
                .collect::<Result<Vec<_>>>()?;
            let writes = rows.flat_map(|row| {
                (destination.left..=destination.right)
                    .zip(&cells)
                    .map(move |(column, cell)| {
                        (row, column, WriteValue::Copied(cell, CopyStyle::Source))
                    })
            });
            self.write_block(sheet, writes, &[], &[])?
        } else {
            let cells = rows
                .clone()
                .map(|row| capture(row, source.left))
                .collect::<Result<Vec<_>>>()?;
            let writes = rows.zip(&cells).flat_map(|(row, cell)| {
                (destination.left..=destination.right)
                    .map(move |column| (row, column, WriteValue::Copied(cell, CopyStyle::Source)))
            });
            self.write_block(sheet, writes, &[], &[])?
        };
        if let Some(rules) = self.data_validations.get(&sheet) {
            let updated = rules.filled(source, destination, &hidden, vertical);
            if updated != *rules {
                self.replace_block_rules(&mut edit, updated);
            }
        }
        Ok(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_fill_uses_the_first_visible_source_or_the_adjacent_physical_cell() {
        let mut book = crate::book::blank();
        book.paste_text(0, (1, 1), "Status\tMedida\nMostrar\t=10\nOcultar\t99\nMostrar\t37\nOcultar\t-1\nMostrar\t-1\nOcultar\t-1").unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(target, vec!["Mostrar".into()])
            .unwrap();
        let value = |book: &Book, row| book.get_localized_cell_content(0, row, 2).unwrap();
        let mut edit = book
            .fill_grid(0, GridRange::between((3, 2), (7, 2)), FillDirection::Down)
            .unwrap();
        assert_eq!(edit.len(), 1);
        assert_eq!(value(&book, 3), "99");
        assert_eq!(value(&book, 5), "-1");
        assert_eq!(value(&book, 6), "37");
        edit.swap(&mut book);
        assert_eq!(value(&book, 6), "-1");

        book.fill_grid(0, GridRange::between((4, 2), (5, 2)), FillDirection::Down)
            .unwrap();
        assert_eq!(value(&book, 4), "99");
        assert_eq!(value(&book, 5), "-1");
        book.fill_grid(0, GridRange::between((3, 2), (3, 2)), FillDirection::Down)
            .unwrap();
        assert_eq!(value(&book, 3), "=10");
    }
}
