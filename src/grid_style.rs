use crate::book::{Book, Dimension, Result, TextOrientation};
use eframe::egui::{self, Color32, FontFamily, FontId, Rect, Stroke, Vec2};
use egui::epaint::{AlphaFromCoverage, text::Fonts};
use ironcalc::base::cf_types::ExtendedStyle;
use ironcalc::base::types::{
    Alignment, Border, BorderItem, BorderStyle, Cell, Color, Fill, Font, FormulaValue,
    HorizontalAlignment, SpillValue, Style, Theme, VerticalAlignment, Workbook, Worksheet,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;

mod conditional;
mod merged;
mod row_fit;
pub use conditional::draw_icon;
pub use merged::VisibleMerges;
pub use row_fit::autofit_rows;

const BOLD_FAMILY: &str = "spreadsheet-bold";
const FALLBACK_SANS: &str = "spreadsheet-sans";
const CELL_TEXT_INSET: f32 = 5.;
pub const FILTER_ARROW_SPACE: f32 = 19.;
pub const DEFAULT_ROW_PIXELS: f32 = 22.;
pub const WORKSHEET_FONTS: [&str; 3] = ["Segoe UI", "Calibri", "Consolas"];

fn worksheet_font_family(name: &str, bold: bool) -> FontFamily {
    if bold {
        FontFamily::Name(format!("{name} bold").into())
    } else {
        FontFamily::Name(name.into())
    }
}

pub fn configure_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

/// Load worksheet fonts, which can be prepared before the UI installs them.
pub fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    #[cfg(windows)]
    let font_folder = std::env::var_os("SystemRoot")
        .map(|windows| std::path::PathBuf::from(windows).join("Fonts"));
    let mut default_bold = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .insert(FontFamily::Name(FALLBACK_SANS.into()), default_bold.clone());
    for (name, files, fallback) in [
        (
            WORKSHEET_FONTS[0],
            ["segoeui.ttf", "segoeuib.ttf"],
            FontFamily::Proportional,
        ),
        (
            WORKSHEET_FONTS[1],
            ["calibri.ttf", "calibrib.ttf"],
            FontFamily::Proportional,
        ),
        (
            WORKSHEET_FONTS[2],
            ["consola.ttf", "consolab.ttf"],
            FontFamily::Monospace,
        ),
    ] {
        let base = fonts.families[&fallback].clone();
        for (index, file) in files.into_iter().enumerate() {
            let mut faces = base.clone();
            #[cfg(windows)]
            if let Some(folder) = &font_folder
                && let Ok(bytes) = std::fs::read(folder.join(file))
            {
                fonts
                    .font_data
                    .insert(file.into(), Arc::new(egui::FontData::from_owned(bytes)));
                faces.insert(0, file.to_owned());
            }
            #[cfg(not(windows))]
            let _ = file;
            let bold = index == 1;
            if name == WORKSHEET_FONTS[0] {
                if bold {
                    default_bold = faces.clone();
                } else {
                    fonts
                        .families
                        .insert(FontFamily::Proportional, faces.clone());
                }
            }
            fonts
                .families
                .insert(worksheet_font_family(name, bold), faces);
        }
    }
    fonts
        .families
        .insert(FontFamily::Name(BOLD_FAMILY.into()), default_bold);
    fonts
}

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FAMILY.into()))
}

pub fn resolve_color(color: &Color, theme: &Theme, fallback: Color32) -> Color32 {
    if color.is_none() {
        fallback
    } else {
        Color32::from_hex(&color.to_rgb(theme)).unwrap_or(fallback)
    }
}

#[derive(Clone)]
struct DiagonalStroke {
    stroke: Stroke,
    dotted: bool,
    up: bool,
    down: bool,
}

#[derive(Clone)]
pub struct CellAppearance {
    fill: Color32,
    has_fill: bool,
    color: Color32,
    font: FontId,
    italic: bool,
    underline: bool,
    strike: bool,
    alignment: Alignment,
    borders: [Stroke; 4],
    diagonal: Option<DiagonalStroke>,
}

impl CellAppearance {
    pub(crate) fn allows_text_overflow(&self) -> bool {
        self.alignment.text_rotation == 0
            && !self.alignment.wrap_text
            && matches!(
                self.alignment.horizontal,
                HorizontalAlignment::General | HorizontalAlignment::Left
            )
    }

