use crate::{
    book::{Book, DocumentPage, HeaderFooterSections, PreviewPage, PrintPreview, PrintedLine},
    grid_style::{self, CellAppearance, CellKind, GridCell},
};
use eframe::egui::{self, Align, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use ironcalc::base::expressions::utils::number_to_column;
use ironcalc::base::types::Cell;
use std::{collections::HashMap, path::Path};

const INK: Color32 = Color32::from_gray(36);
const ACCENT: Color32 = Color32::from_rgb(24, 103, 65);

pub struct PageDrawing<'a> {
    pub book: &'a Book,
    pub page: DocumentPage<'a>,
    pub title: &'a str,
    pub path: Option<&'a Path>,
    pub timestamp: &'a chrono::DateTime<chrono::Local>,
}

impl PageDrawing<'_> {
    pub fn paint(&self, ui: &mut egui::Ui, paper: Rect, zoom: f32) {
        let DocumentPage {
            preview,
            index,
            number,
            total,
        } = self.page;
        let Some(page) = preview.page(index) else {
            return;
        };
        let sheet_index = preview.sheet();
        let Ok(worksheet) = self.book.workbook.worksheet(sheet_index) else {
            return;
        };
        SheetPage {
            book: self.book,
            index: sheet_index,
            paper,
            zoom,
        }
        .paint(ui, preview, &page);
        let fields = HeaderFields {
            number,
            count: total,
            title: self.title,
            path: self.path,
            sheet: &worksheet.name,
            date: self.timestamp.format("%d/%m/%Y").to_string(),
            time: self.timestamp.format("%H:%M").to_string(),
        };
        paint_header_footer(ui, preview, index, paper, zoom, &fields);
    }
}

struct SheetPage<'a> {
    book: &'a Book,
    index: u32,
    paper: Rect,
    zoom: f32,
}

