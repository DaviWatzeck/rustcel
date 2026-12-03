use eframe::egui::{self, Color32, Rangef, Rect, Shape, Stroke, pos2};
use rustcel::book::{Book, GridPageEdge, GridRange, PageBreak, PageBreakDirection, PrintPreview};

pub(super) fn draw(
    ui: &egui::Ui,
    clip: Rect,
    breaks: (&[PageBreak], &[PageBreak]),
    show_manual: bool,
    rows: &[(i32, Rangef)],
    columns: &[(i32, Rangef)],
) {
    let painter = ui.painter_at(clip);
    for (records, geometry, horizontal) in [(breaks.0, rows, true), (breaks.1, columns, false)] {
        let (Some(&(first, _)), Some(&(last, _))) = (geometry.first(), geometry.last()) else {
            continue;
        };
        let start = records.partition_point(|entry| entry.before < first.max(2));
        for entry in records[start..]
            .iter()
            .take_while(|entry| entry.before <= last)
            .filter(|entry| show_manual || !entry.manual)
        {
            let Ok(index) = geometry.binary_search_by_key(&entry.before, |&(number, _)| number)
            else {
                continue;
            };
            let edge = geometry[index].1.min;
            let points = if horizontal {
                [pos2(clip.left(), edge), pos2(clip.right(), edge)]
            } else {
                [pos2(edge, clip.top()), pos2(edge, clip.bottom())]
            };
            let shade = if entry.manual {
                Color32::from_rgb(83, 104, 124)
            } else {
                Color32::from_gray(153)
            };
            painter.extend(Shape::dashed_line(
                &points,
                Stroke::new(1.25_f32, shade),
                4.0,
                3.0,
            ));
        }
    }
}

const CUT: Color32 = Color32::from_rgb(42, 105, 124);
const OUTSIDE: Color32 = Color32::from_rgba_premultiplied(26, 38, 41, 72);
type Geometry<'a> = &'a [(i32, Rangef)];

#[derive(Default)]
pub(super) struct View {
    layout: Option<PrintPreview>,
    attempted: Option<(u32, u64)>,
    drag: Option<Edge>,
}

#[derive(Clone, Copy)]
struct Edge {
    direction: PageBreakDirection,
    area: GridRange,
    before: i32,
    manual_at: Option<i32>,
    points: [egui::Pos2; 2],
}

pub(super) struct Pointer {
    pub position: Option<egui::Pos2>,
    pub press: Option<egui::Pos2>,
    pub down: bool,
    pub released: bool,
    pub can_edit: bool,
}

enum DropTarget {
    Cut(i32),
    Remove,
}

pub(super) struct Move {
    pub direction: PageBreakDirection,
    pub area: GridRange,
    pub before: i32,
    pub manual_at: Option<i32>,
    pub destination: Option<i32>,
}

impl View {
    pub(super) fn prepare(&mut self, book: &Book, sheet: u32, revision: u64) -> Option<String> {
        if !book.sheet_in_page_break_preview(sheet) {
            *self = Self::default();
            return None;
        }
        let key = (sheet, revision);
        if self.attempted == Some(key) {
            return None;
        }
        self.attempted = Some(key);
        self.drag = None;
        match book.print_preview(sheet) {
            Ok(layout) => {
                self.layout = Some(layout);
                None
            }
            Err(error) => {
                self.layout = None;
                Some(error)
            }
        }
    }

    pub(super) fn active(&self, sheet: u32) -> bool {
        self.layout
            .as_ref()
            .is_some_and(|layout| layout.sheet() == sheet)
    }

