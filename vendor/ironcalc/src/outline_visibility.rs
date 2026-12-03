use std::{collections::BTreeSet, fmt::Write};

use ironcalc_base::outline::{AxisOutline, OutlineGroup};

/// Identifier of the XLSX extension that preserves independent outline visibility.
pub const NAMESPACE: &str = "https://github.com/DaviWatzeck/rustcel/worksheet-outline/v1";

pub(crate) fn render_axis(
    tag: &str,
    axis: &AxisOutline,
    limit: i32,
    hidden: impl Iterator<Item = (i32, i32)>,
) -> String {
    if axis.hidden_spans().is_empty() {
        return String::new();
    }
    let mut groups = String::new();
    for group in axis.groups().iter().filter(|group| group.collapsed) {
        write!(groups, "{}:{}:{} ", group.first, group.last, group.depth)
            .expect("writing to a string");
    }
    let mut overlapping = Vec::new();
    let spans = axis.hidden_spans();
    for (first, last) in hidden {
        let first = first.max(1);
        let last = last.min(limit);
        if first > last {
            continue;
        }
        for &(start, end) in &spans[spans.partition_point(|&(_, end)| end < first)..] {
            if start > last {
                break;
            }
            overlapping.push((start.max(first), end.min(last)));
        }
    }
    let mut extra_hidden = String::new();
    for (first, last) in merge_ranges(overlapping) {
        write!(extra_hidden, "{first}:{last} ").expect("writing to a string");
    }
    format!(
        r#"<rc:{tag} rc:groups="{}" rc:alsoHidden="{}"/>"#,
        groups.trim_end(),
        extra_hidden.trim_end()
    )
}

pub(crate) struct HiddenRanges(Vec<(i32, i32)>);

impl HiddenRanges {
    pub(crate) fn contains(&self, first: i32, last: i32) -> bool {
        covers(&self.0, first, last)
    }
}

fn covers(ranges: &[(i32, i32)], first: i32, last: i32) -> bool {
    ranges
        .get(ranges.partition_point(|&(_, end)| end < first))
        .is_some_and(|&(start, end)| start <= first && last <= end)
}

pub(crate) fn matches_native_visibility(
    axis: &AxisOutline,
    hidden: impl Iterator<Item = (i32, i32)>,
) -> bool {
    let ranges = merge_ranges(hidden.collect());
    axis.hidden_spans()
        .iter()
        .all(|&(first, last)| covers(&ranges, first, last))
}

fn merge_ranges(mut spans: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    spans.sort_unstable();
    let mut merged: Vec<(i32, i32)> = Vec::new();
    for (first, last) in spans {
        if let Some(previous) = merged.last_mut() {
            if first <= previous.1.saturating_add(1) {
                previous.1 = previous.1.max(last);
                continue;
            }
        }
        merged.push((first, last));
    }
    merged
}

pub(crate) fn read_axis(
    native: &AxisOutline,
    records: &[(i32, i32, u8, bool)],
    summary_after: bool,
    limit: i32,
    groups: &str,
    also_hidden: &str,
) -> Option<(AxisOutline, HiddenRanges)> {
    let mut stored = BTreeSet::new();
    let mut stored_markers = BTreeSet::new();
    for item in groups.split_ascii_whitespace() {
        let (coords, depth) = item.rsplit_once(':')?;
        let (first, last) = parse_range(coords, limit)?;
        let depth = depth.parse().ok()?;
        let key = (depth, first, last);
        native
            .groups()
            .binary_search_by_key(&key, |g| (g.depth, g.first, g.last))
            .ok()?;
        if !stored.insert(key) {
            return None;
        }
        let summary = OutlineGroup {
            first,
            last,
            depth,
            collapsed: true,
        }
        .summary(summary_after);
        if !(1..=limit).contains(&summary) {
            return None;
        }
        stored_markers.insert((summary, summary));
    }
    if stored.is_empty() {
        return None;
    }
    let native_markers = records
        .iter()
        .filter(|record| record.3)
        .map(|&(first, last, _, _)| (first, last))
        .collect::<BTreeSet<_>>();
    if stored_markers != native_markers {
        return None;
    }

    let axis = AxisOutline::from_groups(
        native
            .groups()
            .iter()
            .map(|group| OutlineGroup {
                collapsed: stored.contains(&(group.depth, group.first, group.last)),
                ..*group
            })
            .collect(),
    );
    let mut ranges: Vec<(i32, i32)> = Vec::new();
    for token in also_hidden.split_ascii_whitespace() {
        let (first, last) = parse_range(token, limit)?;
        if !covers(axis.hidden_spans(), first, last)
            || ranges.last().is_some_and(|&(_, end)| end >= first)
        {
            return None;
        }
        ranges.push((first, last));
    }
    Some((axis, HiddenRanges(ranges)))
}

fn parse_range(text: &str, limit: i32) -> Option<(i32, i32)> {
    let (first, last) = text.split_once(':')?;
    let first = first.parse::<i32>().ok()?;
    let last = last.parse::<i32>().ok()?;
    (1 <= first && first <= last && last <= limit).then_some((first, last))
}
