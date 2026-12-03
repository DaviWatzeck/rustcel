use super::{
    Book, GridRange, Result, RowEdit, SubtotalChange, SubtotalEdit, SubtotalFunction,
    SubtotalOptions, find_summaries, sheet_rows,
};
use crate::formula_rows::LAST_COLUMN;
use ironcalc::base::{
    expressions::parser::Node,
    outline::{AxisOutline, OutlineGroup},
    types::{Cell, Worksheet},
};

struct Removal {
    root: OutlineGroup,
    groups: Vec<(OutlineGroup, SummaryCells)>,
    rows: Vec<i32>,
    options: SubtotalOptions,
}

struct SummaryCells {
    label: i32,
    columns: Vec<i32>,
    function: SubtotalFunction,
}

impl SummaryCells {
    fn bounds(&self) -> (i32, i32) {
        (
            self.label.min(self.columns[0]),
            self.label.max(*self.columns.last().unwrap()),
        )
    }
}

impl Book {
    pub fn existing_subtotals(
        &self,
        sheet: u32,
        active: (i32, i32),
    ) -> Result<Option<SubtotalOptions>> {
        Ok(find_removal(self, sheet, active)?.map(|removal| removal.options))
    }

    /// Counts the physical summary rows, including the grand total, for the active list.
    pub fn subtotal_removal_count(&self, sheet: u32, active: (i32, i32)) -> Result<Option<usize>> {
        Ok(find_removal(self, sheet, active)?.map(|removal| removal.rows.len()))
    }

    pub fn remove_subtotals(&mut self, sheet: u32, active: (i32, i32)) -> Result<(RowEdit, usize)> {
        let removal = find_removal(self, sheet, active)?
            .ok_or("Selecione uma célula da lista com subtotais.")?;
        self.remove_subtotal_rows(sheet, removal)
    }

    pub fn replace_subtotals(
        &mut self,
        sheet: u32,
        active: (i32, i32),
        mut options: SubtotalOptions,
    ) -> Result<SubtotalEdit> {
        let removal = find_removal(self, sheet, active)?
            .ok_or("Selecione uma célula da lista com subtotais.")?;
        if options.area != removal.options.area {
            return Err("A lista mudou. Abra a caixa de subtotais novamente.".into());
        }
        options.columns.sort_unstable();
        options.columns.dedup();
        if !self.formula_values_current {
            self.evaluate();
        }
        if removal.matches_layout(self, sheet, &options)? {
            return removal.change_functions(self, sheet, options.function);
        }
        let (mut previous, _) = self.remove_subtotal_rows(sheet, removal)?;
        match self.insert_subtotals(sheet, options) {
            Ok(mut edit) => {
                let SubtotalChange::Rows(rows) = &mut edit.change else {
                    unreachable!("insertion creates new subtotal rows");
                };
                rows.previous = Some(Box::new(previous));
                Ok(edit)
            }
            Err(error) => {
                previous.swap(self)?;
                Err(error)
            }
        }
    }