    pub(super) fn paint(
        &mut self,
        ui: &egui::Ui,
        clip: Rect,
        rows: Geometry<'_>,
        columns: Geometry<'_>,
        pointer: Pointer,
    ) -> (bool, Option<Move>) {
        let Some(layout) = &self.layout else {
            return (false, None);
        };
        let row_numbers: Vec<_> = rows.iter().map(|&(row, _)| row).collect();
        let column_numbers: Vec<_> = columns.iter().map(|&(column, _)| column).collect();
        let pages = layout.grid_pages(&row_numbers, &column_numbers);
        let painter = ui.painter_at(clip);
        let mut printed = Vec::with_capacity(pages.len());
        let mut borders = Vec::new();
        let mut edges = Vec::new();
        for page in pages {
            let area = page.body;
            let Some(y) = project(rows, area.top, area.bottom) else {
                continue;
            };
            let Some(x) = project(columns, area.left, area.right) else {
                continue;
            };
            let rect = Rect::from_x_y_ranges(x.pixels, y.pixels);
            printed.push(rect);
            let label_center = |axis: Geometry<'_>, first, last| {
                axis.binary_search_by_key(&(first + (last - first) / 2), |&(index, _)| index)
                    .ok()
                    .map(|index| (axis[index].1.min + axis[index].1.max) / 2.)
            };
            if rect.width() >= 80.
                && rect.height() >= 38.
                && let (Some(x), Some(y)) = (
                    label_center(columns, area.left, area.right),
                    label_center(rows, area.top, area.bottom),
                )
            {
                painter.text(
                    pos2(x, y),
                    egui::Align2::CENTER_CENTER,
                    format!("Página {}", page.number),
                    egui::FontId::proportional(23.),
                    Color32::from_black_alpha(88),
                );
            }
            for (direction, leading, trailing, before, edge, last, points, far) in [
                (
                    PageBreakDirection::Horizontal,
                    y.leading,
                    y.trailing,
                    area.top,
                    page.top,
                    page.last_row_page,
                    [rect.left_top(), rect.right_top()],
                    [rect.left_bottom(), rect.right_bottom()],
                ),
                (
                    PageBreakDirection::Vertical,
                    x.leading,
                    x.trailing,
                    area.left,
                    page.left,
                    page.last_column_page,
                    [rect.left_top(), rect.left_bottom()],
                    [rect.right_top(), rect.right_bottom()],
                ),
            ] {
                if leading {
                    borders.push((points, edge == GridPageEdge::Automatic));
                    if edge != GridPageEdge::Outline {
                        edges.push(Edge {
                            direction,
                            area: page.area,
                            before,
                            manual_at: match edge {
                                GridPageEdge::Manual { before } => Some(before),
                                _ => None,
                            },
                            points,
                        });
                    }
                }
                if trailing && last {
                    borders.push((far, false));
                }
            }
        }
        shade_outside(&painter, clip, rows, &printed);
        for (points, dashed) in borders {
            let stroke = Stroke::new(if dashed { 1.4_f32 } else { 2. }, CUT);
            if dashed {
                painter.extend(Shape::dashed_line(&points, stroke, 5., 4.));
            } else {
                painter.line_segment(points, stroke);
            }
        }

        let hover = |pos| hit_test(&edges, clip, pos);
        let can_move = pointer.can_edit
            && layout.settings.scale.mode != rustcel::book::PrintScaleMode::FitPages;
        if can_move && let Some(edge) = pointer.press.and_then(hover) {
            self.drag = Some(edge);
        }
        let hovered = can_move.then(|| pointer.position.and_then(hover)).flatten();
        if let Some(edge) = self.drag.or(hovered) {
            ui.ctx().set_cursor_icon(match edge.direction {
                PageBreakDirection::Horizontal => egui::CursorIcon::ResizeVertical,
                PageBreakDirection::Vertical => egui::CursorIcon::ResizeHorizontal,
            });
        }
        let consumed = self.drag.is_some();
        let destination = self.drag.and_then(|edge| {
            let pos = pointer.position?;
            if pos.x < clip.left() || pos.y < clip.top() {
                return edge.manual_at.map(|_| DropTarget::Remove);
            }
            if !clip.contains(pos) {
                return None;
            }
            let (axis, value, across, first, last) = match edge.direction {
                PageBreakDirection::Horizontal => {
                    (rows, pos.y, pos.x, edge.area.top, edge.area.bottom)
                }
                PageBreakDirection::Vertical => {
                    (columns, pos.x, pos.y, edge.area.left, edge.area.right)
                }
            };
            let other = match edge.direction {
                PageBreakDirection::Horizontal => columns,
                PageBreakDirection::Vertical => rows,
            };
            let (other_first, other_last) = match edge.direction {
                PageBreakDirection::Horizontal => (edge.area.left, edge.area.right),
                PageBreakDirection::Vertical => (edge.area.top, edge.area.bottom),
            };
            let cross_span = project(other, other_first, other_last)?.pixels;
            if !cross_span.contains(across) {
                return None;
            }
            let (index, position) = snap(axis, value, first, last)?;
            let stroke = Stroke::new(2_f32, CUT);
            match edge.direction {
                PageBreakDirection::Horizontal => painter.hline(cross_span, position, stroke),
                PageBreakDirection::Vertical => painter.vline(position, cross_span, stroke),
            };
            Some(DropTarget::Cut(index))
        });
        if !pointer.down {
            let edge = self.drag.take();
            if can_move
                && pointer.released
                && let (Some(edge), Some(destination)) = (edge, destination)
            {
                return (
                    true,
                    Some(Move {
                        direction: edge.direction,
                        area: edge.area,
                        before: edge.before,
                        manual_at: edge.manual_at,
                        destination: match destination {
                            DropTarget::Cut(index) => Some(index),
                            DropTarget::Remove => None,
                        },
                    }),
                );
            }
        }
        (consumed, None)
    }
}

