use super::{GridRange, Result, SortOrientation};
use ironcalc::base::{
    outline::{AxisOutline, OutlineGroup},
    types::{Col, Row, Worksheet},
};
use std::{collections::HashSet, ops::Range};

#[derive(Clone, Copy)]
pub(super) struct OutlineBlock {
    first: i32,
    last: i32,
    pub(super) key: i32,
    pub(super) fixed: bool,
}

fn groups(sheet: &Worksheet, orientation: SortOrientation) -> (&AxisOutline, bool) {
    match orientation {
        SortOrientation::Rows => (&sheet.outline.rows, sheet.outline.summary_below),
        SortOrientation::Columns => (&sheet.outline.columns, sheet.outline.summary_right),
    }
}

fn all_blocks(
    sheet: &Worksheet,
    orientation: SortOrientation,
) -> impl Iterator<Item = OutlineBlock> + '_ {
    let (axis, after) = groups(sheet, orientation);
    axis.groups()
        .iter()
        .take_while(|group| group.depth == 1)
        .map(move |group| {
            let key = group.summary(after);
            OutlineBlock {
                first: group.first.min(key),
                last: group.last.max(key),
                key,
                fixed: false,
            }
        })
}

pub(super) fn intersects_outline(
    sheet: &Worksheet,
    area: GridRange,
    orientation: SortOrientation,
) -> bool {
    let span = orientation.span(area);
    all_blocks(sheet, orientation)
        .any(|block| block.first <= *span.end() && block.last >= *span.start())
}

pub(super) fn outline_blocks(
    sheet: &Worksheet,
    data: GridRange,
    orientation: SortOrientation,
    hidden: &HashSet<i32>,
) -> Result<Option<Vec<OutlineBlock>>> {
    let span = orientation.span(data);
    let mut groups = all_blocks(sheet, orientation)
        .skip_while(|block| block.last < *span.start())
        .take_while(|block| block.first <= *span.end())
        .peekable();
    if groups.peek().is_none() {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    let mut position = *span.start();
    for mut group in groups {
        if group.first < position || group.last > *span.end() {
            return Err("Selecione cada grupo completo, incluindo o resumo.".into());
        }
        blocks.extend((position..group.first).map(|index| single(index, hidden)));
        group.fixed = hidden.contains(&group.key);
        blocks.push(group);
        position = group.last + 1;
    }
    blocks.extend((position..=*span.end()).map(|index| single(index, hidden)));
    Ok(Some(blocks))
}

fn single(index: i32, hidden: &HashSet<i32>) -> OutlineBlock {
    OutlineBlock {
        first: index,
        last: index,
        key: index,
        fixed: hidden.contains(&index),
    }
}

impl OutlineBlock {
    pub(super) fn indices(self, origin: i32) -> Range<usize> {
        (self.first - origin) as usize..(self.last + 1 - origin) as usize
    }
}

pub(super) enum OutlineSortEdit {
    Rows {
        groups: AxisOutline,
        rows: Vec<Row>,
    },
    Columns {
        groups: AxisOutline,
        columns: Vec<Col>,
    },
}

impl OutlineSortEdit {
    pub(super) fn plan(
        sheet: &Worksheet,
        data: GridRange,
        orientation: SortOrientation,
        locations: &[i32],
    ) -> Result<Self> {
        let origin = *orientation.span(data).start();
        let moved = |index: i32| {
            locations
                .get((index - origin) as usize)
                .copied()
                .unwrap_or(index)
        };
        let groups = AxisOutline::from_groups(
            groups(sheet, orientation)
                .0
                .groups()
                .iter()
                .map(|group| {
                    let offset = moved(group.first) - group.first;
                    OutlineGroup {
                        first: group.first + offset,
                        last: group.last + offset,
                        ..*group
                    }
                })
                .collect(),
        );
        // Outline and dimensions are sheet-wide. Cells outside the selection
        // must stay associated with their records.
        match orientation {
            SortOrientation::Rows => {
                let partial = (data.top..=data.bottom).any(|row| {
                    moved(row) != row
                        && (sheet
                            .sheet_data
                            .cells_in_row_between(row, 1, data.left - 1)
                            .next()
                            .is_some()
                            || sheet
                                .sheet_data
                                .cells_in_row_between(row, data.right + 1, 16_384)
                                .next()
                                .is_some())
                }) || sheet.links.keys().any(|&(row, col)| {
                    moved(row) != row && !(data.left..=data.right).contains(&col)
                });
                if partial {
                    return Err(
                        "Inclua no intervalo todas as colunas usadas nas linhas a mover.".into(),
                    );
                }
                let mut rows = sheet.rows.clone();
                for row in &mut rows {
                    row.r = moved(row.r);
                }
                rows.sort_unstable_by_key(|row| row.r);
                Ok(Self::Rows { groups, rows })
            }
            SortOrientation::Columns => {
                let cells_above =
                    sheet
                        .sheet_data
                        .cells_in_rectangle(1, data.left, data.top - 1, data.right);
                let cells_below = sheet.sheet_data.cells_in_rectangle(
                    data.bottom + 1,
                    data.left,
                    1_048_576,
                    data.right,
                );
                let partial = cells_above
                    .chain(cells_below)
                    .any(|(_, col, _)| moved(col) != col)
                    || sheet.links.keys().any(|&(row, col)| {
                        moved(col) != col && !(data.top..=data.bottom).contains(&row)
                    });
                if partial {
                    return Err(
                        "Inclua no intervalo todas as linhas usadas nas colunas a mover.".into(),
                    );
                }
                Ok(Self::Columns {
                    groups,
                    columns: move_column_properties(&sheet.cols, moved),
                })
            }
        }
    }

    pub(super) fn swap(&mut self, sheet: &mut Worksheet) {
        match self {
            Self::Rows { groups, rows } => {
                std::mem::swap(&mut sheet.outline.rows, groups);
                std::mem::swap(&mut sheet.rows, rows);
            }
            Self::Columns { groups, columns } => {
                std::mem::swap(&mut sheet.outline.columns, groups);
                std::mem::swap(&mut sheet.cols, columns);
            }
        }
    }
}

fn move_column_properties(columns: &[Col], moved: impl Fn(i32) -> i32) -> Vec<Col> {
    if columns.is_empty() {
        return Vec::new();
    }
    let mut geometry = vec![None; 16_384];
    for col in columns.iter().rev() {
        for index in col.min.max(1)..=col.max.min(16_384) {
            geometry[(moved(index) - 1) as usize] = Some(col);
        }
    }
    let mut first = 1;
    geometry
        .chunk_by(|left, right| left == right)
        .filter_map(|run| {
            let min = first;
            first += run.len() as i32;
            run[0].map(|col| Col {
                min,
                max: first - 1,
                ..col.clone()
            })
        })
        .collect()
}
