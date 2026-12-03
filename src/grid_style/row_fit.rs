use std::{collections::BTreeMap, ops::RangeInclusive};

use crate::{
    book::{CellAreas, DimensionEdit},
    formula_rows::{LAST_COLUMN, LAST_ROW},
};

use super::{
    AlphaFromCoverage, Book, CELL_TEXT_INSET, Cell, CellAppearance, CellKind, Color32,
    DEFAULT_ROW_PIXELS, Dimension, FILTER_ARROW_SPACE, Fonts, HashMap, HashSet, Result,
    TextOrientation, egui, formatted_cell_text, formula_column_scale, orientation_bounds,
    oriented_text_job, text_angle,
};

/// Measures the selected rows at the same unzoomed scale as the grid and records one edit.
pub fn autofit_rows(
    book: &mut Book,
    sheet: u32,
    rows: RangeInclusive<i32>,
    selection: Option<&CellAreas>,
    definitions: egui::FontDefinitions,
) -> Result<Option<(DimensionEdit, usize)>> {
    if *rows.start() < 1 || *rows.end() > LAST_ROW || rows.is_empty() {
        return Err("Intervalo de linhas inválido.".into());
    }
    let worksheet = book.workbook.worksheet(sheet)?;
    let hidden: HashSet<_> = worksheet
        .rows
        .iter()
        .filter_map(|row| row.hidden.then_some(row.r))
        .collect();
    let applies = |row| {
        !hidden.contains(&row)
            && !worksheet.outline.rows.hides(row)
            && selection.is_none_or(|selection| selection.has_row(row))
    };

    // Existing custom heights around merges are kept as floors so sizing other
    // cells cannot crop a title that spans columns or rows.
    let merged_anchors: HashSet<_> = worksheet
        .merged_cells
        .iter()
        .map(|merge| (merge.row, merge.column))
        .collect();
    let mut merge_bands: Vec<_> = worksheet
        .merged_cells
        .iter()
        .map(|merge| (merge.row, merge.last_row()))
        .collect();
    merge_bands.sort_unstable();
    for index in 1..merge_bands.len() {
        merge_bands[index].1 = merge_bands[index].1.max(merge_bands[index - 1].1);
    }
    let existing: HashMap<_, _> = worksheet
        .rows
        .iter()
        .filter(|row| row.custom_height && rows.contains(&row.r) && applies(row.r))
        .map(|row| (row.r, (row.height * 4. / 3.) as f32))
        .collect();
    let baseline = |row| {
        let preceding = merge_bands.partition_point(|&(first, _)| first <= row);
        if preceding > 0 && merge_bands[preceding - 1].1 >= row {
            DEFAULT_ROW_PIXELS.max(existing.get(&row).copied().unwrap_or_default())
        } else {
            DEFAULT_ROW_PIXELS
        }
    };
    let mut heights = BTreeMap::new();
    for (&row, &before) in &existing {
        if (baseline(row) - before).abs() > 0.01 {
            heights.insert(row, baseline(row));
        }
    }
    let show_formulas = book.sheet_shows_formulas(sheet);
    let filter_headers: Vec<_> = book
        .table_outlines(sheet)
        .into_iter()
        .filter(|table| table.header && table.filter)
        .map(|table| table.area)
        .chain(book.range_auto_filter(sheet))
        .collect();
    let alpha = AlphaFromCoverage::default();
    let mut fonts = Fonts::new(2048, alpha, definitions);
    let mut appearances = HashMap::new();
    let mut line_heights = HashMap::new();
    let mut widths = vec![None; LAST_COLUMN as usize + 1];
    let mut metrics = 0;
    let mut current_row = 0;
    let mut current_height = DEFAULT_ROW_PIXELS;
    let mut include = false;
    let store = |heights: &mut BTreeMap<_, _>, row, height: f32| {
        if row > 0 {
            if (height - existing.get(&row).copied().unwrap_or(DEFAULT_ROW_PIXELS)).abs() > 0.01 {
                heights.insert(row, height);
            } else {
                heights.remove(&row);
            }
        }
    };
    for (row, column, cell) in
        worksheet
            .sheet_data
            .cells_in_rectangle(*rows.start(), 1, *rows.end(), LAST_COLUMN)
    {
        if row != current_row {
            store(&mut heights, current_row, current_height);
            current_row = row;
            include = applies(row);
            current_height = baseline(row);
        }
        if !include
            || matches!(cell.as_ref(), Cell::EmptyCell { .. })
            || merged_anchors.contains(&(row, column))
        {
            continue;
        }
        let full_width = *widths[column as usize].get_or_insert_with(|| {
            let width = worksheet.get_column_width(column).unwrap_or_default() as f32;
            if width > 0. {
                Dimension::Column(column).clamp_pixels(width) * formula_column_scale(show_formulas)
            } else {
                0.
            }
        });
        if full_width == 0. {
            continue;
        }
        let conditional = (!worksheet.conditional_formatting.is_empty())
            .then(|| {
                book.get_conditional_style_for_cell(sheet, row, column)
                    .ok()
                    .flatten()
            })
            .flatten();
        let conditional_appearance = conditional.as_ref().map(|format| {
            CellAppearance::from_style(&format.style, &book.workbook.theme, Color32::BLACK)
        });
        let style = conditional_appearance.as_ref().unwrap_or_else(|| {
            appearances.entry(cell.get_style()).or_insert_with(|| {
                CellAppearance::from_index(&book.workbook, cell.get_style(), Color32::BLACK)
            })
        });
        let orientation = TextOrientation::from_xlsx(style.alignment.text_rotation);
        let measured = if orientation == TextOrientation::Degrees(0) && !style.alignment.wrap_text {
            *line_heights
                .entry((style.font.size.to_bits(), style.font.family.clone()))
                .or_insert_with(|| fonts.with_pixels_per_point(1.).row_height(&style.font))
        } else {
            let value = (show_formulas && cell.has_formula())
                .then(|| book.shown_formula(sheet, row, column))
                .flatten()
                .unwrap_or_else(|| {
                    formatted_cell_text(
                        book,
                        sheet,
                        row,
                        column,
                        &cell,
                        CellKind::of(Some(&cell)),
                        conditional.as_ref(),
                    )
                });
            if value.is_empty() {
                continue;
            }
            if metrics % 512 == 0 {
                fonts.begin_pass(2048, alpha);
            }
            metrics += 1;
            let angle = text_angle(orientation);
            let mut job = oriented_text_job(
                value,
                orientation,
                egui::TextFormat {
                    font_id: style.font.clone(),
                    italics: style.italic,
                    ..Default::default()
                },
            );
            if style.alignment.wrap_text && orientation != TextOrientation::Stacked {
                let filter_inset = if filter_headers
                    .iter()
                    .any(|area| area.top == row && (area.left..=area.right).contains(&column))
                {
                    FILTER_ARROW_SPACE
                } else {
                    0.
                };
                let width = (full_width - 2. * CELL_TEXT_INSET - filter_inset).max(1.);
                job.wrap.max_width = width / angle.cos().abs().max(0.0001);
                job.wrap.break_anywhere = true;
            }
            let galley = fonts.with_pixels_per_point(1.).layout_job(job);
            orientation_bounds(galley.rect, angle).height()
        };
        current_height = current_height.max((measured + 4.).ceil());
    }
    store(&mut heights, current_row, current_height);
    book.apply_fitted_row_heights(sheet, heights)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, GridRange, MergeAction, TextOrientation, blank};

    #[test]
    fn row_autofit_measures_wrapping_and_rotation_without_touching_hidden_or_merged_rows() {
        let mut book = blank();
        book.resize_dimension(0, Dimension::Column(1), 76.).unwrap();
        book.set_user_input(0, 10, 1, "Um cabeçalho que precisa de várias linhas".into())
            .unwrap();
        book.set_user_input(0, 11, 1, "Muito alto se estiver visível".into())
            .unwrap();
        book.set_user_input(0, 12, 1, "Título mesclado".into())
            .unwrap();
        book.set_user_input(0, 13, 2, "Ignorado em coluna oculta".into())
            .unwrap();
        book.edit_merge(
            0,
            GridRange::between((12, 1), (12, 2)),
            MergeAction::Cells,
            false,
        )
        .unwrap();
        let rotate = FormatPatch {
            orientation: Some(TextOrientation::Degrees(90)),
            ..Default::default()
        };
        book.format_grid(0, GridRange::between((11, 1), (11, 1)), &rotate)
            .unwrap();
        book.format_grid(0, GridRange::between((13, 2), (13, 2)), &rotate)
            .unwrap();
        book.format_grid(
            0,
            GridRange::between((10, 1), (10, 1)),
            &FormatPatch {
                alignment: Some(ironcalc::base::types::HorizontalAlignment::Center),
                ..Default::default()
            },
        )
        .unwrap();
        let wrapped_style = book
            .workbook
            .worksheet(0)
            .unwrap()
            .cell(10, 1)
            .unwrap()
            .get_style();
        book.workbook.styles.cell_xfs[wrapped_style as usize]
            .alignment
            .as_mut()
            .unwrap()
            .wrap_text = true;
        book.resize_dimension(0, Dimension::Row(11), 70.).unwrap();
        book.resize_dimension(0, Dimension::Row(12), 105.).unwrap();
        book.workbook
            .worksheet_mut(0)
            .unwrap()
            .set_row_hidden(11, true)
            .unwrap();
        book.edit_columns_hidden(0, 2, 2, true).unwrap();

        let (mut edit, changed) = autofit_rows(
            &mut book,
            0,
            1..=1_048_576,
            None,
            super::super::font_definitions(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(changed, 1);
        let heights = |book: &Book| {
            let sheet = book.workbook.worksheet(0).unwrap();
            [10, 11, 12, 13].map(|number| {
                sheet
                    .rows
                    .iter()
                    .find(|row| row.r == number)
                    .map(|row| row.height)
            })
        };
        let [wrapped, hidden, merged, hidden_column] = heights(&book);
        assert!(wrapped.unwrap() > 23.);
        assert_eq!(
            [hidden, merged, hidden_column],
            [Some(52.5), Some(78.75), None]
        );
        assert!(
            autofit_rows(
                &mut book,
                0,
                1..=1_048_576,
                None,
                super::super::font_definitions()
            )
            .unwrap()
            .is_none()
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(heights(&book), [None, hidden, merged, hidden_column]);
    }
}