impl SheetPage<'_> {
    fn paint(&self, ui: &mut egui::Ui, preview: &PrintPreview, page: &PreviewPage) {
        let Ok(worksheet) = self.book.workbook.worksheet(self.index) else {
            return;
        };
        let margins = preview.settings.margins;
        let zoom = self.zoom;
        let points = (preview.scale as f32) * zoom;
        let origin =
            self.paper.min + Vec2::new(page.origin[0] as f32, page.origin[1] as f32) * zoom;
        let right = self.paper.right() - margins.right as f32 * 72. * zoom;
        let bottom = self.paper.bottom() - margins.bottom as f32 * 72. * zoom;
        let clip = Rect::from_min_max(origin, Pos2::new(right, bottom)).intersect(ui.clip_rect());
        let parent_clip = ui.clip_rect();
        ui.set_clip_rect(clip);

        let is_printable = |line: &&PrintedLine| (line.end - line.start) * f64::from(points) >= 0.7;
        let rows: Vec<_> = page.rows.iter().filter(is_printable).collect();
        let columns: Vec<_> = page.columns.iter().filter(is_printable).collect();
        if preview.settings.print_headings {
            let [left, top] = preview.heading_size();
            let painter = ui.painter();
            let font = FontId::proportional(9. * points);
            for row in &rows {
                let y = origin.y + (row.start + row.end) as f32 * 0.5 * points;
                painter.text(
                    Pos2::new(origin.x + left as f32 * points * 0.53, y),
                    Align2::CENTER_CENTER,
                    row.index,
                    font.clone(),
                    INK,
                );
            }
            for col in &columns {
                let x = origin.x + (col.start + col.end) as f32 * 0.5 * points;
                painter.text(
                    Pos2::new(x, origin.y + top as f32 * points * 0.5),
                    Align2::CENTER_CENTER,
                    number_to_column(col.index).unwrap_or_default(),
                    font.clone(),
                    INK,
                );
            }
        }
        let rect = |first_row: &PrintedLine,
                    first_col: &PrintedLine,
                    last_row: &PrintedLine,
                    last_col: &PrintedLine| {
            Rect::from_min_max(
                origin + Vec2::new(first_col.start as f32, first_row.start as f32) * points,
                origin + Vec2::new(last_col.end as f32, last_row.end as f32) * points,
            )
        };
        let mut merged = HashMap::new();
        for merge in &worksheet.merged_cells {
            let row_span = merge.row..=merge.last_row();
            let col_span = merge.column..=merge.last_column();
            let row_parts = merged_fragments(&rows, row_span);
            let col_parts = merged_fragments(&columns, col_span);
            let mut first_fragment = true;
            for row_part in row_parts {
                for col_part in col_parts.clone() {
                    let first_row = row_part[0];
                    let first_col = col_part[0];
                    let merged_rect = rect(
                        first_row,
                        first_col,
                        row_part.last().unwrap(),
                        col_part.last().unwrap(),
                    );
                    for row in row_part {
                        for col in col_part {
                            merged.insert((row.index, col.index), None);
                        }
                    }
                    merged.insert(
                        (first_row.index, first_col.index),
                        Some((merged_rect, merge.row, merge.column, first_fragment)),
                    );
                    first_fragment = false;
                }
            }
        }

        let monochrome = preview.settings.black_and_white;
        let mut styles = HashMap::new();
        let mut text_shapes = Vec::new();
        let mut text_limits = vec![0.; columns.len()];
        for row in rows {
            let mut limit = columns.last().map_or(0., |col| col.end);
            for (index, col) in columns.iter().enumerate().rev() {
                text_limits[index] = limit;
                if merged.contains_key(&(row.index, col.index))
                    || worksheet
                        .cell(row.index, col.index)
                        .is_some_and(|cell| !matches!(&*cell, Cell::EmptyCell { .. }))
                {
                    limit = col.start;
                }
            }
            for (index, col) in columns.iter().enumerate() {
                let (cell_rect, value_row, value_col, show_value) =
                    match merged.get(&(row.index, col.index)) {
                        Some(Some(part)) => *part,
                        Some(None) => continue,
                        None => (rect(row, col, row, col), row.index, col.index, true),
                    };
                if !ui.is_rect_visible(cell_rect) {
                    continue;
                }
                let cell = worksheet.cell(value_row, value_col);
                let style_index = cell
                    .as_deref()
                    .map(|cell| cell.get_style())
                    .or_else(|| preview.row_styles.get(&value_row).copied())
                    .or_else(|| {
                        worksheet
                            .cols
                            .iter()
                            .find(|column| (column.min..=column.max).contains(&value_col))
                            .and_then(|column| column.style)
                    })
                    .unwrap_or_default();
                let kind = CellKind::of(cell.as_deref());
                let conditional = if !monochrome && !worksheet.conditional_formatting.is_empty() {
                    self.book
                        .get_conditional_style_for_cell(self.index, value_row, value_col)
                        .ok()
                        .flatten()
                } else {
                    None
                };
                let appearance = conditional.as_ref().map(|format| {
                    CellAppearance::from_style(&format.style, &self.book.workbook.theme, INK)
                });
                let style = appearance.as_ref().unwrap_or_else(|| {
                    styles.entry(style_index).or_insert_with(|| {
                        let style =
                            CellAppearance::from_index(&self.book.workbook, style_index, INK);
                        if monochrome {
                            style.for_monochrome_print()
                        } else {
                            style
                        }
                    })
                });
                let value =
                    cell.as_deref()
                        .filter(|_| show_value)
                        .map_or_else(String::new, |cell| {
                            if preview.settings.cell_errors
                                == crate::book::PrintCellErrors::Displayed
                            {
                                grid_style::formatted_cell_text(
                                    self.book,
                                    self.index,
                                    value_row,
                                    value_col,
                                    cell,
                                    kind,
                                    conditional.as_ref(),
                                )
                            } else {
                                self.book.print_cell_text(
                                    self.index,
                                    value_row,
                                    value_col,
                                    preview.settings.cell_errors,
                                )
                            }
                        });
                let cell = GridCell {
                    zoom: points * 0.75,
                    value,
                    kind,
                    style,
                    conditional: conditional
                        .as_ref()
                        .map(|style| (style, &self.book.workbook.theme)),
                    in_selection: false,
                    selection_edges: [false; 4],
                    active: false,
                    grid_lines: preview.settings.print_grid_lines,
                    table_fill: None,
                    trailing_space: 0.,
                };
                let painter = ui.painter_at(cell_rect);
                let (leading, shows_value) =
                    cell.paint_decoration(&painter, cell_rect, Color32::from_gray(210), ACCENT);
                if shows_value && !cell.value.is_empty() {
                    let mut text_rect = cell_rect;
                    if kind == CellKind::Text
                        && style.allows_text_overflow()
                        && !merged.contains_key(&(row.index, col.index))
                    {
                        text_rect.max.x = text_rect
                            .max
                            .x
                            .max(origin.x + text_limits[index] as f32 * points);
                    }
                    let text = cell.text_shape(text_rect, &painter, leading);
                    text_shapes.push((text_rect, text));
                }
            }
            for (text_rect, text) in text_shapes.drain(..) {
                ui.painter_at(text_rect).add(text);
            }
        }
        ui.set_clip_rect(parent_clip);
    }
}

