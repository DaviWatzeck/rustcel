use eframe::egui::{self, Rect};
use ironcalc::base::types::MergedCell;
use std::{collections::HashMap, ops::Range};

pub(crate) struct MergeFragment {
    pub merge: MergedCell,
    pub rect: Rect,
    pub show_value: bool,
    first_slot: (usize, i32),
}

#[derive(Default)]
pub(crate) struct VisibleMerges {
    slots: HashMap<(usize, i32), usize>,
    fragments: Vec<MergeFragment>,
}

impl VisibleMerges {
    pub(crate) fn new(
        merges: &[MergedCell],
        columns: &[(i32, egui::Rangef)],
        rows: Range<usize>,
        frozen: (usize, i32),
        row_index: impl Fn(i32) -> usize,
        row_top: impl Fn(usize) -> f32,
    ) -> Self {
        let mut visible = Self::default();
        if rows.is_empty() || columns.is_empty() || merges.is_empty() {
            return visible;
        }
        let (frozen_rows, frozen_columns) = frozen;
        let frozen_pane = rows.start < frozen_rows;
        let col_break = columns.partition_point(|&(col, _)| col <= frozen_columns);
        for &merge in merges {
            let top = row_index(merge.row);
            let bottom = row_index(merge.last_row() + 1);
            let drawn_top = top.max(rows.start);
            let drawn_bottom = bottom.min(rows.end);
            if drawn_top >= drawn_bottom {
                continue;
            }
            let left = columns.partition_point(|&(col, _)| col < merge.column);
            let right = columns.partition_point(|&(col, _)| col <= merge.last_column());
            let y = if frozen_pane {
                row_top(top)..=row_top(bottom.min(frozen_rows))
            } else {
                row_top(top.max(frozen_rows))..=row_top(bottom)
            };
            for (start, end) in [(left, right.min(col_break)), (left.max(col_break), right)] {
                if start >= end {
                    continue;
                }
                let rect =
                    Rect::from_x_y_ranges(columns[start].1.min..=columns[end - 1].1.max, y.clone());
                let fragment = visible.fragments.len();
                visible.fragments.push(MergeFragment {
                    merge,
                    rect,
                    show_value: start == left && (top < frozen_rows) == frozen_pane,
                    first_slot: (drawn_top, columns[start].0),
                });
                for row in drawn_top..drawn_bottom {
                    for &(col, _) in &columns[start..end] {
                        visible.slots.insert((row, col), fragment);
                    }
                }
            }
        }
        visible
    }

    pub(crate) fn at(&self, row: usize, col: i32) -> Option<(&MergeFragment, bool)> {
        let slot = (row, col);
        let fragment = &self.fragments[*self.slots.get(&slot)?];
        Some((fragment, fragment.first_slot == slot))
    }
}
