use eframe::egui::{self, Color32, Rangef, Rect, Shape, Stroke, pos2};
use rustcel::book::PageBreak;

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
