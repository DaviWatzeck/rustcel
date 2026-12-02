use super::resolve_color;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use ironcalc::base::{
    cf_types::{CfDataBar, ExtendedStyle, Icon},
    types::Theme,
};

pub(super) fn draw(
    style: &ExtendedStyle,
    theme: &Theme,
    painter: &Painter,
    rect: Rect,
) -> (f32, bool) {
    let mut show_value = true;
    if let Some(bar) = &style.data_bar {
        draw_bar(bar, theme, painter, rect);
        show_value &= bar.show_value;
    }
    if let Some(rating) = &style.rating {
        show_value &= rating.show_value;
        let color = resolve_color(&rating.color, theme, Color32::DARK_GRAY);
        let space = draw_icons(
            painter,
            rect,
            &rating.icon,
            rating.max,
            rating.count,
            color,
            show_value,
        );
        return (space, show_value);
    }
    if let Some(icon) = &style.icon {
        show_value &= icon.show_value;
        let color = resolve_color(&icon.color, theme, Color32::DARK_GRAY);
        let space = draw_icons(painter, rect, &icon.icon, 1, 1, color, show_value);
        return (space, show_value);
    }
    (0., show_value)
}

fn draw_bar(bar: &CfDataBar, theme: &Theme, painter: &Painter, rect: Rect) {
    let area = rect.shrink2(vec2(2., 3.));
    if !area.is_positive() || !bar.value.is_finite() || !bar.axis_position.is_finite() {
        return;
    }
    let axis = area.left() + area.width() * bar.axis_position.clamp(0., 1.) as f32;
    let end = area.left() + area.width() * bar.value.clamp(0., 1.) as f32;
    let positive = end >= axis;
    let fill = Rect::from_min_max(
        pos2(axis.min(end), area.top()),
        pos2(axis.max(end), area.bottom()),
    );
    let color = if positive {
        resolve_color(&bar.positive_color, theme, Color32::from_rgb(55, 126, 195))
    } else {
        resolve_color(&bar.negative_color, theme, Color32::from_rgb(202, 68, 72))
    };
    if fill.is_positive() {
        if bar.is_gradient {
            let edge = color.gamma_multiply(0.28);
            let (left, right) = if positive {
                (color, edge)
            } else {
                (edge, color)
            };
            let mut mesh = egui::Mesh::default();
            for (point, color) in [
                (fill.left_top(), left),
                (fill.right_top(), right),
                (fill.right_bottom(), right),
                (fill.left_bottom(), left),
            ] {
                mesh.colored_vertex(point, color);
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(Shape::mesh(mesh));
        } else {
            painter.rect_filled(fill, 0., color);
        }
    }
    if axis > area.left() && axis < area.right() {
        painter.line_segment(
            [pos2(axis, area.top()), pos2(axis, area.bottom())],
            Stroke::new(1_f32, Color32::from_gray(125)),
        );
    }
}

fn draw_icons(
    painter: &Painter,
    rect: Rect,
    icon: &Icon,
    count: u32,
    filled: u32,
    color: Color32,
    show_value: bool,
) -> f32 {
    if count == 0 {
        return 0.;
    }
    let available = (rect.width() - 8.).max(0.) * if show_value { 0.6 } else { 1. };
    let step = (available / count as f32).min(15.);
    let size = (step - 2.).min(rect.height() - 6.);
    if size < 3. {
        return 0.;
    }
    for index in 0..count {
        let center = pos2(
            rect.left() + 4. + step * (index as f32 + 0.5),
            rect.center().y,
        );
        let color = if index < filled {
            color
        } else {
            Color32::from_gray(185)
        };
        draw_icon(painter, icon, center, size, color);
    }
    step * count as f32 + 2.
}

pub(crate) fn draw_icon(painter: &Painter, icon: &Icon, center: Pos2, size: f32, color: Color32) {
    let icon = match icon {
        Icon::Excel(icon) => {
            let Some(symbol) = icon.symbol() else { return };
            symbol
        }
        icon => icon,
    };
    let radius = size * 0.5;
    let p = |x, y| center + vec2(x, y) * radius;
    let stroke = Stroke::new((size / 7.).max(1.), color);
    let shape = |points: &[(f32, f32)]| {
        Shape::convex_polygon(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            color,
            Stroke::NONE,
        )
    };
    let arrow = match icon {
        Icon::ArrowUp => Some(vec2(0., -1.)),
        Icon::ArrowDown => Some(vec2(0., 1.)),
        Icon::ArrowRight => Some(vec2(1., 0.)),
        Icon::ArrowAngleUp => Some(vec2(1., -1.).normalized()),
        Icon::ArrowAngleDown => Some(vec2(1., 1.).normalized()),
        _ => None,
    };
    if let Some(direction) = arrow {
        let normal = vec2(-direction.y, direction.x);
        let tip = center + direction * radius;
        let base = center + direction * (radius * 0.06);
        painter.line_segment([center - direction * (radius * 0.85), base], stroke);
        painter.add(Shape::convex_polygon(
            vec![
                tip,
                base + normal * (radius * 0.73),
                base - normal * (radius * 0.73),
            ],
            color,
            Stroke::NONE,
        ));
        return;
    }
    match icon {
        Icon::Circle => {
            painter.circle_filled(center, radius * 0.86, color);
        }
        Icon::TriangleUp
        | Icon::TriangleUpFilled
        | Icon::TriangleDown
        | Icon::TriangleDownFilled => {
            let up = matches!(icon, Icon::TriangleUp | Icon::TriangleUpFilled);
            let sign = if up { -1. } else { 1. };
            let points = vec![p(0., sign), p(0.9, -sign * 0.72), p(-0.9, -sign * 0.72)];
            if matches!(icon, Icon::TriangleUpFilled | Icon::TriangleDownFilled) {
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            } else {
                painter.add(Shape::closed_line(points, stroke));
            }
        }
        Icon::FlatRectangle => {
            painter.rect_filled(Rect::from_min_max(p(-1., -0.30), p(1., 0.30)), 0., color);
        }
        Icon::Rhombus => {
            painter.add(shape(&[(0., -1.), (1., 0.), (0., 1.), (-1., 0.)]));
        }
        Icon::Flag => {
            painter.line_segment([p(-0.65, -0.9), p(-0.65, 0.9)], stroke);
            painter.add(shape(&[(-0.60, -0.9), (0.88, -0.50), (-0.60, 0.)]));
        }
        Icon::Check => {
            painter.line_segment([p(-0.78, 0.0), p(-0.20, 0.6)], stroke);
            painter.line_segment([p(-0.20, 0.6), p(0.83, -0.71)], stroke);
        }
        Icon::Cross => {
            painter.line_segment([p(-0.7, -0.7), p(0.7, 0.7)], stroke);
            painter.line_segment([p(-0.7, 0.7), p(0.7, -0.7)], stroke);
        }
        Icon::Exclamation => {
            painter.line_segment([p(0., -0.9), p(0., 0.25)], stroke);
            painter.circle_filled(p(0., 0.72), stroke.width * 0.52, color);
        }
        Icon::Heart => {
            painter.circle_filled(p(-0.36, -0.30), radius * 0.49, color);
            painter.circle_filled(p(0.36, -0.30), radius * 0.49, color);
            painter.add(shape(&[(-0.79, -0.06), (0.79, -0.06), (0., 0.91)]));
        }
        Icon::Excel(_) => unreachable!(),
        Icon::ThumbsUp | Icon::ThumbsDown => {
            let sign = if matches!(icon, Icon::ThumbsUp) {
                1.
            } else {
                -1.
            };
            let points = [
                (-0.45, -0.15),
                (-0.06, -0.91),
                (0.28, -0.89),
                (0.28, -0.10),
                (0.89, -0.10),
                (0.76, 0.64),
                (-0.45, 0.64),
            ];
            let mut mesh = egui::Mesh::default();
            for (x, y) in points {
                mesh.colored_vertex(p(x, y * sign), color);
            }
            for [a, b, c] in [[0, 1, 2], [0, 2, 3], [0, 3, 6], [3, 4, 5], [3, 5, 6]] {
                mesh.add_triangle(a, b, c);
            }
            painter.add(Shape::mesh(mesh));
            painter.rect_filled(
                Rect::from_two_pos(p(-0.93, -0.15 * sign), p(-0.62, 0.64 * sign)),
                0.,
                color,
            );
        }
        Icon::Star => {
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(center, color);
            for i in 0..10 {
                let angle = i as f32 * std::f32::consts::TAU / 10. - std::f32::consts::FRAC_PI_2;
                let level = if i % 2 == 0 { 1. } else { 0.43 };
                mesh.colored_vertex(p(angle.cos() * level, angle.sin() * level), color);
                mesh.add_triangle(0, i + 1, ((i + 1) % 10) + 1);
            }
            painter.add(Shape::mesh(mesh));
        }
        _ => {}
    }
}