    pub fn for_monochrome_print(mut self) -> Self {
        self.fill = Color32::WHITE;
        self.has_fill = true;
        self.color = Color32::BLACK;
        for stroke in self.borders.iter_mut().filter(|stroke| stroke.width > 0.) {
            stroke.color = Color32::BLACK;
        }
        if let Some(diagonal) = &mut self.diagonal {
            diagonal.stroke.color = Color32::BLACK;
        }
        self
    }

    pub fn from_index(workbook: &Workbook, index: i32, ink: Color32) -> Self {
        let xf = workbook.styles.cell_xfs.get(index as usize);
        let font = xf.and_then(|xf| workbook.styles.fonts.get(xf.font_id as usize));
        let default_font = Font::default();
        let font = font.unwrap_or(&default_font);
        let fill = xf.and_then(|xf| workbook.styles.fills.get(xf.fill_id as usize));
        let border = xf.and_then(|xf| workbook.styles.borders.get(xf.border_id as usize));
        let alignment = xf.and_then(|xf| xf.alignment.clone()).unwrap_or_default();
        Self::from_parts(&workbook.theme, font, fill, border, alignment, ink)
    }

    pub fn from_style(style: &Style, theme: &Theme, ink: Color32) -> Self {
        Self::from_parts(
            theme,
            &style.font,
            Some(&style.fill),
            Some(&style.border),
            style.alignment.clone().unwrap_or_default(),
            ink,
        )
    }

