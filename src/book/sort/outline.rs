use super::{GridRange, Result};
use ironcalc::base::{
    outline::{AxisOutline, OutlineGroup},
    types::{Row, Worksheet},
};
use std::{collections::HashSet, ops::Range};

#[derive(Clone, Copy)]
pub(super) struct RowBlock {
    first: i32,
    last: i32,
    pub(super) key: i32,
    pub(super) fixed: bool,
}

fn outline_blocks(sheet: &Worksheet) -> impl Iterator<Item = RowBlock> + '_ {
    let after = sheet.outline.summary_below;
    sheet
        .outline
        .rows
        .groups()
        .iter()
        .take_while(|group| group.depth == 1)
        .map(move |group| {
            let key = group.summary(after);
            RowBlock {
                first: group.first.min(key),
                last: group.last.max(key),
                key,
                fixed: false,
            }
        })
}

pub(super) fn intersects_outline(sheet: &Worksheet, area: GridRange) -> bool {
    outline_blocks(sheet).any(|block| block.first <= area.bottom && block.last >= area.top)
}

pub(super) fn row_blocks(
    sheet: &Worksheet,
    data: GridRange,
    hidden: &HashSet<i32>,
) -> Result<Option<Vec<RowBlock>>> {
    let mut groups = outline_blocks(sheet)
        .skip_while(|block| block.last < data.top)
        .take_while(|block| block.first <= data.bottom)
        .peekable();
    if groups.peek().is_none() {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    let mut row = data.top;
    for mut group in groups {
        if group.first < row || group.last > data.bottom {
            return Err("Selecione cada grupo completo, incluindo sua linha de resumo.".into());
        }
        blocks.extend((row..group.first).map(|row| single_row(row, hidden)));
        group.fixed = hidden.contains(&group.key);
        blocks.push(group);
        row = group.last + 1;
    }
    blocks.extend((row..=data.bottom).map(|row| single_row(row, hidden)));
    Ok(Some(blocks))
}

fn single_row(row: i32, hidden: &HashSet<i32>) -> RowBlock {
    RowBlock {
        first: row,
        last: row,
        key: row,
        fixed: hidden.contains(&row),
    }
}

impl RowBlock {
    pub(super) fn indices(self, origin: i32) -> Range<usize> {
        (self.first - origin) as usize..(self.last + 1 - origin) as usize
    }
}

pub(super) struct OutlineSortEdit {
    groups: AxisOutline,
    rows: Vec<Row>,
}

impl OutlineSortEdit {
    pub(super) fn plan(sheet: &Worksheet, data: GridRange, destinations: &[usize]) -> Result<Self> {
        let moved = |row: i32| {
            destinations
                .get((row - data.top) as usize)
                .map_or(row, |&destination| data.top + destination as i32)
        };
        // Outline and row dimensions are sheet-wide. Move complete records, never
        // split a row that has other values or links outside the selected columns.
        let partial = destinations
            .iter()
            .enumerate()
            .any(|(index, &destination)| {
                let row = data.top + index as i32;
                index != destination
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
            })
            || sheet
                .links
                .keys()
                .any(|&(row, col)| moved(row) != row && !(data.left..=data.right).contains(&col));
        if partial {
            return Err("Inclua no intervalo todas as colunas usadas nas linhas a mover.".into());
        }

        let groups = AxisOutline::from_groups(
            sheet
                .outline
                .rows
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
        let mut rows = sheet.rows.clone();
        for row in &mut rows {
            row.r = moved(row.r);
        }
        rows.sort_unstable_by_key(|row| row.r);
        Ok(Self { groups, rows })
    }

    pub(super) fn swap(&mut self, sheet: &mut Worksheet) {
        std::mem::swap(&mut sheet.outline.rows, &mut self.groups);
        std::mem::swap(&mut sheet.rows, &mut self.rows);
    }
}