fn merged_fragments<'a, 'b>(
    lines: &'a [&'b PrintedLine],
    range: std::ops::RangeInclusive<i32>,
) -> impl Iterator<Item = &'a [&'b PrintedLine]> + Clone {
    lines
        .chunk_by({
            let range = range.clone();
            move |left, right| range.contains(&left.index) == range.contains(&right.index)
        })
        .filter(move |group| range.contains(&group[0].index))
}

struct HeaderFields<'a> {
    number: i64,
    count: usize,
    title: &'a str,
    path: Option<&'a Path>,
    sheet: &'a str,
    date: String,
    time: String,
}

fn paint_header_footer(
    ui: &egui::Ui,
    preview: &PrintPreview,
    index: usize,
    paper: Rect,
    zoom: f32,
    fields: &HeaderFields<'_>,
) {
    let (header, footer) = preview.page_text(index);
    let [left, right] = preview.header_footer_horizontal_margins();
    let usable_left = paper.left() + left as f32 * zoom;
    let usable_right = paper.right() - right as f32 * zoom;
    let painter = ui.painter_at(paper);
    let scale = preview.header_footer_scale() as f32 * zoom;
    let margins = preview.settings.margins;
    for (sections, y, bottom) in [
        (
            header,
            paper.top() + margins.header as f32 * 72. * zoom,
            false,
        ),
        (
            footer,
            paper.bottom() - margins.footer as f32 * 72. * zoom,
            true,
        ),
    ] {
        let HeaderFooterSections {
            left,
            center,
            right,
        } = sections;
        for (text, x, align) in [
            (left, usable_left, Align::Min),
            (center, (usable_left + usable_right) / 2., Align::Center),
            (right, usable_right, Align::Max),
        ] {
            if text.is_empty() {
                continue;
            }
            let job = header_layout(text, fields, scale, preview.settings.black_and_white);
            let galley = painter.layout_job(job);
            let top = if bottom { y - galley.size().y } else { y };
            let x = x - align.to_factor() * galley.size().x;
            painter.galley(Pos2::new(x, top), galley, INK);
        }
    }
}

