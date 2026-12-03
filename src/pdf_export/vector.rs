use crate::book::Result;
use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, Pos2, Rect, Shape, Stroke,
    epaint::{ClippedShape, ColorMode, TextShape},
};
use krilla::{
    color::rgb,
    geom::{Path, PathBuilder, Point, Rect as PdfRect, Transform},
    num::NormalizedF32,
    paint::{Fill, FillRule, LinearGradient, SpreadMethod, Stop, Stroke as PdfStroke},
    surface::Surface,
    text::{Font, GlyphId, KrillaGlyph},
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use ttf_parser::{Face, Permissions};

pub(super) struct FontSet {
    faces: Vec<PdfFace>,
    families: BTreeMap<FontFamily, Vec<usize>>,
    glyphs: HashMap<(usize, char), Option<GlyphId>>,
}

struct PdfFace {
    source: Arc<FontData>,
    font: Font,
}

impl FontSet {
    pub(super) fn new(definitions: &FontDefinitions) -> Result<Self> {
        let mut faces = Vec::new();
        let mut indices = HashMap::new();
        for (name, data) in &definitions.font_data {
            let Ok(face) = Face::parse(&data.font, data.index) else {
                continue;
            };
            if matches!(face.permissions(), Some(Permissions::Restricted))
                || !face.is_subsetting_allowed()
                || !face.is_outline_embedding_allowed()
            {
                continue;
            }
            if let Some(font) = Font::new(data.font.to_vec().into(), data.index) {
                indices.insert(name.as_str(), faces.len());
                faces.push(PdfFace {
                    source: Arc::clone(data),
                    font,
                });
            }
        }
        let families = definitions
            .families
            .iter()
            .map(|(family, names)| {
                let members = names
                    .iter()
                    .filter_map(|name| indices.get(name.as_str()).copied())
                    .collect();
                (family.clone(), members)
            })
            .collect::<BTreeMap<FontFamily, Vec<usize>>>();
        if families
            .get(&FontFamily::Proportional)
            .is_none_or(Vec::is_empty)
        {
            return Err("Nenhuma fonte disponível permite incorporação no PDF.".into());
        }
        Ok(Self {
            faces,
            families,
            glyphs: HashMap::new(),
        })
    }

    fn glyph(&mut self, family: &FontFamily, character: char) -> (usize, GlyphId) {
        let fallback = &self.families[&FontFamily::Proportional];
        let stack = self
            .families
            .get(family)
            .filter(|stack| !stack.is_empty())
            .unwrap_or(fallback);
        for &index in stack.iter() {
            let cached = self.glyphs.entry((index, character)).or_insert_with(|| {
                let data = &self.faces[index].source;
                Face::parse(&data.font, data.index)
                    .ok()?
                    .glyph_index(character)
                    .map(|id| GlyphId::new(u32::from(id.0)))
            });
            if let Some(id) = cached {
                return (index, *id);
            }
        }
        (stack[0], GlyphId::new(0))
    }
}

pub(super) fn draw(
    surface: &mut Surface<'_>,
    fonts: &mut FontSet,
    paper: Rect,
    shapes: Vec<ClippedShape>,
) {
    if let Some(path) = rectangle(paper) {
        draw_path(surface, &path, Color32::WHITE, Stroke::NONE);
    }
    let mut clip = paper;
    for ClippedShape { clip_rect, shape } in shapes {
        let next = paper.intersect(clip_rect);
        if !next.is_positive() {
            continue;
        }
        if next != clip {
            if clip != paper {
                surface.pop();
            }
            if next != paper
                && let Some(path) = rectangle(next)
            {
                surface.push_clip_path(&path, &FillRule::NonZero);
            }
            clip = next;
        }
        draw_shape(surface, fonts, shape);
    }
    if clip != paper {
        surface.pop();
    }
}

fn draw_shape(surface: &mut Surface<'_>, fonts: &mut FontSet, shape: Shape) {
    match shape {
        Shape::Vec(items) => {
            for item in items {
                draw_shape(surface, fonts, item);
            }
        }
        Shape::Rect(rect) => {
            if let Some(path) = rectangle(rect.rect) {
                draw_path(surface, &path, rect.fill, rect.stroke);
            }
        }
        Shape::LineSegment { points, stroke } => {
            draw_line(surface, points[0], points[1], stroke);
        }
        Shape::Circle(circle) => {
            let k = circle.radius * 0.552_284_8;
            let r = circle.radius;
            let Pos2 { x, y } = circle.center;
            let mut path = PathBuilder::new();
            path.move_to(x + r, y);
            path.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
            path.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
            path.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
            path.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
            path.close();
            if let Some(path) = path.finish() {
                draw_path(surface, &path, circle.fill, circle.stroke);
            }
        }
        Shape::Path(poly) => {
            if let Some((&first, points)) = poly.points.split_first() {
                let mut builder = PathBuilder::new();
                builder.move_to(first.x, first.y);
                for point in points {
                    builder.line_to(point.x, point.y);
                }
                if poly.closed {
                    builder.close();
                }
                if let Some(path) = builder.finish() {
                    draw_path(
                        surface,
                        &path,
                        poly.fill,
                        Stroke::new(
                            poly.stroke.width,
                            match poly.stroke.color {
                                ColorMode::Solid(color) => color,
                                ColorMode::UV(_) => Color32::BLACK,
                            },
                        ),
                    );
                }
            }
        }
        Shape::Text(text) => draw_text(surface, fonts, &text),
        Shape::Mesh(mesh) => {
            // The worksheet painter uses a four-vertex horizontal gradient for data bars.
            if let [left, right, _, bottom] = mesh.vertices.as_slice()
                && let Some(path) = rectangle(Rect::from_min_max(
                    left.pos,
                    Pos2::new(right.pos.x, bottom.pos.y),
                ))
            {
                let stop = |color, offset| Stop {
                    color: rgb_color(color).into(),
                    offset,
                    opacity: opacity(color),
                };
                surface.set_stroke(None);
                surface.set_fill(Some(Fill {
                    paint: LinearGradient {
                        x1: left.pos.x,
                        y1: left.pos.y,
                        x2: right.pos.x,
                        y2: right.pos.y,
                        transform: Transform::identity(),
                        spread_method: SpreadMethod::Pad,
                        stops: vec![
                            stop(left.color, NormalizedF32::ZERO),
                            stop(right.color, NormalizedF32::ONE),
                        ],
                        anti_alias: true,
                    }
                    .into(),
                    ..Fill::default()
                }));
                surface.draw_path(&path);
            }
        }
        _ => {}
    }
}

fn rectangle(rect: Rect) -> Option<Path> {
    let pdf_rect = PdfRect::from_ltrb(rect.left(), rect.top(), rect.right(), rect.bottom())?;
    let mut path = PathBuilder::new();
    path.push_rect(pdf_rect);
    path.finish()
}

fn rgb_color(color: Color32) -> rgb::Color {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    rgb::Color::new(r, g, b)
}

fn opacity(color: Color32) -> NormalizedF32 {
    NormalizedF32::new(f32::from(color.a()) / 255.).unwrap_or(NormalizedF32::ONE)
}

fn fill(color: Color32) -> Option<Fill> {
    (color.a() != 0).then(|| Fill {
        paint: rgb_color(color).into(),
        opacity: opacity(color),
        ..Fill::default()
    })
}

fn draw_path(surface: &mut Surface<'_>, path: &Path, color: Color32, stroke: Stroke) {
    let has_stroke = stroke.width > 0. && stroke.color.a() != 0;
    if color.a() == 0 && !has_stroke {
        return;
    }
    surface.set_fill(fill(color));
    surface.set_stroke(has_stroke.then(|| PdfStroke {
        paint: rgb_color(stroke.color).into(),
        opacity: opacity(stroke.color),
        width: stroke.width,
        ..PdfStroke::default()
    }));
    surface.draw_path(path);
}

fn draw_line(surface: &mut Surface<'_>, start: Pos2, end: Pos2, stroke: Stroke) {
    if stroke.width <= 0. || stroke.color.a() == 0 || start == end {
        return;
    }
    let mut builder = PathBuilder::new();
    builder.move_to(start.x, start.y);
    builder.line_to(end.x, end.y);
    if let Some(path) = builder.finish() {
        draw_path(surface, &path, Color32::TRANSPARENT, stroke);
    }
}

fn draw_text(surface: &mut Surface<'_>, fonts: &mut FontSet, text: &TextShape) {
    if text.angle != 0. {
        let (sin, cos) = text.angle.sin_cos();
        let pos = text.pos;
        surface.push_transform(&Transform::from_row(
            cos,
            sin,
            -sin,
            cos,
            pos.x * (1. - cos) + pos.y * sin,
            pos.y * (1. - cos) - pos.x * sin,
        ));
    }
    let job = &text.galley.job;
    let mut chars = job.text.char_indices().peekable();
    let mut format = job.sections.first().map(|section| &section.format);
    let mut sections = job.sections.iter().peekable();
    for row in &text.galley.rows {
        let origin = text.pos + row.pos.to_vec2();
        let mut run: Option<TextRun<'_>> = None;
        for glyph in &row.glyphs {
            if chars
                .peek()
                .is_some_and(|&(_, character)| character != glyph.chr)
            {
                while chars.peek().is_some_and(|&(_, character)| {
                    character.is_whitespace() && character != glyph.chr
                }) {
                    chars.next();
                }
            }
            if chars
                .peek()
                .is_some_and(|&(_, character)| character == glyph.chr)
                && let Some((index, _)) = chars.next()
            {
                while sections
                    .peek()
                    .is_some_and(|section| section.byte_range.end <= index)
                {
                    sections.next();
                }
                format = sections.peek().map(|section| &section.format).or(format);
            }
            let Some(format) = format else { continue };
            let (font, glyph_id) = fonts.glyph(&format.font_id.family, glyph.chr);
            let pos = origin + glyph.pos.to_vec2();
            if run.as_ref().is_some_and(|run| {
                run.font != font || run.format != format || run.origin.y != pos.y
            }) && let Some(finished) = run.take()
            {
                finished.paint(surface, fonts, text);
            }
            let run = run.get_or_insert_with(|| TextRun {
                format,
                font,
                origin: pos,
                text: String::new(),
                glyphs: Vec::new(),
                advance: 0.,
                right: pos.x,
            });
            let start = run.text.len();
            run.text.push(glyph.chr);
            let size = format.font_id.size;
            run.glyphs.push(KrillaGlyph {
                glyph_id,
                text_range: start..run.text.len(),
                x_advance: glyph.advance_width / size,
                x_offset: (pos.x - run.origin.x - run.advance) / size,
                y_offset: 0.,
                y_advance: 0.,
                location: None,
            });
            run.advance += glyph.advance_width;
            run.right = pos.x + glyph.advance_width;
        }
        if let Some(run) = run {
            run.paint(surface, fonts, text);
        }
    }
    if text.angle != 0. {
        surface.pop();
    }
}

struct TextRun<'a> {
    font: usize,
    format: &'a egui::TextFormat,
    origin: Pos2,
    text: String,
    glyphs: Vec<KrillaGlyph>,
    advance: f32,
    right: f32,
}

