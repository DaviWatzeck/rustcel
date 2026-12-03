use super::{Book, Result, RowEdit, sheet_rows};
use crate::formula_rows::LAST_COLUMN;
use ironcalc::base::{
    expressions::parser::Node,
    outline::{AxisOutline, OutlineGroup},
    types::{Cell, Worksheet},
};

struct Removal {
    root: OutlineGroup,
    rows: Vec<i32>,
}

impl Book {
    /// Counts the physical summary rows, including the grand total, for the active list.
    pub fn subtotal_removal_count(&self, sheet: u32, active: (i32, i32)) -> Result<Option<usize>> {
        Ok(find_removal(self, sheet, active)?.map(|removal| removal.rows.len()))
    }

    pub fn remove_subtotals(&mut self, sheet: u32, active: (i32, i32)) -> Result<(RowEdit, usize)> {
        let removal = find_removal(self, sheet, active)?
            .ok_or("Selecione uma célula da lista com subtotais.")?;
        let first = removal.rows[0];
        let last = *removal.rows.last().unwrap();
        let worksheet = sheet_rows::validate_rows(self, sheet, first, last, false)?;
        let mut mask = vec![false; last as usize + 1];
        for &row in &removal.rows {
            mask[row as usize] = true;
        }
        let mut outline = worksheet.outline.clone();
        outline.rows = AxisOutline::from_groups(
            outline
                .rows
                .groups()
                .iter()
                .copied()
                .filter(|group| !within(*group, removal.root))
                .collect(),
        );
        let (mut edit, count) =
            sheet_rows::delete_row_mask(self, sheet, worksheet, &mask, Some(&outline))?;
        edit.swap(self)?;
        Ok((edit, count))
    }
}

fn within(group: OutlineGroup, root: OutlineGroup) -> bool {
    root.first <= group.first && group.last <= root.last
}

fn find_removal(book: &Book, sheet: u32, active: (i32, i32)) -> Result<Option<Removal>> {
    let worksheet = book.workbook.worksheet(sheet)?;
    let outline = &worksheet.outline;
    let after = outline.summary_below;
    let root_at = |row| outline.rows.group_near(row, 1, after);
    let root = root_at(active.0).or_else(|| {
        // The row before the list's summary or detail is its header.
        root_at(active.0 + 1).filter(|root| header(*root, after) == active.0)
    });
    let Some(root) = root else { return Ok(None) };
    let Some((mut left, mut right)) = summary_columns(book, sheet, worksheet, root) else {
        return Ok(None);
    };
    let mut rows = vec![root.summary(after)];
    for depth in 2..=outline.rows.max_depth() {
        let groups = outline.rows.groups();
        let first = groups.partition_point(|group| (group.depth, group.last) < (depth, root.first));
        for &group in &groups[first..] {
            if group.depth != depth || group.first > root.last {
                break;
            }
            let Some((start, end)) = summary_columns(book, sheet, worksheet, group) else {
                return Err("Há uma linha de resumo alterada. Revise o grupo antes de remover os subtotais.".into());
            };
            let row = group.summary(after);
            if !(root.first..=root.last).contains(&row) || !within(group, root) {
                return Err("A estrutura dos subtotais se sobrepõe a outro grupo.".into());
            }
            left = left.min(start);
            right = right.max(end);
            rows.push(row);
        }
    }
    if rows.len() == 1 {
        return Ok(None);
    }
    let heading = header(root, after);
    if heading < 1 {
        return Ok(None);
    }
    let extension = if active.1 < left {
        active.1..left
    } else {
        right + 1..active.1 + 1
    };
    if !extension.into_iter().all(|column| {
        worksheet
            .cell(heading, column)
            .is_some_and(|cell| !matches!(*cell, Cell::EmptyCell { .. }))
    }) {
        return Ok(None);
    }
    rows.sort_unstable();
    if rows.windows(2).any(|pair| pair[0] == pair[1])
        || worksheet
            .links
            .keys()
            .any(|&(row, _)| rows.binary_search(&row).is_ok())
        || worksheet.merged_cells.iter().any(|cell| {
            let first = rows.partition_point(|&row| row < cell.row);
            rows.get(first).is_some_and(|&row| row <= cell.last_row())
        })
    {
        return Err("Há dados vinculados ou mesclados nas linhas de resumo.".into());
    }
    Ok(Some(Removal { root, rows }))
}

fn header(root: OutlineGroup, after: bool) -> i32 {
    root.first.min(root.summary(after)) - 1
}

fn summary_columns(
    book: &Book,
    sheet: u32,
    worksheet: &Worksheet,
    group: OutlineGroup,
) -> Option<(i32, i32)> {
    let row = group.summary(worksheet.outline.summary_below);
    let mut label = None;
    let mut columns = None::<(i32, i32)>;
    let templates = book.parsed_formulas.get(sheet as usize)?;
    for (column, cell) in worksheet
        .sheet_data
        .cells_in_row_between(row, 1, LAST_COLUMN)
    {
        match cell.as_ref() {
            Cell::EmptyCell { .. } => {}
            Cell::SharedString { .. } if label.is_none() => label = Some(column),
            Cell::CellFormula { f, .. }
                if templates.get(*f as usize).is_some_and(|(node, _)| {
                    is_summary_formula(node, sheet, (row, column), group)
                }) =>
            {
                columns = Some(columns.map_or((column, column), |(left, _)| (left, column)));
            }
            _ => return None,
        }
    }
    let (left, right) = columns?;
    let label = label?;
    Some((left.min(label), right.max(label)))
}

fn is_summary_formula(
    formula: &Node,
    sheet: u32,
    (row, column): (i32, i32),
    group: OutlineGroup,
) -> bool {
    let Node::FunctionKind { kind, args } = formula else {
        return false;
    };
    let [Node::NumberKind(code), reference] = args.as_slice() else {
        return false;
    };
    if kind.to_xlsx_string() != "SUBTOTAL"
        || code.fract() != 0.0
        || !((1.0..=11.0).contains(code) || (101.0..=111.0).contains(code))
    {
        return false;
    }
    let resolve = |index, absolute, origin| if absolute { index } else { origin + index };
    let matches = |r, c, absolute_row, absolute_column| {
        (group.first..=group.last).contains(&resolve(r, absolute_row, row))
            && resolve(c, absolute_column, column) == column
    };
    match reference {
        Node::RangeKind {
            sheet_index,
            row1,
            row2,
            column1,
            column2,
            absolute_row1,
            absolute_row2,
            absolute_column1,
            absolute_column2,
            ..
        } => {
            *sheet_index == sheet
                && matches(*row1, *column1, *absolute_row1, *absolute_column1)
                && matches(*row2, *column2, *absolute_row2, *absolute_column2)
        }
        Node::ReferenceKind {
            sheet_index,
            row,
            column,
            absolute_row,
            absolute_column,
            ..
        } => *sheet_index == sheet && matches(*row, *column, *absolute_row, *absolute_column),
        _ => false,
    }
}
