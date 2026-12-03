use std::collections::BTreeMap;

use super::{Book, Result, RowVisibilityEdit, set_hidden_rows};
use crate::formula_rows::{LAST_COLUMN, LAST_ROW};
use ironcalc::base::{
    COLUMN_WIDTH_FACTOR, ROW_HEIGHT_FACTOR,
    types::{Col, Row},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    Row(i32),
    Column(i32),
}

impl Dimension {
    pub fn maximum(self) -> f64 {
        match self {
            Self::Row(_) => 409.,
            Self::Column(_) => 255.,
        }
    }

    pub fn clamp_pixels(self, pixels: f32) -> f32 {
        match self {
            Self::Row(_) => pixels.clamp(6., 409. * 4. / 3.),
            Self::Column(_) => pixels.clamp(8., 255. * COLUMN_WIDTH_FACTOR as f32),
        }
    }
}

pub enum DimensionEdit {
    Row {
        sheet: u32,
        row: i32,
        other: Option<(usize, Row)>,
    },
    Rows {
        sheet: u32,
        other: Vec<Row>,
    },
    Column {
        sheet: u32,
        other: Vec<Col>,
    },
}

impl DimensionEdit {
    pub fn sheet(&self) -> u32 {
        match self {
            Self::Row { sheet, .. } | Self::Rows { sheet, .. } | Self::Column { sheet, .. } => {
                *sheet
            }
        }
    }

    pub fn changes_row_heights(&self) -> bool {
        matches!(self, Self::Row { .. } | Self::Rows { .. })
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let worksheet = book.workbook.worksheet_mut(self.sheet())?;
        match self {
            Self::Row { row, other, .. } => {
                let rows = &mut worksheet.rows;
                let current = rows
                    .iter()
                    .position(|entry| entry.r == *row)
                    .map(|index| (index, rows.remove(index)));
                if let Some((index, original)) = std::mem::replace(other, current) {
                    rows.insert(index, original);
                }
            }
            Self::Rows { other, .. } => std::mem::swap(other, &mut worksheet.rows),
            Self::Column { other, .. } => std::mem::swap(other, &mut worksheet.cols),
        }
        Ok(())
    }
}