fn header_layout(
    text: &str,
    fields: &HeaderFields<'_>,
    scale: f32,
    monochrome: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut rest = text;
    let mut format = egui::TextFormat::simple(FontId::proportional(11. * scale), INK);
    let (mut bold, mut underline, mut strike) = (false, false, false);
    while let Some((literal, token)) = rest.split_once('&') {
        if !literal.is_empty() {
            job.append(literal, 0., format.clone());
        }
        let Some(key) = token.chars().next() else {
            job.append("&", 0., format.clone());
            return job;
        };
        rest = &token[key.len_utf8()..];
        let mut field = String::new();
        match key {
            '&' => field.push('&'),
            'P' => {
                let mut page = fields.number;
                if let Some(sign @ ('+' | '-')) = rest.chars().next() {
                    let length = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
                    if let Ok(delta) = rest[1..1 + length].parse::<i32>() {
                        page += if sign == '+' {
                            i64::from(delta)
                        } else {
                            -i64::from(delta)
                        };
                        rest = &rest[1 + length..];
                    }
                }
                field = page.to_string();
            }
            'N' => field = fields.count.to_string(),
            'A' => field.push_str(fields.sheet),
            'D' => field.push_str(&fields.date),
            'T' => field.push_str(&fields.time),
            'F' => field.push_str(fields.title),
            'Z' => {
                if let Some(parent) = fields.path.and_then(Path::parent) {
                    field = parent.display().to_string();
                    field.push(std::path::MAIN_SEPARATOR);
                }
            }
            'B' => bold = !bold,
            'I' => format.italics = !format.italics,
            'U' | 'E' => underline = !underline,
            'S' => strike = !strike,
            '"' => {
                if let Some((face, next)) = rest.split_once('"') {
                    if let Some((_, style)) = face.split_once(',') {
                        let style = style.to_ascii_lowercase();
                        bold = style.contains("bold");
                        format.italics = style.contains("italic");
                    }
                    rest = next;
                }
            }
            'K' => {
                if let Some(rgb) = rest.get(..6)
                    && rgb
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b'+' | b'-'))
                {
                    if !monochrome && let Ok(color) = Color32::from_hex(&format!("#{rgb}")) {
                        format.color = color;
                    }
                    rest = &rest[6..];
                }
            }
            digit if digit.is_ascii_digit() => {
                let length = rest.bytes().take_while(u8::is_ascii_digit).count();
                if let Ok(size) = token[..1 + length].parse::<u16>() {
                    format.font_id.size = f32::from(size.clamp(1, 409)) * scale;
                }
                rest = &rest[length..];
            }
            _ => {}
        }
        let size = format.font_id.size;
        format.font_id = if bold {
            grid_style::bold_font(size)
        } else {
            FontId::proportional(size)
        };
        format.underline = if underline {
            Stroke::new(0.7_f32, format.color)
        } else {
            Stroke::NONE
        };
        format.strikethrough = if strike {
            Stroke::new(0.7_f32, format.color)
        } else {
            Stroke::NONE
        };
        if !field.is_empty() {
            job.append(&field, 0., format.clone());
        }
    }
    job.append(rest, 0., format);
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_text_can_extend_through_empty_cells_up_to_the_next_value() {
        use crate::book::{GridRange, PrintScope, blank};
        let mut book = blank();
        let heading = "Relatório detalhado de fevereiro";
        book.set_user_input(0, 1, 1, heading.into()).unwrap();
        book.edit_print_area(0, Some(GridRange::between((1, 1), (1, 5))))
            .unwrap();
        let render = |book: &Book| {
            let preview = book
                .print_document(PrintScope::ActiveSheet(0), false)
                .unwrap();
            let page = preview.page(0).unwrap();
            let [width, height] = page.preview.paper_size.map(|points| points as f32);
            let paper = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height));
            let ctx = egui::Context::default();
            grid_style::configure_fonts(&ctx);
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(paper),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            PageDrawing {
                                book,
                                page,
                                title: "Pasta.xlsx",
                                path: None,
                                timestamp: &chrono::Local::now(),
                            }
                            .paint(ui, paper, 1.);
                        });
                },
            );
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(
                        text.galley
                            .rows
                            .iter()
                            .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(render(&book), [heading]);
        book.set_user_input(0, 1, 2, "Limite".into()).unwrap();
        let values = render(&book);
        assert_eq!(values.len(), 2);
        assert!(values[0].ends_with('…'), "{values:?}");
        assert_eq!(values[1], "Limite");
    }

    #[test]
    fn expands_header_fields_escapes_and_page_offsets() {
        let fields = HeaderFields {
            number: 7,
            count: 9,
            title: "Relatório.xlsx",
            path: None,
            sheet: "Janeiro",
            date: "03/12/2026".into(),
            time: "12:00".into(),
        };
        let job = header_layout("&B&A&B && &P+2/&N &F\n&D &T", &fields, 1., false);
        assert_eq!(job.text, "Janeiro & 9/9 Relatório.xlsx\n03/12/2026 12:00");
        assert_eq!(job.sections[0].format.font_id, grid_style::bold_font(11.));
    }
}
