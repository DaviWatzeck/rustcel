use super::{App, Finished, go_to, number_to_column};
use eframe::egui::{self, Color32, Pos2, Rangef, Rect, Sense, Stroke, Vec2};
use ironcalc::base::types::SheetState;
use rustcel::book::{AuditArea, AuditDirection, AuditEdge, AuditStep, FormulaAudit, SearchAddress};
use std::collections::BTreeSet;

const TRACE_BLUE: Color32 = Color32::from_rgb(42, 100, 173);
const TRACE_RED: Color32 = Color32::from_rgb(186, 50, 49);
const TRACE_REMOTE: Color32 = Color32::from_rgb(66, 72, 80);

#[derive(Default)]
pub(super) struct AuditView {
    revision: u64,
    traces: Vec<FormulaAudit>,
    show_links: bool,
}

impl AuditView {
    pub(super) fn sync(&mut self, revision: u64) {
        if self.revision != revision {
            self.traces.clear();
            self.show_links = false;
            self.revision = revision;
        }
    }

    pub(super) fn visible_at(&self, revision: u64) -> bool {
        self.revision == revision && !self.traces.is_empty()
    }

    fn edges(&self) -> impl Iterator<Item = &AuditEdge> {
        self.traces
            .iter()
            .flat_map(|trace| trace.levels().iter().flatten())
    }

    pub(super) fn remove(&mut self, direction: Option<AuditDirection>) {
        if let Some(direction) = direction {
            if let Some(index) = self
                .traces
                .iter()
                .rposition(|trace| trace.direction == direction)
            {
                self.traces[index].remove_level();
                if self.traces[index].levels().is_empty() {
                    self.traces.remove(index);
                }
            }
        } else {
            self.traces.clear();
        }
        self.show_links &= !self.traces.is_empty();
    }

    pub(super) fn open_links(&mut self) {
        self.show_links = true;
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        sheet: u32,
        clip: Rect,
        rows: &[(i32, Rangef)],
        columns: &[(i32, Rangef)],
    ) {
        let clip = clip.intersect(ui.clip_rect());
        if clip.width() < 16. || clip.height() < 16. || rows.is_empty() || columns.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(clip);
        let mut remote = BTreeSet::new();
        let mut drawn = BTreeSet::new();
        for &edge in self.edges() {
            if !drawn.insert(edge) {
                continue;
            }
            let before = edge.precedent;
            let after = AuditArea::from(edge.dependent);
            let color = if edge.error { TRACE_RED } else { TRACE_BLUE };
            if before.sheet == sheet && after.sheet == sheet {
                let tail = bounds(before, rows, columns, clip);
                let head = bounds(after, rows, columns, clip);
                if let Some(range) = tail.filter(|_| {
                    before.range.top != before.range.bottom
                        || before.range.left != before.range.right
                }) {
                    painter.rect_stroke(
                        range.shrink(1.),
                        1.,
                        Stroke::new(1.2, color),
                        egui::StrokeKind::Inside,
                    );
                }
                if tail.is_none() && head.is_none() {
                    continue;
                }
                let end = endpoint(head, after, rows, columns, clip);
                let start = endpoint(tail, before, rows, columns, clip);
                if start.distance(end) < 3. {
                    let corner = start + Vec2::new(8., -6.);
                    painter.line_segment([start, corner], Stroke::new(1.5, color));
                    arrow(&painter, corner, end, color, false);
                } else {
                    arrow(&painter, start, end, color, false);
                }
            } else if before.sheet == sheet {
                remote.insert((before, false, edge.error));
            } else if after.sheet == sheet {
                remote.insert((after, true, edge.error));
            }
        }
        let mut clicked = false;
        for (local, incoming, error) in remote {
            let Some(cell) = bounds(local, rows, columns, clip) else {
                continue;
            };
            let anchor = marker_point(cell);
            let xy = anchor + Vec2::new(if incoming { -25. } else { 25. }, -8.);
            let xy = xy.clamp(clip.min + Vec2::splat(7.), clip.max - Vec2::splat(7.));
            let icon = Rect::from_center_size(xy, Vec2::new(14., 12.));
            let (source, target) = if incoming { (xy, anchor) } else { (anchor, xy) };
            arrow(
                &painter,
                source,
                target,
                if error { TRACE_RED } else { TRACE_REMOTE },
                true,
            );
            painter.rect_filled(icon, 2., Color32::WHITE);
            painter.rect_stroke(
                icon,
                2.,
                Stroke::new(1., TRACE_REMOTE),
                egui::StrokeKind::Inside,
            );
            painter.hline(
                icon.left() + 2. ..=icon.right() - 2.,
                icon.top() + 3.5,
                Stroke::new(1., TRACE_REMOTE),
            );
            painter.vline(
                icon.left() + 5.5,
                icon.top() + 3.5..=icon.bottom() - 2.,
                Stroke::new(1., TRACE_REMOTE),
            );
            clicked |= ui
                .interact(
                    icon,
                    ui.id().with((
                        "audit_sheet_link",
                        local.range.top,
                        local.range.left,
                        incoming,
                    )),
                    Sense::click(),
                )
                .on_hover_text("Ir para uma referência em outra aba")
                .clicked();
        }
        self.show_links |= clicked;
    }
}

fn bounds(
    area: AuditArea,
    rows: &[(i32, Rangef)],
    columns: &[(i32, Rangef)],
    clip: Rect,
) -> Option<Rect> {
    let r = area.range;
    let x = axis_bounds(columns, r.left, r.right)?;
    let y = axis_bounds(rows, r.top, r.bottom)?;
    let rect = Rect::from_x_y_ranges(x, y).intersect(clip);
    (rect.width() > 0. && rect.height() > 0.).then_some(rect)
}

