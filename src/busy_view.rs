use eframe::egui::{self, LayerId, Pos2, Rect, Ui, epaint::ClippedShape};

/// Paint commands for the last visible portion of one panel. Contains no workbook
/// data outside that viewport and never needs access to the worker's model.
#[derive(Default)]
pub(super) struct PanelView {
    origin: Option<Pos2>,
    height: f32,
    shapes: Vec<ClippedShape>,
}

pub(super) struct Capture {
    layer: LayerId,
    start: usize,
    origin: Pos2,
}

impl Capture {
    pub(super) fn begin(ui: &Ui) -> Self {
        let layer = ui.layer_id();
        let start = ui.ctx().graphics(|graphics| {
            graphics
                .get(layer)
                .map_or(0, |list| list.all_entries().len())
        });
        Self {
            layer,
            start,
            origin: ui.cursor().min,
        }
    }

    pub(super) fn finish(self, ui: &Ui, view: &mut PanelView) {
        view.origin = Some(self.origin);
        view.height = (ui.min_rect().bottom() - self.origin.y).max(0.);
        view.shapes.clear();
        ui.ctx().graphics(|graphics| {
            if let Some(list) = graphics.get(self.layer) {
                let clip = ui.clip_rect();
                view.shapes.extend(
                    list.all_entries()
                        .skip(self.start)
                        .filter(|shape| shape.clip_rect.intersects(clip))
                        .cloned(),
                );
            }
        });
    }
}

impl PanelView {
    pub(super) fn available(&self) -> bool {
        self.origin.is_some() && !self.shapes.is_empty()
    }

    pub(super) fn paint(&self, ui: &mut Ui, reserve_height: bool) -> bool {
        let Some(origin) = self.origin.filter(|_| !self.shapes.is_empty()) else {
            return false;
        };
        let delta = ui.cursor().min - origin;
        if reserve_height {
            ui.set_min_height(self.height);
        }
        let bounds = ui.clip_rect().intersect(ui.max_rect());
        ui.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(ui.layer_id());
            for item in &self.shapes {
                let clip = item.clip_rect.translate(delta).intersect(bounds);
                if clip.is_positive() {
                    let mut shape = item.shape.clone();
                    if delta != egui::Vec2::ZERO {
                        shape.translate(delta);
                    }
                    list.add(clip, shape);
                }
            }
        });
        true
    }
}