struct Projection {
    pixels: Rangef,
    leading: bool,
    trailing: bool,
}

fn project(axis: Geometry<'_>, first: i32, last: i32) -> Option<Projection> {
    let start = axis.partition_point(|&(index, _)| index < first);
    let end = axis.partition_point(|&(index, _)| index <= last);
    let visible = axis.get(start..end)?;
    let &(first_visible, first_bounds) = visible.first()?;
    let &(last_visible, last_bounds) = visible.last()?;
    Some(Projection {
        pixels: Rangef::new(first_bounds.min, last_bounds.max),
        leading: first_visible == first,
        trailing: last_visible == last,
    })
}

fn snap(axis: Geometry<'_>, value: f32, first: i32, last: i32) -> Option<(i32, f32)> {
    // A cut belongs to the nearest boundary, including the outer boundary where
    // the drop is a no-op. Do not pull a drop in the unprinted region into the area.
    let span = project(axis, first, last)?;
    if !span.pixels.contains(value) {
        return None;
    }
    let &(index, bounds) = axis
        .iter()
        .min_by(|a, b| (a.1.min - value).abs().total_cmp(&(b.1.min - value).abs()))?;
    let distance = (bounds.min - value).abs();
    let after = span.trailing && span.pixels.max - value < distance;
    (!after && first < index && index <= last).then_some((index, bounds.min))
}

fn hit_test(edges: &[Edge], clip: Rect, pos: egui::Pos2) -> Option<Edge> {
    if !clip.contains(pos) {
        return None;
    }
    let distance = |edge: &Edge| {
        let [start, end] = edge.points;
        match edge.direction {
            PageBreakDirection::Horizontal if (start.x..=end.x).contains(&pos.x) => {
                (start.y - pos.y).abs()
            }
            PageBreakDirection::Vertical if (start.y..=end.y).contains(&pos.y) => {
                (start.x - pos.x).abs()
            }
            _ => f32::INFINITY,
        }
    };
    edges
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .filter(|edge| distance(edge) <= 4.)
        .copied()
}

fn shade_outside(painter: &egui::Painter, clip: Rect, rows: Geometry<'_>, printed: &[Rect]) {
    if printed.is_empty() {
        painter.rect_filled(clip, 0., OUTSIDE);
        return;
    }
    let mut intervals = Vec::new();
    for &(_, row) in rows {
        let y = Rangef::new(row.min.max(clip.top()), row.max.min(clip.bottom()));
        if y.min >= y.max {
            continue;
        }
        intervals.clear();
        intervals.extend(printed.iter().filter_map(|area| {
            (area.top() < y.max && area.bottom() > y.min).then_some(area.x_range())
        }));
        intervals.sort_unstable_by(|a, b| a.min.total_cmp(&b.min));
        let mut x = clip.left();
        for interval in &intervals {
            if x < interval.min {
                painter.rect_filled(Rect::from_x_y_ranges(x..=interval.min, y), 0., OUTSIDE);
            }
            x = x.max(interval.max);
        }
        if x < clip.right() {
            painter.rect_filled(Rect::from_x_y_ranges(x..=clip.right(), y), 0., OUTSIDE);
        }
    }
}