fn axis_bounds(values: &[(i32, Rangef)], first: i32, last: i32) -> Option<Rangef> {
    let start = values.partition_point(|(index, _)| *index < first);
    let end = values.partition_point(|(index, _)| *index <= last);
    (start < end).then(|| Rangef::new(values[start].1.min, values[end - 1].1.max))
}

fn marker_point(rect: Rect) -> Pos2 {
    Pos2::new(rect.left() + rect.width().min(22.) * 0.55, rect.center().y)
}

fn endpoint(
    visible: Option<Rect>,
    area: AuditArea,
    rows: &[(i32, Rangef)],
    columns: &[(i32, Rangef)],
    clip: Rect,
) -> Pos2 {
    let projection = |values: &[(i32, Rangef)], first, last| {
        if let Some(range) = axis_bounds(values, first, last) {
            return range.center();
        }
        let after = values.partition_point(|(index, _)| *index < first);
        values
            .get(after)
            .map_or_else(|| values.last().unwrap().1.max, |(_, span)| span.min)
    };
    let r = area.range;
    visible
        .map_or_else(
            || {
                Pos2::new(
                    projection(columns, r.left, r.right),
                    projection(rows, r.top, r.bottom),
                )
            },
            marker_point,
        )
        .clamp(clip.min + Vec2::splat(3.), clip.max - Vec2::splat(3.))
}

fn arrow(painter: &egui::Painter, start: Pos2, end: Pos2, color: Color32, dashed: bool) {
    let stroke = Stroke::new(1.55, color);
    let delta = end - start;
    if delta.length() < 2. {
        return;
    }
    let along = delta.normalized();
    let across = Vec2::new(-along.y, along.x);
    if dashed {
        let mut offset = 0.;
        while offset < delta.length() {
            painter.line_segment(
                [
                    start + along * offset,
                    start + along * (offset + 3.).min(delta.length()),
                ],
                stroke,
            );
            offset += 5.;
        }
    } else {
        painter.line_segment([start, end], stroke);
        painter.circle_filled(start, 2.25, color);
    }
    painter.add(egui::Shape::convex_polygon(
        vec![
            end,
            end - along * 6.5 + across * 3.25,
            end - along * 6.5 - across * 3.25,
        ],
        color,
        Stroke::NONE,
    ));
}

impl App {
    pub(super) fn trace_formula(&mut self, ctx: &egui::Context, direction: AuditDirection) {
        let Some(book) = self.model.take() else {
            return;
        };
        let (row, column) = self.active;
        let root = SearchAddress {
            sheet: self.sheet,
            row,
            column,
        };
        self.formula_audit.sync(self.history.current);
        let traces = &mut self.formula_audit.traces;
        let mut trace = traces
            .iter()
            .position(|trace| trace.root == root && trace.direction == direction)
            .map_or_else(
                || FormulaAudit::new(root, direction),
                |index| traces.remove(index),
            );
        self.start(
            ctx.clone(),
            "Rastreando relações entre fórmulas…",
            move || {
                let step = trace.advance(&book);
                Finished::FormulaAudited(book, trace, step)
            },
        );
    }

    pub(super) fn finish_formula_audit(&mut self, trace: FormulaAudit, step: AuditStep) {
        let target = match trace.direction {
            AuditDirection::Precedents => "precedentes",
            AuditDirection::Dependents => "dependentes",
        };
        self.status = if step.added == 0 {
            format!("Nenhum novo vínculo de {target} encontrado")
        } else {
            format!(
                "{} vínculos de {target} · Nível {}",
                step.added,
                trace.levels().len()
            )
        };
        if step.incomplete {
            self.status
                .push_str(" · Alguns endereços dependem do cálculo");
        }
        if step.capped {
            self.status.push_str(" · Limite de 512 vínculos por nível");
        }
        if !trace.levels().is_empty() {
            self.formula_audit.traces.push(trace);
        }
    }

    pub(super) fn show_formula_audit(&mut self, ctx: &egui::Context) {
        if !self.formula_audit.show_links || !self.formula_audit.visible_at(self.history.current) {
            return;
        }
        let Some(book) = &self.model else {
            return;
        };
        let areas: BTreeSet<_> = self
            .formula_audit
            .edges()
            .flat_map(|edge| [edge.precedent, edge.dependent.into()])
            .collect();
        let mut go_to = None;
        egui::Window::new("Referências rastreadas")
            .id(egui::Id::new("formula_audit_links"))
            .default_width(370.)
            .open(&mut self.formula_audit.show_links)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(280.)
                    .show(ui, |ui| {
                        for area in areas {
                            let Ok(sheet) = book.workbook.worksheet(area.sheet) else {
                                continue;
                            };
                            let range = area.range;
                            let a =
                                format!("{}{}", number_to_column(range.left).unwrap(), range.top);
                            let address = if range.top == range.bottom && range.left == range.right
                            {
                                a
                            } else {
                                format!(
                                    "{a}:{}{}",
                                    number_to_column(range.right).unwrap(),
                                    range.bottom
                                )
                            };
                            let label = format!("{}!{address}", sheet.name);
                            if ui
                                .add_enabled(
                                    sheet.state == SheetState::Visible,
                                    egui::Button::new(label),
                                )
                                .on_disabled_hover_text("Reexiba esta aba para abrir a referência.")
                                .clicked()
                            {
                                go_to = Some(go_to::Target {
                                    sheet: area.sheet,
                                    range,
                                });
                            }
                        }
                    });
            });
        if let Some(target) = go_to {
            if let Err(error) = self.go_to_target(target) {
                self.status = error;
            } else {
                self.formula_audit.show_links = false;
            }
        }
    }
}
