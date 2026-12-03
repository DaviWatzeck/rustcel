use bitcode::{Decode, Encode};

pub const MAX_OUTLINE_DEPTH: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct OutlineGroup {
    pub first: i32,
    pub last: i32,
    pub depth: u8,
    pub collapsed: bool,
}

impl OutlineGroup {
    pub fn summary(self, after: bool) -> i32 {
        if after {
            self.last + 1
        } else {
            self.first - 1
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct AxisOutline {
    groups: Vec<OutlineGroup>,
    hidden: Vec<(i32, i32)>,
}

impl AxisOutline {
    pub fn groups(&self) -> &[OutlineGroup] {
        &self.groups
    }

    pub fn hidden_spans(&self) -> &[(i32, i32)] {
        &self.hidden
    }

    pub fn hides(&self, index: i32) -> bool {
        self.hidden
            .get(self.hidden.partition_point(|&(_, end)| end < index))
            .is_some_and(|&(start, _)| start <= index)
    }

    pub fn group_near(&self, index: i32, depth: u8, after: bool) -> Option<OutlineGroup> {
        let groups = &self.groups[self.groups.partition_point(|g| g.depth < depth)
            ..self.groups.partition_point(|g| g.depth <= depth)];
        let offset = i32::from(after);
        groups
            .get(groups.partition_point(|g| g.last + offset < index))
            .copied()
            .filter(|g| g.first - i32::from(!after) <= index)
    }

    pub fn level_at(&self, index: i32) -> u8 {
        for depth in (1..=self.max_depth()).rev() {
            let groups = &self.groups[self.groups.partition_point(|g| g.depth < depth)
                ..self.groups.partition_point(|g| g.depth <= depth)];
            if groups
                .get(groups.partition_point(|g| g.last < index))
                .is_some_and(|g| g.first <= index)
            {
                return depth;
            }
        }
        0
    }

    pub fn mark_hidden(&self, first: i32, flags: &mut [bool]) {
        if flags.is_empty() {
            return;
        }
        let end = first + flags.len() as i32 - 1;
        for &(start, last) in &self.hidden[self.hidden.partition_point(|&(_, last)| last < first)..]
        {
            if start > end {
                break;
            }
            flags[(start.max(first) - first) as usize..=(last.min(end) - first) as usize]
                .fill(true);
        }
    }

    pub fn max_depth(&self) -> u8 {
        self.groups.last().map_or(0, |group| group.depth)
    }

    pub fn from_groups(mut groups: Vec<OutlineGroup>) -> Self {
        groups.sort_unstable_by_key(|g| (g.depth, g.first, g.last));
        let mut spans: Vec<_> = groups
            .iter()
            .filter(|g| g.collapsed)
            .map(|g| (g.first, g.last))
            .collect();
        spans.sort_unstable();
        let mut hidden: Vec<(i32, i32)> = Vec::new();
        for (start, end) in spans {
            if let Some(last) = hidden.last_mut() {
                if start <= last.1 + 1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            hidden.push((start, end));
        }
        Self { groups, hidden }
    }

    pub fn from_native(
        records: &[(i32, i32, u8, bool)],
        summary_after: bool,
        last_index: i32,
    ) -> Self {
        let bound = records
            .iter()
            .map(|&(_, last, _, _)| last)
            .max()
            .unwrap_or(0)
            .clamp(0, last_index);
        let mut levels = vec![0; bound as usize + 1];
        let mut markers = vec![false; levels.len()];
        for &(first, last, level, collapsed) in records {
            if let Some(range) = levels.get_mut(first.max(1) as usize..=last.min(bound) as usize) {
                range.fill(level.min(MAX_OUTLINE_DEPTH));
                if collapsed {
                    markers[first.max(1) as usize..=last.min(bound) as usize].fill(true);
                }
            }
        }
        let mut groups = Self::groups_from_levels(&levels);
        for group in &mut groups {
            let marker = group.summary(summary_after) as usize;
            group.collapsed = markers.get(marker).copied().unwrap_or(false)
                && levels
                    .get(marker)
                    .is_some_and(|&level| level + 1 == group.depth);
        }
        Self::from_groups(groups)
    }

    pub fn change_depth(&self, first: i32, last: i32, delta: i8) -> Option<Self> {
        let bound = self
            .groups
            .iter()
            .map(|group| group.last)
            .max()
            .unwrap_or(0)
            .max(last);
        let mut levels = vec![0; bound as usize + 1];
        for group in &self.groups {
            levels[group.first as usize..=group.last as usize].fill(group.depth);
        }
        let selected = &mut levels[first as usize..=last as usize];
        if delta > 0 && selected.contains(&MAX_OUTLINE_DEPTH) {
            return None;
        }
        for level in selected {
            *level = if delta > 0 {
                *level + 1
            } else {
                level.saturating_sub(1)
            };
        }
        let mut groups = Self::groups_from_levels(&levels);
        for group in &mut groups {
            group.collapsed = self
                .groups
                .binary_search_by_key(&(group.depth, group.first, group.last), |current| {
                    (current.depth, current.first, current.last)
                })
                .ok()
                .is_some_and(|index| self.groups[index].collapsed);
        }
        Some(Self::from_groups(groups))
    }

    fn groups_from_levels(levels: &[u8]) -> Vec<OutlineGroup> {
        let mut groups = Vec::new();
        let max_depth = levels.iter().copied().max().unwrap_or(0);
        for depth in 1..=max_depth {
            let mut first = None;
            for (index, level) in levels.iter().copied().chain([0]).enumerate().skip(1) {
                if level >= depth {
                    first.get_or_insert(index as i32);
                } else if let Some(first) = first.take() {
                    groups.push(OutlineGroup {
                        first,
                        last: index as i32 - 1,
                        depth,
                        collapsed: false,
                    });
                }
            }
        }
        groups
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct WorksheetOutline {
    pub rows: AxisOutline,
    pub columns: AxisOutline,
    pub summary_below: bool,
    pub summary_right: bool,
    pub show_symbols: bool,
    pub apply_styles: bool,
}

impl Default for WorksheetOutline {
    fn default() -> Self {
        Self {
            rows: AxisOutline::default(),
            columns: AxisOutline::default(),
            summary_below: true,
            summary_right: true,
            show_symbols: true,
            apply_styles: false,
        }
    }
}