    fn from_parts(
        theme: &Theme,
        font: &Font,
        fill: Option<&Fill>,
        border: Option<&Border>,
        alignment: Alignment,
        ink: Color32,
    ) -> Self {
        let font_id = FontId::new(
            (font.sz as f32 * 4. / 3.).clamp(7., 90.),
            if let Some(name) = WORKSHEET_FONTS
                .iter()
                .find(|name| name.eq_ignore_ascii_case(&font.name))
            {
                worksheet_font_family(name, font.b)
            } else if font.b {
                FontFamily::Name(BOLD_FAMILY.into())
            } else if font.family == 3 {
                FontFamily::Monospace
            } else {
                FontFamily::Name(FALLBACK_SANS.into())
            },
        );
        let border_stroke = |part: &Option<BorderItem>| {
            part.as_ref().map_or(Stroke::NONE, |part| {
                let width: f32 = match part.style {
                    BorderStyle::Thick => 3.,
                    BorderStyle::Thin | BorderStyle::Dotted => 1.,
                    _ => 2.,
                };
                Stroke::new(width, resolve_color(&part.color, theme, ink))
            })
        };
        Self {
            has_fill: fill.is_some_and(|fill| fill.color.is_some()),
            fill: fill.map_or(Color32::WHITE, |fill| {
                resolve_color(&fill.color, theme, Color32::WHITE)
            }),
            color: resolve_color(&font.color, theme, ink),
            font: font_id,
            italic: font.i,
            underline: font.u,
            strike: font.strike,
            alignment,
            borders: border.map_or([Stroke::NONE; 4], |border| {
                [
                    border_stroke(&border.left),
                    border_stroke(&border.top),
                    border_stroke(&border.right),
                    border_stroke(&border.bottom),
                ]
            }),
            diagonal: border.and_then(|border| {
                border.diagonal.as_ref().map(|part| DiagonalStroke {
                    stroke: border_stroke(&border.diagonal),
                    dotted: part.style == BorderStyle::Dotted,
                    up: border.diagonal_up,
                    down: border.diagonal_down,
                })
            }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Text,
    Number,
    Center,
}

impl CellKind {
    pub fn of(cell: Option<&Cell>) -> Self {
        match cell {
            Some(
                Cell::NumberCell { .. }
                | Cell::CellFormula {
                    v: FormulaValue::Number(_),
                    ..
                }
                | Cell::ArrayFormula {
                    v: FormulaValue::Number(_),
                    ..
                }
                | Cell::SpillCell {
                    v: SpillValue::Number(_),
                    ..
                },
            ) => Self::Number,
            Some(
                Cell::BooleanCell { .. }
                | Cell::ErrorCell { .. }
                | Cell::CellFormula {
                    v: FormulaValue::Boolean(_) | FormulaValue::Error { .. },
                    ..
                }
                | Cell::ArrayFormula {
                    v: FormulaValue::Boolean(_) | FormulaValue::Error { .. },
                    ..
                }
                | Cell::SpillCell {
                    v: SpillValue::Boolean(_) | SpillValue::Error(_),
                    ..
                },
            ) => Self::Center,
            _ => Self::Text,
        }
    }
}

pub fn formatted_cell_text(
    book: &Book,
    sheet: u32,
    row: i32,
    column: i32,
    cell: &Cell,
    kind: CellKind,
    conditional: Option<&ExtendedStyle>,
) -> String {
    let override_format = conditional
        .filter(|_| kind == CellKind::Number)
        .and_then(|format| {
            let styles = &book.workbook.styles;
            let base = styles.cell_xfs.get(cell.get_style() as usize)?;
            let ordinary =
                ironcalc::base::number_format::get_num_fmt(base.num_fmt_id, &styles.num_fmts);
            (!ordinary.eq_ignore_ascii_case(&format.style.num_fmt))
                .then_some(format.style.num_fmt.as_str())
        });
    match override_format {
        Some(format) => book.get_formatted_cell_value_with_format(sheet, row, column, format),
        None => book.get_formatted_cell_value(sheet, row, column),
    }
    .unwrap_or_default()
}

pub fn formula_column_scale(show_formulas: bool) -> f32 {
    if show_formulas { 2. } else { 1. }
}

pub fn fit_column(
    book: &Book,
    sheet: u32,
    column: i32,
    hidden_rows: &[i32],
    definitions: egui::FontDefinitions,
) -> Result<Option<f32>> {
    let worksheet = book.workbook.worksheet(sheet)?;
    let dimension = Dimension::Column(column);
    let show_formulas = book.sheet_shows_formulas(sheet);
    let column_scale = formula_column_scale(show_formulas);
    let maximum = dimension.clamp_pixels(f32::INFINITY);
    let alpha = AlphaFromCoverage::default();
    let mut fonts = Fonts::new(2048, alpha, definitions);
    let mut styles = HashMap::new();
    let mut filter_headers: HashSet<_> = book
        .table_outlines(sheet)
        .into_iter()
        .filter(|table| {
            table.header && table.filter && (table.area.left..=table.area.right).contains(&column)
        })
        .map(|table| table.area.top)
        .collect();
    if let Some(area) = book.range_auto_filter(sheet)
        && (area.left..=area.right).contains(&column)
    {
        filter_headers.insert(area.top);
    }
    let has_conditional_formats = !worksheet.conditional_formatting.is_empty();
    let merged: Vec<_> = worksheet
        .merged_cells
        .iter()
        .filter(|area| area.width > 1 && (area.column..=area.last_column()).contains(&column))
        .collect();
    let mut hidden = hidden_rows.iter().copied().peekable();
    let mut width: f32 = 0.;
    for (index, row) in worksheet.sheet_data.row_indices().enumerate() {
        // Bound the text layout cache even when every row contains different text.
        if index % 512 == 0 {
            fonts.begin_pass(2048, alpha);
        }
        while hidden.next_if(|&number| number < row).is_some() {}
        if hidden.peek() == Some(&row) || merged.iter().any(|area| area.contains(row, column)) {
            continue;
        }
        let Some(cell) = worksheet.cell(row, column) else {
            continue;
        };
        let conditional = has_conditional_formats
            .then(|| {
                book.get_conditional_style_for_cell(sheet, row, column)
                    .ok()
                    .flatten()
            })
            .flatten();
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
        let conditional_appearance = conditional.as_ref().map(|format| {
            CellAppearance::from_style(&format.style, &book.workbook.theme, Color32::BLACK)
        });
        let style = conditional_appearance.as_ref().unwrap_or_else(|| {
            styles.entry(cell.get_style()).or_insert_with(|| {
                CellAppearance::from_index(&book.workbook, cell.get_style(), Color32::BLACK)
            })
        });
        let orientation = TextOrientation::from_xlsx(style.alignment.text_rotation);
        let job = oriented_text_job(
            value,
            orientation,
            egui::TextFormat {
                font_id: style.font.clone(),
                italics: style.italic,
                ..Default::default()
            },
        );
        let galley = fonts.with_pixels_per_point(1.).layout_job(job);
        let text_width = orientation_bounds(galley.rect, text_angle(orientation)).width();
        let arrow = if filter_headers.contains(&row) {
            FILTER_ARROW_SPACE
        } else {
            0.
        };
        width = width.max(text_width + 2. * CELL_TEXT_INSET + arrow + 1.);
        if width >= maximum * column_scale {
            return Ok(Some(maximum));
        }
    }
    Ok((width > 0.).then(|| dimension.clamp_pixels((width / column_scale).ceil())))
}

pub struct GridCell<'a> {
    pub zoom: f32,
    pub value: String,
    pub kind: CellKind,
    pub style: &'a CellAppearance,
    pub conditional: Option<(&'a ExtendedStyle, &'a Theme)>,
    pub in_selection: bool,
    pub selection_edges: [bool; 4],
    pub active: bool,
    pub grid_lines: bool,
    pub table_fill: Option<Color32>,
    pub trailing_space: f32,
}

impl GridCell<'_> {
    pub fn paint(self, ui: &egui::Ui, rect: Rect, grid_color: Color32, accent: Color32) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let painter = ui.painter_at(rect);
        let (leading_space, show_value) = self.paint_decoration(&painter, rect, grid_color, accent);
        if show_value && !self.value.is_empty() {
            painter.add(self.text_shape(rect, &painter, leading_space));
        }
    }