impl Book {
    pub fn edit_rows_hidden(
        &mut self,
        sheet: u32,
        first: i32,
        last: i32,
        hidden: bool,
    ) -> Result<Option<RowVisibilityEdit>> {
        if !(1..=LAST_ROW).contains(&first) || !(first..=LAST_ROW).contains(&last) {
            return Err("Intervalo de linhas inválido.".into());
        }
        let span = first..=last;
        let rows = &self.workbook.worksheet(sheet)?.rows;
        let mut edit = RowVisibilityEdit::capture(sheet, rows);
        if hidden {
            let hidden_outside = rows
                .iter()
                .filter(|row| row.hidden && !span.contains(&row.r))
                .count();
            let amount = (last - first + 1) as usize;
            if amount + hidden_outside >= LAST_ROW as usize {
                return Err("Deixe pelo menos uma linha visível.".into());
            }
            let rows = &mut self.model.workbook.worksheets[sheet as usize].rows;
            set_hidden_rows(rows, first, vec![true; amount]);
        } else {
            let mut active: Vec<_> = self
                .active_filters(sheet)
                .map(|(table, saved)| (self.describe_filter(sheet, table, saved), saved))
                .filter(|(filter, _)| filter.first <= last && filter.last >= first)
                .map(|(filter, saved)| {
                    let rules = saved
                        .criteria
                        .as_ref()
                        .map(|criteria| self.compile_criteria(criteria, None));
                    let styles = rules
                        .as_ref()
                        .map_or_else(Vec::new, |rules| self.date_styles_for(rules));
                    (filter.first..=filter.last, rules, styles)
                })
                .collect();
            let reveal: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.hidden && span.contains(&row.r))
                .filter(|(_, row)| {
                    active.iter_mut().all(|(range, rules, styles)| {
                        !range.contains(&row.r)
                            || rules.as_mut().is_some_and(|rules| {
                                self.matches_criteria(sheet, row.r, rules, styles)
                            })
                    })
                })
                .map(|(index, _)| index)
                .collect();
            let rows = &mut self.model.workbook.worksheets[sheet as usize].rows;
            for index in reveal {
                rows[index].hidden = false;
            }
        }
        let rows = &self.model.workbook.worksheets[sheet as usize].rows;
        edit.capture_added(rows);
        if edit.changed(rows) {
            self.recalculate_filter_dependents(sheet);
            Ok(Some(edit))
        } else {
            Ok(None)
        }
    }

    pub fn columns_to_reveal(
        &self,
        sheet: u32,
        mut first: i32,
        mut last: i32,
    ) -> Option<(i32, i32)> {
        let columns = &self.workbook.worksheet(sheet).ok()?.cols;
        for column in columns.iter().rev().filter(|column| column.hidden) {
            if column.min < first && column.max >= first - 1 {
                first = column.min;
            }
        }
        for column in columns.iter().filter(|column| column.hidden) {
            if column.min <= last + 1 && column.max > last {
                last = column.max;
            }
        }
        columns
            .iter()
            .any(|column| column.hidden && column.min <= last && column.max >= first)
            .then_some((first, last))
    }

    pub fn edit_columns_hidden(
        &mut self,
        sheet: u32,
        first: i32,
        last: i32,
        hidden: bool,
    ) -> Result<Option<DimensionEdit>> {
        if !(1..=LAST_COLUMN).contains(&first) || !(first..=LAST_COLUMN).contains(&last) {
            return Err("Intervalo de colunas inválido.".into());
        }
        let worksheet = self.workbook.worksheet_mut(sheet)?;
        let hidden_intervals = worksheet.cols.iter().filter(|column| column.hidden);
        let held = hidden_intervals
            .clone()
            .map(|column| (column.max.min(last) - column.min.max(first) + 1).max(0))
            .sum::<i32>();
        let width = last - first + 1;
        if (hidden && held == width) || (!hidden && held == 0) {
            return Ok(None);
        }
        if hidden
            && hidden_intervals
                .map(|column| column.max - column.min + 1)
                .sum::<i32>()
                + width
                - held
                >= LAST_COLUMN
        {
            return Err("Deixe pelo menos uma coluna visível.".into());
        }
        let mut default_width = None;
        let cols = map_column_span(&worksheet.cols, first, last, |out, source, min, max| {
            let mut col = match source {
                Some(column) => column.clone(),
                None if hidden => Col {
                    min,
                    max,
                    width: *default_width.get_or_insert_with(|| {
                        worksheet.get_actual_column_width(min).unwrap() / COLUMN_WIDTH_FACTOR
                    }),
                    custom_width: false,
                    style: None,
                    hidden,
                },
                None => return,
            };
            col.min = min;
            col.max = max;
            col.hidden = hidden;
            out.push(col);
        });
        let other = std::mem::replace(&mut worksheet.cols, cols);
        Ok(Some(DimensionEdit::Column { sheet, other }))
    }

    pub(super) fn apply_column_widths(
        &mut self,
        sheet: u32,
        first: i32,
        last: i32,
        widths: &[f64],
    ) -> Result<Option<DimensionEdit>> {
        if widths
            .iter()
            .any(|&width| !width.is_finite() || !(0. ..=255.).contains(&width))
        {
            return Err("Uma das larguras copiadas está fora do intervalo permitido.".into());
        }
        let worksheet = self.workbook.worksheet_mut(sheet)?;
        let width_at = |column| widths[(column - first) as usize % widths.len()];
        let cols = map_column_span(&worksheet.cols, first, last, |out, original, min, max| {
            let mut start = min;
            let mut width = width_at(min);
            for column in min + 1..=max {
                let next = width_at(column);
                if next != width {
                    out.push(resized_column(original, start, column - 1, width));
                    start = column;
                    width = next;
                }
            }
            out.push(resized_column(original, start, max, width));
        });
        if cols == worksheet.cols {
            return Ok(None);
        }
        let other = std::mem::replace(&mut worksheet.cols, cols);
        Ok(Some(DimensionEdit::Column { sheet, other }))
    }

    /// Sets row heights in points or column widths in XLSX character units.
    pub fn set_dimension_range(
        &mut self,
        sheet: u32,
        dimension: Dimension,
        last: i32,
        size: f64,
    ) -> Result<DimensionEdit> {
        if !size.is_finite() || size <= 0. || size > dimension.maximum() {
            return Err("Medida fora do intervalo permitido.".into());
        }
        let (first, limit) = match dimension {
            Dimension::Row(first) => (first, LAST_ROW),
            Dimension::Column(first) => (first, LAST_COLUMN),
        };
        if first < 1 || last < first || last > limit {
            return Err("Intervalo de linhas ou colunas inválido.".into());
        }
        let worksheet = self.workbook.worksheet_mut(sheet)?;
        match dimension {
            Dimension::Row(_) => {
                let mut rows = worksheet.rows.clone();
                let mut present = vec![false; (last - first + 1) as usize];
                for row in &mut rows {
                    if (first..=last).contains(&row.r) {
                        row.height = size;
                        row.custom_height = true;
                        present[(row.r - first) as usize] = true;
                    }
                }
                rows.extend((first..=last).zip(present).filter_map(|(r, exists)| {
                    (!exists).then_some(Row {
                        r,
                        height: size,
                        custom_format: false,
                        custom_height: true,
                        s: 0,
                        hidden: false,
                    })
                }));
                let other = std::mem::replace(&mut worksheet.rows, rows);
                Ok(DimensionEdit::Rows { sheet, other })
            }
            Dimension::Column(_) => {
                let cols = resized_columns(&worksheet.cols, first, last, size);
                let other = std::mem::replace(&mut worksheet.cols, cols);
                Ok(DimensionEdit::Column { sheet, other })
            }
        }
    }

    pub(crate) fn apply_fitted_row_heights(
        &mut self,
        sheet: u32,
        mut heights: BTreeMap<i32, f32>,
    ) -> Result<Option<(DimensionEdit, usize)>> {
        let worksheet = self.workbook.worksheet_mut(sheet)?;
        if heights.is_empty() {
            return Ok(None);
        }
        let to_points = |pixels| f64::from(Dimension::Row(1).clamp_pixels(pixels)) * 0.75;
        let mut updated = Vec::with_capacity(worksheet.rows.len());
        let mut changed = 0;
        for mut row in worksheet.rows.iter().cloned() {
            if let Some(pixels) = heights.remove(&row.r)
                && !row.hidden
            {
                let points = to_points(pixels);
                if !row.custom_height || (row.height - points).abs() > 0.01 {
                    row.height = points;
                    row.custom_height = true;
                    changed += 1;
                }
            }
            updated.push(row);
        }
        changed += heights.len();
        updated.extend(heights.into_iter().map(|(r, pixels)| Row {
            r,
            height: to_points(pixels),
            custom_format: false,
            custom_height: true,
            s: 0,
            hidden: false,
        }));
        Ok((changed > 0).then(|| {
            let other = std::mem::replace(&mut worksheet.rows, updated);
            (DimensionEdit::Rows { sheet, other }, changed)
        }))
    }

    pub fn resize_dimension(
        &mut self,
        sheet: u32,
        dimension: Dimension,
        pixels: f32,
    ) -> Result<DimensionEdit> {
        if !pixels.is_finite() {
            return Err("A dimensão deve ser um número finito.".into());
        }
        let pixels = f64::from(dimension.clamp_pixels(pixels));
        let worksheet = self.workbook.worksheet_mut(sheet)?;
        match dimension {
            Dimension::Row(row) => {
                let other = worksheet
                    .rows
                    .iter()
                    .enumerate()
                    .find_map(|(index, item)| (item.r == row).then(|| (index, item.clone())));
                // The grid measures at 96 DPI. The engine's setter uses its own point conversion.
                worksheet.set_row_height(row, pixels * 0.75 * ROW_HEIGHT_FACTOR)?;
                Ok(DimensionEdit::Row { sheet, row, other })
            }
            Dimension::Column(column) => {
                let other = worksheet.cols.clone();
                worksheet.set_column_width(column, pixels)?;
                Ok(DimensionEdit::Column { sheet, other })
            }
        }
    }
}