    fn remove_subtotal_rows(&mut self, sheet: u32, removal: Removal) -> Result<(RowEdit, usize)> {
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

impl Removal {
    fn matches_layout(&self, book: &Book, sheet: u32, options: &SubtotalOptions) -> Result<bool> {
        if options.group_by != self.options.group_by
            || options.subgroup_by != self.options.subgroup_by
            || options.summary_below != self.options.summary_below
            || self
                .groups
                .iter()
                .any(|(_, cells)| cells.columns != options.columns)
        {
            return Ok(false);
        }
        // Category values may have changed since insertion. Compare the boundaries of the
        // groups we would create today, ignoring summary rows already between the details.
        let mut summary_rows = self.rows.iter().copied().peekable();
        let details = (options.area.top + 1
            ..=self.root.last.max(self.root.summary(options.summary_below)))
            .filter(|row| summary_rows.next_if_eq(row).is_none());
        let mut categories = vec![options.group_by];
        categories.extend(options.subgroup_by);
        let mut expected: Vec<_> = find_summaries(book, sheet, details, &categories)?
            .into_iter()
            .map(|group| {
                (
                    group.depth + 1,
                    group.detail_first,
                    group.detail_last,
                    group.label_column,
                )
            })
            .collect();
        let mut existing: Vec<_> = self
            .groups
            .iter()
            .map(|(group, cells)| {
                let mut first = group.first;
                let mut last = group.last;
                while first <= last && self.rows.binary_search(&first).is_ok() {
                    first += 1;
                }
                while first <= last && self.rows.binary_search(&last).is_ok() {
                    last -= 1;
                }
                (group.depth, first, last, cells.label)
            })
            .collect();
        expected.sort_unstable();
        existing.sort_unstable();
        Ok(expected == existing)
    }

    fn change_functions(
        self,
        book: &mut Book,
        sheet: u32,
        function: SubtotalFunction,
    ) -> Result<SubtotalEdit> {
        let worksheet = book.workbook.worksheet(sheet)?;
        let mut changes = Vec::new();
        for (group, cells) in &self.groups {
            let row = group.summary(self.options.summary_below);
            for &column in &cells.columns {
                let index = worksheet
                    .cell(row, column)
                    .and_then(|cell| cell.get_formula())
                    .ok_or("Fórmula de subtotal ausente.")?;
                let (node, _) = book.parsed_formulas[sheet as usize]
                    .get(index as usize)
                    .ok_or("Fórmula de subtotal ausente.")?;
                let mut updated = node.as_ref().clone();
                let Node::FunctionKind { args, .. } = &mut updated else {
                    return Err("Fórmula de subtotal inválida.".into());
                };
                let Some(Node::NumberKind(code)) = args.first_mut() else {
                    return Err("Código de subtotal inválido.".into());
                };
                // Codes 101–111 exclude manually hidden rows. Keep that choice from the XLSX.
                let new_code =
                    f64::from(function.code()) + if *code >= 100.0 { 100.0 } else { 0.0 };
                if *code != new_code {
                    *code = new_code;
                    changes.push((row, column, updated));
                }
            }
        }
        let formulas = book.write_formula_changes(sheet, changes)?;
        if !formulas.is_empty() {
            book.evaluate();
        }
        Ok(SubtotalEdit {
            sheet,
            count: self.groups.len() - 1,
            change: SubtotalChange::Formulas(formulas),
        })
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
    let Some(grand) = summary_cells(book, sheet, worksheet, root) else {
        return Ok(None);
    };
    let (mut left, mut right) = grand.bounds();
    let mut group_by = grand.label;
    let mut subgroup_by = None;
    let columns = grand.columns.clone();
    let function = grand.function;
    let mut groups = vec![(root, grand)];
    for depth in 2..=outline.rows.max_depth() {
        let worksheet_groups = outline.rows.groups();
        let first = worksheet_groups
            .partition_point(|group| (group.depth, group.last) < (depth, root.first));
        for &group in &worksheet_groups[first..] {
            if group.depth != depth || group.first > root.last {
                break;
            }
            let Some(summary) = summary_cells(book, sheet, worksheet, group) else {
                return Err("Há uma linha de resumo alterada. Revise o grupo antes de remover os subtotais.".into());
            };
            let row = group.summary(after);
            if !(root.first..=root.last).contains(&row) || !within(group, root) {
                return Err("A estrutura dos subtotais se sobrepõe a outro grupo.".into());
            }
            if depth == 2 && groups.len() == 1 {
                group_by = summary.label;
            }
            if depth == 3 && subgroup_by.is_none() && summary.label != group_by {
                subgroup_by = Some(summary.label);
            }
            let (start, end) = summary.bounds();
            left = left.min(start);
            right = right.max(end);
            groups.push((group, summary));
        }
    }
    if groups.len() == 1 {
        return Ok(None);
    }
    let heading = header(root, after);
    if heading < 1 {
        return Ok(None);
    }
    let has_heading = |column| {
        worksheet
            .cell(heading, column)
            .is_some_and(|cell| !matches!(*cell, Cell::EmptyCell { .. }))
    };
    while left > 1 && has_heading(left - 1) {
        left -= 1;
    }
    while right < LAST_COLUMN && has_heading(right + 1) {
        right += 1;
    }
    if !(left..=right).contains(&active.1) {
        return Ok(None);
    }
    let mut rows: Vec<_> = groups
        .iter()
        .map(|(group, _)| group.summary(after))
        .collect();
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
    let area = GridRange {
        top: heading,
        bottom: root.last.max(root.summary(after)) - rows.len() as i32,
        left,
        right,
    };
    Ok(Some(Removal {
        root,
        groups,
        rows,
        options: SubtotalOptions {
            area,
            columns,
            group_by,
            subgroup_by,
            function,
            summary_below: after,
        },
    }))
}

fn header(root: OutlineGroup, after: bool) -> i32 {
    root.first.min(root.summary(after)) - 1
}

fn summary_cells(
    book: &Book,
    sheet: u32,
    worksheet: &Worksheet,
    group: OutlineGroup,
) -> Option<SummaryCells> {
    let row = group.summary(worksheet.outline.summary_below);
    let mut label = None;
    let mut columns = Vec::new();
    let mut function = None;
    let templates = book.parsed_formulas.get(sheet as usize)?;
    for (column, cell) in worksheet
        .sheet_data
        .cells_in_row_between(row, 1, LAST_COLUMN)
    {
        match cell.as_ref() {
            Cell::EmptyCell { .. } => {}
            Cell::SharedString { .. } if label.is_none() => label = Some(column),
            Cell::CellFormula { f, .. } => {
                let (node, _) = templates.get(*f as usize)?;
                let detected = summary_function(node, sheet, (row, column), group)?;
                function.get_or_insert(detected);
                columns.push(column);
            }
            _ => return None,
        }
    }
    Some(SummaryCells {
        label: label?,
        columns,
        function: function?,
    })
}

fn summary_function(
    formula: &Node,
    sheet: u32,
    (row, column): (i32, i32),
    group: OutlineGroup,
) -> Option<SubtotalFunction> {
    let Node::FunctionKind { kind, args } = formula else {
        return None;
    };
    let [Node::NumberKind(code), reference] = args.as_slice() else {
        return None;
    };
    if kind.to_xlsx_string() != "SUBTOTAL"
        || code.fract() != 0.0
        || !((1.0..=11.0).contains(code) || (101.0..=111.0).contains(code))
    {
        return None;
    }
    let resolve = |index, absolute, origin| if absolute { index } else { origin + index };
    let matches = |r, c, absolute_row, absolute_column| {
        (group.first..=group.last).contains(&resolve(r, absolute_row, row))
            && resolve(c, absolute_column, column) == column
    };
    let valid = match reference {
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
    };
    if !valid {
        return None;
    }
    let code = *code as u8 % 100;
    SubtotalFunction::OPTIONS
        .into_iter()
        .find(|function| function.code() == code)
}