impl TextRun<'_> {
    fn paint(self, surface: &mut Surface<'_>, fonts: &FontSet, text: &TextShape) {
        let resolve = |color| {
            if color == Color32::PLACEHOLDER {
                text.fallback_color
            } else {
                color
            }
        };
        let size = self.format.font_id.size;
        surface.set_fill(fill(
            text.override_text_color
                .unwrap_or_else(|| resolve(self.format.color)),
        ));
        surface.set_stroke(None);
        if self.format.italics {
            const SKEW: f32 = 0.21;
            surface.push_transform(&Transform::from_row(
                1.,
                0.,
                -SKEW,
                1.,
                SKEW * self.origin.y,
                0.,
            ));
        }
        surface.draw_glyphs(
            Point::from_xy(self.origin.x, self.origin.y),
            &self.glyphs,
            fonts.faces[self.font].font.clone(),
            &self.text,
            size,
            false,
        );
        if self.format.italics {
            surface.pop();
        }
        for (stroke, offset) in [
            (self.format.underline, size * 0.09),
            (self.format.strikethrough, -size * 0.28),
        ] {
            let y = self.origin.y + offset;
            draw_line(
                surface,
                Pos2::new(self.origin.x, y),
                Pos2::new(self.right, y),
                Stroke::new(stroke.width, resolve(stroke.color)),
            );
        }
    }
}