    pub(crate) fn paint_decoration(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        grid_color: Color32,
        accent: Color32,
    ) -> (f32, bool) {
        let fill = if self.style.has_fill {
            self.style.fill
        } else {
            self.table_fill.unwrap_or(self.style.fill)
        };
        painter.rect_filled(rect, 0., fill);
        let (leading_space, show_value) = self.conditional.map_or((0., true), |(style, theme)| {
            conditional::draw(style, theme, painter, rect)
        });
        if self.in_selection && !self.active {
            painter.rect_filled(
                rect,
                0.,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 24),
            );
        }
        let edges = [
            [rect.left_top(), rect.left_bottom()],
            [rect.left_top(), rect.right_top()],
            [rect.right_top(), rect.right_bottom()],
            [rect.left_bottom(), rect.right_bottom()],
        ];
        for (side, (edge, &border)) in edges.into_iter().zip(&self.style.borders).enumerate() {
            if border != Stroke::NONE {
                painter.line_segment(edge, border);
            } else if self.grid_lines && side >= 2 {
                // Keep the full hairline inside the cell before its neighbor paints.
                let offset = if side == 2 { Vec2::X } else { Vec2::Y } * 0.5;
                painter.line_segment(
                    [edge[0] - offset, edge[1] - offset],
                    Stroke::new(1_f32, grid_color),
                );
            }
        }
        if let Some(diagonal) = &self.style.diagonal {
            for (enabled, edge) in [
                (diagonal.up, [rect.left_bottom(), rect.right_top()]),
                (diagonal.down, [rect.left_top(), rect.right_bottom()]),
            ] {
                if enabled {
                    if diagonal.dotted {
                        painter.extend(egui::Shape::dotted_line(
                            &edge,
                            diagonal.stroke.color,
                            2.5,
                            0.5,
                        ));
                    } else {
                        painter.line_segment(edge, diagonal.stroke);
                    }
                }
            }
        }
        if self.in_selection && !self.selection_edges.iter().all(|&selected| selected) {
            let inset = 0.8;
            let edges = [
                [
                    rect.left_top() + Vec2::new(inset, 0.),
                    rect.left_bottom() + Vec2::new(inset, 0.),
                ],
                [
                    rect.left_top() + Vec2::new(0., inset),
                    rect.right_top() + Vec2::new(0., inset),
                ],
                [
                    rect.right_top() - Vec2::new(inset, 0.),
                    rect.right_bottom() - Vec2::new(inset, 0.),
                ],
                [
                    rect.left_bottom() - Vec2::new(0., inset),
                    rect.right_bottom() - Vec2::new(0., inset),
                ],
            ];
            for (edge, selected) in edges.into_iter().zip(self.selection_edges) {
                if selected {
                    painter.line_segment(edge, Stroke::new(1.5_f32, accent));
                }
            }
        }
        if self.active {
            painter.rect_stroke(
                rect,
                0.,
                Stroke::new(2_f32, accent),
                egui::StrokeKind::Inside,
            );
            if self.selection_edges[2] && self.selection_edges[3] {
                painter.rect_filled(
                    Rect::from_min_max(rect.right_bottom() - Vec2::splat(4.), rect.right_bottom()),
                    0.,
                    accent,
                );
            }
        }
        (leading_space, show_value)
    }

    pub(crate) fn text_shape(
        self,
        rect: Rect,
        painter: &egui::Painter,
        leading_space: f32,
    ) -> egui::epaint::TextShape {
        let style = self.style;
        let mut area = rect.shrink2(Vec2::new(CELL_TEXT_INSET, 2.) * self.zoom);
        area.min.x = (area.min.x + leading_space).min(area.max.x);
        area.max.x = (area.max.x - self.trailing_space).max(area.min.x);
        let width = area.width().max(0.);
        let mut font = style.font.clone();
        font.size *= self.zoom;
        let color = style.color;
        let format = egui::TextFormat {
            font_id: font.clone(),
            color,
            italics: style.italic,
            underline: if style.underline {
                Stroke::new(1_f32, color)
            } else {
                Stroke::NONE
            },
            strikethrough: if style.strike {
                Stroke::new(1_f32, color)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        let orientation = TextOrientation::from_xlsx(style.alignment.text_rotation);
        if orientation != TextOrientation::Degrees(0) {
            let angle = text_angle(orientation);
            let mut job = oriented_text_job(self.value, orientation, format);
            if angle != 0. && style.alignment.wrap_text {
                let (sin, cos) = angle.sin_cos();
                job.wrap.max_width = (area.width() / cos.abs().max(0.0001))
                    .min(area.height() / sin.abs().max(0.0001));
                job.wrap.break_anywhere = true;
            }
            let galley = painter.layout_job(job);
            let bounds = orientation_bounds(galley.rect, angle);
            let left = match style.alignment.horizontal {
                HorizontalAlignment::Right => area.right() - bounds.width(),
                HorizontalAlignment::Center | HorizontalAlignment::CenterContinuous => {
                    area.center().x - bounds.width() / 2.
                }
                HorizontalAlignment::General
                    if orientation == TextOrientation::Stacked || self.kind == CellKind::Center =>
                {
                    area.center().x - bounds.width() / 2.
                }
                HorizontalAlignment::General if self.kind == CellKind::Number => {
                    area.right() - bounds.width()
                }
                _ => area.left(),
            };
            let top = match style.alignment.vertical {
                VerticalAlignment::Top => area.top(),
                VerticalAlignment::Center => area.center().y - bounds.height() / 2.,
                _ => area.bottom() - bounds.height(),
            };
            return egui::epaint::TextShape::new(
                egui::pos2(left - bounds.min.x, top - bounds.min.y),
                galley,
                color,
            )
            .with_angle(angle);
        }
        let mut job = egui::text::LayoutJob::single_section(self.value, format.clone());
        let rows = (area.height() / font.size).floor().max(1.) as usize;
        if self.kind == CellKind::Number && !style.alignment.wrap_text {
            job.wrap.max_rows = 1;
        } else {
            job.wrap.max_width = width;
            job.wrap.max_rows = if style.alignment.wrap_text { rows } else { 1 };
            job.wrap.break_anywhere = true;
        }
        let mut galley = painter.layout_job(job);
        if self.kind == CellKind::Number && galley.size().x > width && !style.alignment.wrap_text {
            let hash_width = painter
                .layout_no_wrap("#".into(), font, color)
                .size()
                .x
                .max(1.);
            let hashes = (width / hash_width).floor().max(1.) as usize;
            galley = painter.layout_job(egui::text::LayoutJob::single_section(
                "#".repeat(hashes),
                format,
            ));
        }
        let x = match style.alignment.horizontal {
            HorizontalAlignment::Right => area.right() - galley.size().x,
            HorizontalAlignment::Center | HorizontalAlignment::CenterContinuous => {
                area.center().x - galley.size().x / 2.
            }
            HorizontalAlignment::General if self.kind == CellKind::Number => {
                area.right() - galley.size().x
            }
            HorizontalAlignment::General if self.kind == CellKind::Center => {
                area.center().x - galley.size().x / 2.
            }
            _ => area.left(),
        };
        let y = match style.alignment.vertical {
            VerticalAlignment::Top => area.top(),
            VerticalAlignment::Center => area.center().y - galley.size().y / 2.,
            _ => area.bottom() - galley.size().y,
        };
        let last_fitting_y = (rect.bottom() - galley.size().y).max(rect.top());
        egui::epaint::TextShape::new(
            egui::pos2(x.max(area.left()), y.max(area.top()).min(last_fitting_y)),
            galley,
            color,
        )
    }
}

fn text_angle(orientation: TextOrientation) -> f32 {
    match orientation {
        TextOrientation::Degrees(degrees) => -f32::from(degrees).to_radians(),
        TextOrientation::Stacked => 0.,
    }
}

fn orientation_bounds(rect: Rect, angle: f32) -> Rect {
    if angle == 0. {
        rect
    } else {
        rect.rotate_bb(egui::emath::Rot2::from_angle(angle))
    }
}

fn oriented_text_job(
    text: String,
    orientation: TextOrientation,
    format: egui::TextFormat,
) -> egui::text::LayoutJob {
    if orientation != TextOrientation::Stacked {
        return egui::text::LayoutJob::single_section(text, format);
    }
    let mut stacked = String::with_capacity(text.len());
    for (line, text) in text.split('\n').enumerate() {
        if line > 0 {
            stacked.push('\n');
        }
        for (index, grapheme) in text.trim_end_matches('\r').graphemes(true).enumerate() {
            if index > 0 {
                stacked.push('\n');
            }
            stacked.push_str(grapheme);
        }
    }
    let mut job = egui::text::LayoutJob::single_section(stacked, format);
    job.halign = egui::Align::Center;
    job
}

#[derive(Default)]
pub struct RowHeights {
    /// Visible index, height, and cumulative change from the default through that row.
    rows: Vec<(usize, f32, f32)>,
}

impl RowHeights {
    pub fn new(sheet: &Worksheet, hidden_rows: &[i32], default: f32) -> Self {
        let mut rows = Vec::new();
        let mut hidden = 0;
        let mut previous = 0;
        let mut sorted = true;
        for row in &sheet.rows {
            if !row.custom_height
                || row.hidden
                || !row.height.is_finite()
                || !(1..=1_048_576).contains(&row.r)
            {
                continue;
            }
            if row.r <= previous {
                sorted = false;
                hidden = hidden_rows.partition_point(|&index| index < row.r);
            } else {
                while hidden_rows.get(hidden).is_some_and(|&index| index < row.r) {
                    hidden += 1;
                }
            }
            let index = row.r as usize - 1 - hidden;
            sorted &= rows.last().is_none_or(|&(previous, _, _)| previous < index);
            rows.push((index, (row.height as f32 * 4. / 3.).clamp(6., 546.), 0.));
            previous = row.r;
        }
        if !sorted {
            rows.sort_unstable_by_key(|entry| entry.0);
        }
        rows.dedup_by_key(|entry| entry.0);
        let mut delta = 0.;
        for (_, height, cumulative) in &mut rows {
            delta += *height - default;
            *cumulative = delta;
        }
        Self { rows }
    }

    pub fn top(&self, index: usize, default: f32) -> f32 {
        let before = self.rows.partition_point(|entry| entry.0 < index);
        let delta = before.checked_sub(1).map_or(0., |i| self.rows[i].2);
        index as f32 * default + delta
    }

    pub fn height(&self, index: usize, default: f32) -> f32 {
        self.rows
            .binary_search_by_key(&index, |entry| entry.0)
            .ok()
            .map_or(default, |i| self.rows[i].1)
    }

    pub fn index_at(&self, offset: f32, total: usize, default: f32) -> usize {
        let (mut low, mut high) = (0, total);
        while low < high {
            let mid = low + (high - low) / 2;
            if self.top(mid + 1, default) <= offset {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }
}

#[test]
fn stacked_orientation_keeps_graphemes_and_explicit_blank_lines() {
    let job = oriented_text_job(
        "Ae\u{301}👩‍💻\r\n\nB".to_owned(),
        TextOrientation::Stacked,
        egui::TextFormat::default(),
    );
    assert_eq!(job.text, "A\ne\u{301}\n👩‍💻\n\nB");
    assert_eq!(job.halign, egui::Align::Center);
    let rect = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(40., 13.));
    let angle = text_angle(TextOrientation::Degrees(90));
    let rotated = orientation_bounds(rect, angle);
    assert!((rotated.width() - 13.).abs() < 0.01);
    assert!((rotated.height() - 40.).abs() < 0.01);
    assert!((rotated.min.y + 40.).abs() < 0.01);
}