fn resized_columns(columns: &[Col], first: i32, last: i32, width: f64) -> Vec<Col> {
    map_column_span(columns, first, last, |out, column, min, max| {
        out.push(resized_column(column, min, max, width));
    })
}

fn resized_column(column: Option<&Col>, min: i32, max: i32, width: f64) -> Col {
    Col {
        min,
        max,
        width,
        custom_width: true,
        style: column.and_then(|column| column.style),
        hidden: column.is_some_and(|column| column.hidden),
    }
}

fn map_column_span(
    columns: &[Col],
    first: i32,
    last: i32,
    mut map: impl FnMut(&mut Vec<Col>, Option<&Col>, i32, i32),
) -> Vec<Col> {
    let start = columns.partition_point(|column| column.max < first);
    let end = columns.partition_point(|column| column.min <= last);
    let mut result = Vec::with_capacity(columns.len() + 2);
    result.extend_from_slice(&columns[..start]);
    let mut next = first;
    for column in &columns[start..end] {
        let min = column.min.max(first);
        let max = column.max.min(last);
        if column.min < first {
            result.push(Col {
                max: first - 1,
                ..column.clone()
            });
        }
        if next < min {
            map(&mut result, None, next, min - 1);
        }
        map(&mut result, Some(column), min, max);
        next = max + 1;
        if column.max > last {
            result.push(Col {
                min: last + 1,
                ..column.clone()
            });
        }
    }
    if next <= last {
        map(&mut result, None, next, last);
    }
    result.extend_from_slice(&columns[end..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{GridRange, blank, open, save};

    #[test]
    fn pasting_column_widths_repeats_patterns_and_preserves_other_dimensions() {
        let mut book = blank();
        book.add_sheet("Destino").unwrap();
        book.set_dimension_range(0, Dimension::Column(1), 1, 19.25)
            .unwrap();
        book.set_dimension_range(0, Dimension::Column(2), 2, 15.5)
            .unwrap();
        book.edit_columns_hidden(0, 2, 2, true).unwrap();
        let source = book
            .copy_grid(0, GridRange::between((1, 1), (1, 2)))
            .unwrap();
        book.set_dimension_range(0, Dimension::Column(1), 1, 25.)
            .unwrap();

        book.set_dimension_range(1, Dimension::Column(4), 9, 12.)
            .unwrap();
        book.set_dimension_range(1, Dimension::Row(4), 4, 27.)
            .unwrap();
        book.edit_columns_hidden(1, 6, 6, true).unwrap();
        book.set_dimension_range(1, Dimension::Column(5), 5, 12.)
            .unwrap();
        let mut style = book.get_style_for_cell(1, 1, 1).unwrap();
        style.font.b = true;
        book.set_cell_style(1, 1, 1, &style).unwrap();
        let style_index = book.get_cell_style_index(1, 1, 1).unwrap();
        book.workbook
            .worksheet_mut(1)
            .unwrap()
            .set_column_style(5, style_index)
            .unwrap();
        book.set_user_input(1, 4, 5, "=2+3".into()).unwrap();
        book.evaluate();
        let before = book.workbook.worksheet(1).unwrap();
        assert_eq!(before.get_column_style(5).unwrap(), Some(style_index));
        let original_cols = before.cols.clone();
        let rows = before.rows.clone();
        let target = GridRange::between((4, 5), (4, 8));
        let mut edit = book
            .paste_column_widths(1, target, &source)
            .unwrap()
            .unwrap();

        let check = |book: &Book| {
            let tab = book.workbook.worksheet(1).unwrap();
            let widths = [4, 5, 6, 7, 8, 9]
                .map(|col| tab.get_actual_column_width(col).unwrap() / COLUMN_WIDTH_FACTOR);
            assert_eq!(widths, [12., 19.25, 15.5, 19.25, 15.5, 12.]);
            assert!(tab.is_column_hidden(6).unwrap());
            assert!(!tab.is_column_hidden(8).unwrap());
            assert!(book.get_style_for_cell(1, 2, 5).unwrap().font.b);
            assert_eq!(tab.rows, rows);
            assert_eq!(
                book.get_cell_formula(1, 4, 5).unwrap().as_deref(),
                Some("=2+3")
            );
        };
        check(&book);
        assert!(
            book.paste_column_widths(1, target, &source)
                .unwrap()
                .is_none()
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheet(1).unwrap().cols, original_cols);
        edit.swap(&mut book).unwrap();
        check(&book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("larguras-coladas.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        check(&reopened);
    }

    #[test]
    fn pasting_visible_column_widths_skips_hidden_columns_and_checks_sheet_bounds() {
        let mut book = blank();
        book.set_dimension_range(0, Dimension::Column(1), 1, 16.)
            .unwrap();
        book.set_dimension_range(0, Dimension::Column(2), 2, 31.)
            .unwrap();
        book.set_dimension_range(0, Dimension::Column(3), 3, 22.)
            .unwrap();
        book.edit_columns_hidden(0, 2, 2, true).unwrap();
        let source = book
            .copy_visible_grid(0, GridRange::between((1, 1), (1, 3)))
            .unwrap();
        let original = book.workbook.worksheet(0).unwrap().cols.clone();
        let last = GridRange::between((1, LAST_COLUMN), (1, LAST_COLUMN));
        assert!(book.paste_column_widths(0, last, &source).is_err());
        assert_eq!(book.workbook.worksheet(0).unwrap().cols, original);

        let anchor = GridRange::between((1, 5), (1, 5));
        book.paste_column_widths(0, anchor, &source)
            .unwrap()
            .unwrap();
        let tab = book.workbook.worksheet(0).unwrap();
        assert_eq!(tab.get_column_width(5).unwrap(), 16. * COLUMN_WIDTH_FACTOR);
        assert_eq!(tab.get_column_width(6).unwrap(), 22. * COLUMN_WIDTH_FACTOR);
    }

    #[test]
    fn resizes_selected_intervals_preserving_hidden_and_adjacent_dimensions() {
        let mut book = blank();
        let tab = book.workbook.worksheet_mut(0).unwrap();
        tab.cols = vec![
            Col {
                min: 2,
                max: 4,
                width: 12.,
                custom_width: true,
                style: Some(0),
                hidden: false,
            },
            Col {
                min: 6,
                max: 9,
                width: 14.,
                custom_width: true,
                style: Some(0),
                hidden: true,
            },
        ];
        tab.set_row_height(7, 21. * ROW_HEIGHT_FACTOR).unwrap();
        tab.set_row_hidden(2, true).unwrap();
        let rows = tab.rows.clone();
        let cols = tab.cols.clone();

        let mut height = book
            .set_dimension_range(0, Dimension::Row(2), 4, 27.5)
            .unwrap();
        let mut width = book
            .set_dimension_range(0, Dimension::Column(3), 8, 22.25)
            .unwrap();
        let check = |book: &Book| {
            let tab = book.workbook.worksheet(0).unwrap();
            let row = |index| tab.rows.iter().find(|row| row.r == index).unwrap();
            let column = |index| {
                tab.cols
                    .iter()
                    .find(|col| (col.min..=col.max).contains(&index))
                    .unwrap()
            };
            assert_eq!(row(7).height, 21.);
            assert!(row(2).hidden && column(6).hidden);
            assert!((2..=4).all(|index| row(index).height == 27.5));
            assert!((3..=8).all(|index| column(index).width == 22.25));
            assert_eq!(column(2).width, 12.);
            assert_eq!(column(9).width, 14.);
        };
        check(&book);
        width.swap(&mut book).unwrap();
        height.swap(&mut book).unwrap();
        let tab = book.workbook.worksheet(0).unwrap();
        assert_eq!(tab.rows, rows);
        assert_eq!(tab.cols, cols);
        height.swap(&mut book).unwrap();
        width.swap(&mut book).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dimensoes-da-selecao.xlsx");
        save(&book, &path).unwrap();
        let (opened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        check(&opened);
    }

    #[test]
    fn dimension_edits_preserve_neighboring_columns_and_restore_exact_metadata() {
        let mut book = blank();
        let tab = book.workbook.worksheet_mut(0).unwrap();
        tab.cols.push(Col {
            min: 2,
            max: 4,
            width: 12.,
            custom_width: true,
            style: None,
            hidden: false,
        });
        tab.set_row_height(2, 24. * ROW_HEIGHT_FACTOR).unwrap();
        tab.set_row_hidden(6, true).unwrap();
        let rows = tab.rows.clone();
        let cols = tab.cols.clone();
        let mut row = book.resize_dimension(0, Dimension::Row(2), 40.).unwrap();
        let mut column = book
            .resize_dimension(0, Dimension::Column(3), 144.)
            .unwrap();
        let tab = book.workbook.worksheet(0).unwrap();
        assert_eq!(tab.get_column_width(2).unwrap(), 108.);
        assert_eq!(tab.get_column_width(3).unwrap(), 144.);
        assert_eq!(tab.get_column_width(4).unwrap(), 108.);
        assert_eq!(tab.rows[0].height, 30.);
        assert!(tab.is_row_hidden(6).unwrap());
        column.swap(&mut book).unwrap();
        row.swap(&mut book).unwrap();
        let tab = book.workbook.worksheet(0).unwrap();
        assert_eq!(tab.cols, cols);
        assert_eq!(tab.rows, rows);
        row.swap(&mut book).unwrap();
        column.swap(&mut book).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dimensoes.xlsx");
        save(&book, &path).unwrap();
        let (book, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let tab = book.workbook.worksheet(0).unwrap();
        assert_eq!(tab.get_column_width(3).unwrap(), 144.);
        assert_eq!(tab.rows.iter().find(|row| row.r == 2).unwrap().height, 30.);
        assert!(tab.is_row_hidden(6).unwrap());
    }
}
