use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, pos2, vec2};

pub(super) const SHELL: Color32 = Color32::from_rgb(240, 107, 39);
const SHADE: Color32 = Color32::from_rgb(179, 59, 16);
const EYE: Color32 = Color32::from_rgb(54, 30, 21);

#[derive(Clone, Copy)]
pub(super) struct Corner {
    pub point: Pos2,
    pub clip: Rect,
}

impl Corner {
    pub fn paint(self, painter: &Painter, lower_right: bool, pinching: bool) {
        if !self.clip.expand(0.5).contains(self.point)
            || self.clip.width() < 26.
            || self.clip.height() < 18.
        {
            return;
        }
        let offset = if lower_right {
            vec2(10., 6.)
        } else {
            vec2(13., -5.)
        };
        let safe = self.clip.shrink2(vec2(13., 9.));
        let center = (self.point + offset).clamp(safe.min, safe.max);
        let grip = if pinching { 1. } else { 0. };
        paint_crab(&painter.with_clip_rect(self.clip), center, grip);
    }
}

fn paint_crab(painter: &Painter, at: Pos2, grip: f32) {
    let p = |x, y| at + vec2(x, y);
    for side in [-1., 1.] {
        for i in [0., 1., 2.] {
            painter.line_segment(
                [
                    p(side * (4. - i), 1. + i),
                    p(side * (8. - i * 1.8), 3.5 + i * 1.1),
                ],
                Stroke::new(1.3_f32, SHADE),
            );
        }
        let claw = p(side * (9. - grip), -2. - grip);
        painter.line_segment([p(side * 4., 0.), claw], Stroke::new(2_f32, SHADE));
        claws(painter, claw, side, grip, 1.);
    }
    for x in [-4.5, -1.5, 1.5, 4.5] {
        painter.add(egui::Shape::convex_polygon(
            vec![p(x - 1.4, -2.), p(x, -5.8), p(x + 1.4, -2.)],
            SHADE,
            Stroke::NONE,
        ));
    }
    let body = Rect::from_center_size(at, vec2(13., 9.));
    painter.rect_filled(body, 4, SHADE);
    painter.rect_filled(body.shrink(0.65), 4, SHELL);
    for x in [-2., 2.] {
        painter.circle_filled(p(x, -0.9), 1.35, EYE);
        painter.circle_filled(p(x - 0.3, -1.3), 0.45, Color32::WHITE);
    }
    painter.line_segment([p(-0.7, 2.), p(0.7, 2.)], Stroke::new(0.9_f32, EYE));
}

fn claws(painter: &Painter, base: Pos2, side: f32, grip: f32, scale: f32) {
    let p = |x, y| base + vec2(side * x, y) * scale;
    let upper_tip = p(0.35 * grip, -4.8 + 2.4 * grip);
    let lower_tip = p(1.1 * grip, -0.8 - 0.8 * grip);
    for (tip, bend) in [(upper_tip, p(3.4, -4.6)), (lower_tip, p(3., -1.4))] {
        painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
            [base, bend, tip],
            false,
            Color32::TRANSPARENT,
            Stroke::new(1.9 * scale, SHADE),
        ));
        painter.circle_filled(tip, 0.9 * scale, SHADE);
    }
    painter.circle_filled(base, 2.1 * scale, SHADE);
    painter.circle_filled(p(0.25, -0.45), 1.55 * scale, SHELL);
}

/// Keep the actual icon visible and animate the pincers from its crab's shoulders.
pub(super) fn dance(painter: &Painter, icon: Rect, phase: f32) {
    let project = |x, y| icon.min + vec2(x, y) * (icon.width() / 256.);
    let scale = icon.width() / 88.;
    for (side, root_x) in [(-1., 31.), (1., 81.)] {
        let root = project(root_x, 122.);
        let wave = (phase.sin() * side + 1.) * 0.5;
        let base = project(root_x + side * (12. + wave * 7.), 118. - wave * 14.);
        painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
            [root, pos2(base.x, root.y + 2. * scale), base],
            false,
            Color32::TRANSPARENT,
            Stroke::new(3.1 * scale, SHADE),
        ));
        claws(painter, base, side, 0.8 * (1. - wave), scale * 1.5);
    }
}
