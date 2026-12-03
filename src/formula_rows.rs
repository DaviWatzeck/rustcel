use std::collections::BTreeMap;

use crate::{
    book::{Book, Result, TableLimits},
    xlsx_filter::TableFormulaKind,
};
use ironcalc::base::{
    DataTableDefinition, DataTableInput, Model,
    expressions::{
        parser::{
            Node, Parser, new_parser_english,
            stringify::{to_excel_string, to_localized_string},
        },
        token::Error,
        types::CellReferenceRC,
        utils::quote_name,
    },
    language::get_language,
    locale::get_locale,
    types::{Cell, MergedCell},
};

mod conditional;
pub(crate) use conditional::rewrite_validation_formulas;

pub(crate) const LAST_ROW: i32 = 1_048_576;
pub(crate) const LAST_COLUMN: i32 = 16_384;

#[derive(Clone)]
pub(crate) struct DeletedRows<'a> {
    pub sheet: u32,
    pub removed: &'a [bool],
    pub offsets: &'a [i32],
    pub count: i32,
    blocks: Vec<(i32, i32)>,
    placeholder: Option<(i32, (i32, i32))>,
    bottom: i32,
}

impl<'a> DeletedRows<'a> {
    pub fn new(sheet: u32, removed: &'a [bool], offsets: &'a [i32], count: i32) -> Self {
        let mut blocks: Vec<(i32, i32)> = Vec::new();
        for (row, &deleted) in removed.iter().enumerate().filter(|(_, deleted)| **deleted) {
            debug_assert!(deleted);
            let row = row as i32;
            match blocks.last_mut() {
                Some((_, end)) if *end + 1 == row => *end = row,
                _ => blocks.push((row, row)),
            }
        }
        Self {
            sheet,
            removed,
            offsets,
            count,
            blocks,
            placeholder: None,
            bottom: LAST_ROW,
        }
    }

    pub(crate) fn bounded_to(mut self, bottom: i32) -> Self {
        self.bottom = bottom;
        self
    }

    fn before_compaction(&self, row: i32) -> i32 {
        let blocks = self
            .blocks
            .partition_point(|&(_, end)| self.upward(end) < row);
        self.blocks[..blocks]
            .last()
            .map_or(row, |&(_, end)| row + self.offsets[end as usize])
    }

    pub fn keep_first_deleted_row(mut self, row: i32, columns: (i32, i32)) -> Self {
        debug_assert!(self.blocks.first().is_some_and(|&(first, _)| first == row));
        let first = &mut self.blocks[0];
        if first.0 == first.1 {
            self.blocks.remove(0);
        } else {
            first.0 += 1;
        }
        self.placeholder = Some((row, columns));
        self
    }

    fn upward(&self, row: i32) -> i32 {
        if row > self.bottom {
            return row;
        }
        let removed = self
            .offsets
            .get(row as usize)
            .copied()
            .unwrap_or(self.count);
        row - removed + i32::from(self.placeholder.is_some_and(|(first, _)| row >= first))
    }

    fn is_removed(&self, row: i32) -> bool {
        !self.placeholder.is_some_and(|(first, _)| first == row)
            && self.removed.get(row as usize).copied().unwrap_or(false)
    }

    fn map_row(&self, row: i32) -> Option<i32> {
        (!self.is_removed(row)).then(|| self.upward(row))
    }

    fn block_containing(&self, row: i32) -> Option<(i32, i32)> {
        let index = self.blocks.partition_point(|&(_, end)| end < row);
        self.blocks
            .get(index)
            .copied()
            .filter(|&(first, _)| first <= row)
    }

    fn map_range(&self, start: i32, end: i32) -> Option<(i32, i32)> {
        let low = start.min(end);
        let high = start.max(end);
        let first = self.block_containing(low).map_or(low, |(_, end)| end + 1);
        let last = self
            .block_containing(high)
            .map_or(high, |(start, _)| start - 1);
        (first <= last).then(|| {
            let bounds = (self.upward(first), self.upward(last));
            if start <= end {
                bounds
            } else {
                (bounds.1, bounds.0)
            }
        })
    }
}

pub(crate) type SummaryReferences = BTreeMap<(i32, i32), (i32, i32)>;

pub(crate) enum GridTransform<'a> {
    Delete(&'a DeletedRows<'a>),
    TableRows {
        rows: &'a DeletedRows<'a>,
        left: i32,
        right: i32,
        protect: bool,
    },
    TableInsert {
        sheet: u32,
        first: i32,
        left: i32,
        right: i32,
    },
    Insert {
        sheet: u32,
        first: i32,
        count: i32,
    },
    InsertAt {
        sheet: u32,
        /// Sorted positions in the original worksheet. Repeated keys insert consecutive rows.
        positions: &'a [i32],
    },
    ReplaceSummaryRows {
        deleted: &'a DeletedRows<'a>,
        positions: &'a [i32],
        summaries: &'a SummaryReferences,
    },
    Columns {
        sheet: u32,
        first: i32,
        last: i32,
        insert: bool,
    },
}

impl<'a> GridTransform<'a> {
    pub(crate) fn map_validation_area(
        &self,
        area: crate::book::GridRange,
    ) -> Vec<crate::book::GridRange> {
        let mut unchanged = Vec::new();
        let mut shifted = area;
        if let Self::TableRows { left, right, .. } | Self::TableInsert { left, right, .. } = self {
            if area.right < *left || area.left > *right {
                return vec![area];
            }
            if area.left < *left {
                unchanged.push(crate::book::GridRange {
                    right: left - 1,
                    ..area
                });
                shifted.left = *left;
            }
            if area.right > *right {
                unchanged.push(crate::book::GridRange {
                    left: right + 1,
                    ..area
                });
                shifted.right = *right;
            }
        }
        if let Self::TableRows { rows, .. } = self {
            if shifted.top > rows.bottom {
                unchanged.push(shifted);
                return unchanged;
            }
            if shifted.bottom > rows.bottom {
                unchanged.push(crate::book::GridRange {
                    top: rows.bottom + 1,
                    ..shifted
                });
                shifted.bottom = rows.bottom;
            }
        }
        let mapped = if self.is_column_edit() {
            self.map_physical_range(shifted.left, shifted.right)
                .map(|(left, right)| crate::book::GridRange {
                    left,
                    right: match self {
                        Self::Columns {
                            first,
                            last,
                            insert: true,
                            ..
                        } if shifted.right == first - 1 => right + last - first + 1,
                        _ => right,
                    },
                    ..shifted
                })
        } else {
            self.map_physical_range(shifted.top, shifted.bottom)
                .map(|(top, bottom)| crate::book::GridRange {
                    top,
                    bottom: match self {
                        Self::Insert { first, count, .. } if shifted.bottom == first - 1 => {
                            bottom + count
                        }
                        _ => bottom,
                    },
                    ..shifted
                })
        };
        unchanged.extend(mapped);
        unchanged
    }

    pub(crate) fn delete_rows(rows: &'a DeletedRows<'a>, columns: Option<(i32, i32)>) -> Self {
        match columns {
            Some((left, right)) => Self::TableRows {
                rows,
                left,
                right,
                protect: false,
            },
            None => Self::Delete(rows),
        }
    }

    fn sheet(&self) -> u32 {
        match self {
            Self::Delete(edit)
            | Self::TableRows { rows: edit, .. }
            | Self::ReplaceSummaryRows { deleted: edit, .. } => edit.sheet,
            Self::Insert { sheet, .. }
            | Self::InsertAt { sheet, .. }
            | Self::TableInsert { sheet, .. }
            | Self::Columns { sheet, .. } => *sheet,
        }
    }

    pub(crate) fn map_index(&self, index: i32) -> Option<i32> {
        match self {
            Self::Delete(edit) | Self::TableRows { rows: edit, .. } => edit.map_row(index),
            Self::Insert { first, count, .. } => {
                let target = if index >= *first {
                    index + count
                } else {
                    index
                };
                (1..=LAST_ROW).contains(&target).then_some(target)
            }
            Self::InsertAt { positions, .. } => {
                let target = index + positions.partition_point(|&first| first <= index) as i32;
                (1..=LAST_ROW).contains(&target).then_some(target)
            }
            Self::ReplaceSummaryRows {
                deleted, positions, ..
            } => Self::InsertAt {
                sheet: deleted.sheet,
                positions,
            }
            .map_index(deleted.map_row(index)?),
            Self::TableInsert { first, .. } => {
                let target = index + i32::from(index >= *first);
                (1..=LAST_ROW).contains(&target).then_some(target)
            }
            Self::Columns {
                first,
                last,
                insert,
                ..
            } => {
                let count = last - first + 1;
                if *insert {
                    let target = if index >= *first {
                        index + count
                    } else {
                        index
                    };
                    (1..=LAST_COLUMN).contains(&target).then_some(target)
                } else if index < *first {
                    Some(index)
                } else if index > *last {
                    Some(index - count)
                } else {
                    None
                }
            }
        }
    }

    pub(crate) fn is_column_edit(&self) -> bool {
        matches!(self, Self::Columns { .. })
    }

    pub(crate) fn moves_whole_rows(&self) -> bool {
        matches!(
            self,
            Self::Delete(_)
                | Self::Insert { .. }
                | Self::InsertAt { .. }
                | Self::ReplaceSummaryRows { .. }
                | Self::TableRows {
                    left: 1,
                    right: LAST_COLUMN,
                    ..
                }
        )
    }

    fn limit(&self) -> i32 {
        if self.is_column_edit() {
            LAST_COLUMN
        } else {
            LAST_ROW
        }
    }

    pub(crate) fn map_physical_range(&self, start: i32, end: i32) -> Option<(i32, i32)> {
        match self {
            Self::Delete(edit) | Self::TableRows { rows: edit, .. } => edit.map_range(start, end),
            Self::ReplaceSummaryRows {
                deleted, positions, ..
            } => {
                let (first, last) = deleted.map_range(start, end)?;
                Self::InsertAt {
                    sheet: deleted.sheet,
                    positions,
                }
                .map_physical_range(first, last)
            }
            Self::InsertAt { .. } => {
                let low = self.map_index(start.min(end))?;
                let high = self.map_index(start.max(end)).unwrap_or(LAST_ROW);
                if start <= end {
                    Some((low, high))
                } else {
                    Some((high, low))
                }
            }
            Self::Insert {
                first, count: _, ..
            }
            | Self::TableInsert { first, .. }
            | Self::Columns {
                first,
                insert: true,
                ..
            } => {
                let low = self.map_index(start.min(end))?;
                let high = start.max(end);
                let high = if high >= *first {
                    self.map_index(high).unwrap_or(self.limit())
                } else {
                    high
                };
                if start <= end {
                    Some((low, high))
                } else {
                    Some((high, low))
                }
            }
            Self::Columns {
                first,
                last,
                insert: false,
                ..
            } => {
                let low = start.min(end);
                let high = start.max(end);
                let low = if (*first..=*last).contains(&low) {
                    last + 1
                } else {
                    low
                };
                let high = if (*first..=*last).contains(&high) {
                    first - 1
                } else {
                    high
                };
                if low > high {
                    return None;
                }
                let bounds = (self.map_index(low)?, self.map_index(high)?);
                if start <= end {
                    Some(bounds)
                } else {
                    Some((bounds.1, bounds.0))
                }
            }
        }
    }

    fn map_range(&self, start: i32, end: i32) -> Option<(i32, i32)> {
        let (mut first, mut last) = self.map_physical_range(start, end)?;
        if matches!(
            self,
            Self::Delete(_)
                | Self::ReplaceSummaryRows { .. }
                | Self::TableRows { .. }
                | Self::Columns { insert: false, .. }
        ) && start != end
        {
            let limit = self.limit();
            if start == limit {
                first = limit;
            }
            if end == limit {
                last = limit;
            }
        }
        Some((first, last))
    }

    fn applies_to_column(&self, col: i32) -> bool {
        match self {
            Self::TableRows { left, right, .. } | Self::TableInsert { left, right, .. } => {
                (*left..=*right).contains(&col)
            }
            _ => true,
        }
    }

    pub(crate) fn map_reference_range(
        &self,
        rows: (i32, i32),
        columns: (i32, i32),
        full_axis: bool,
    ) -> Option<((i32, i32), (i32, i32))> {
        if let Self::TableRows { left, right, .. } | Self::TableInsert { left, right, .. } = self {
            let low = columns.0.min(columns.1);
            let high = columns.0.max(columns.1);
            if low < *left || high > *right {
                if low == 1 && high == LAST_COLUMN {
                    return Some((rows, columns));
                }
                // Excel leaves a rectangular reference that straddles the band in
                // place, except for a single deleted row with only one side left.
                if let Self::TableRows { rows: deleted, .. } = self
                    && rows.0 == rows.1
                    && deleted.is_removed(rows.0)
                    && low <= *right
                    && high >= *left
                {
                    let remaining = if low < *left && high <= *right {
                        (low, left - 1)
                    } else if low >= *left && high > *right {
                        (right + 1, high)
                    } else {
                        (low, high)
                    };
                    return Some((
                        rows,
                        if columns.0 <= columns.1 {
                            remaining
                        } else {
                            (remaining.1, remaining.0)
                        },
                    ));
                }
                return Some((rows, columns));
            }
        }
        if full_axis {
            return Some((rows, columns));
        }
        if let Self::ReplaceSummaryRows {
            deleted, summaries, ..
        } = self
            && rows.0 == rows.1
            && deleted.is_removed(rows.0)
        {
            // A reference confined to a single summary can follow it as a rectangle.
            // Wider, mixed detail/summary ranges retain the normal row-edit semantics.
            let &(row, first) = summaries.get(&(rows.0, columns.0))?;
            let delta = first - columns.0;
            return (columns.0.min(columns.1)..=columns.0.max(columns.1))
                .all(|col| summaries.get(&(rows.0, col)) == Some(&(row, col + delta)))
                .then_some(((row, row), (first, columns.1 + delta)));
        }
        if self.is_column_edit() {
            Some((rows, self.map_range(columns.0, columns.1)?))
        } else {
            Some((self.map_range(rows.0, rows.1)?, columns))
        }
    }

    fn map_formula_reference(&self, sheet: u32, row: i32, col: i32) -> Option<(i32, i32)> {
        if sheet != self.sheet() || !self.applies_to_column(col) {
            return Some((row, col));
        }
        if let Self::ReplaceSummaryRows { summaries, .. } = self
            && let Some(&target) = summaries.get(&(row, col))
        {
            return Some(target);
        }
        if self.is_column_edit() {
            Some((row, self.map_index(col)?))
        } else {
            Some((self.map_index(row)?, col))
        }
    }

    pub(crate) fn map_cell(&self, sheet: u32, row: i32, col: i32) -> Option<(i32, i32)> {
        if sheet != self.sheet() || !self.applies_to_column(col) {
            return Some((row, col));
        }
        if let Self::Delete(rows) | Self::TableRows { rows, .. } = self
            && rows
                .placeholder
                .is_some_and(|(first, (left, right))| row == first && (left..=right).contains(&col))
        {
            return None;
        }
        if self.is_column_edit() {
            Some((row, self.map_index(col)?))
        } else {
            Some((self.map_index(row)?, col))
        }
    }

    pub(crate) fn map_merged_cell(&self, merged: MergedCell) -> Result<Option<MergedCell>> {
        if let Self::Delete(rows) | Self::TableRows { rows, .. } = self
            && let Some((row, (left, right))) = rows.placeholder
            && merged.intersects(row, left, right - left + 1, 1)
        {
            return Err("A edição atingiria uma mesclagem na linha modelo da tabela.".into());
        }
        let band = match self {
            Self::TableRows { left, right, .. } | Self::TableInsert { left, right, .. } => {
                if merged.last_column() < *left || merged.column > *right {
                    return Ok(Some(merged));
                }
                Some((*left, *right))
            }
            _ => None,
        };
        let column_edit = self.is_column_edit();
        let (first, last) = if column_edit {
            (merged.column, merged.last_column())
        } else {
            (merged.row, merged.last_row())
        };
        if matches!(
            self,
            Self::Insert { .. }
                | Self::InsertAt { .. }
                | Self::ReplaceSummaryRows { .. }
                | Self::TableInsert { .. }
                | Self::Columns { insert: true, .. }
        ) && self.map_index(last).is_none()
        {
            return Err("A inserção deslocaria uma mesclagem para além da grade.".into());
        }
        let mapped = self.map_physical_range(first, last);
        // Moving only the columns inside the band would split the merged rectangle.
        if band.is_some_and(|(left, right)| merged.column < left || merged.last_column() > right)
            && mapped != Some((first, last))
        {
            return Err("A edição deslocaria apenas parte de uma célula mesclada.".into());
        }
        Ok(mapped
            .map(|(first, last)| {
                if column_edit {
                    MergedCell {
                        column: first,
                        width: last - first + 1,
                        ..merged
                    }
                } else {
                    MergedCell {
                        row: first,
                        height: last - first + 1,
                        ..merged
                    }
                }
            })
            .filter(|merged| merged.width > 1 || merged.height > 1))
    }
}

struct FormulaChange {
    sheet: u32,
    before: (i32, i32),
    after: (i32, i32),
    original: Cell,
    replacement: Node,
    updated: Option<Cell>,
}

struct DataTableSpillChange {
    sheet: u32,
    before: (i32, i32),
    after: (i32, i32),
    old_anchor: (i32, i32),
    new_anchor: (i32, i32),
}

struct DefinedNameChange {
    index: usize,
    original: String,
    replacement: String,
}

fn prepare_defined_names(
    book: &Book,
    transform: &GridTransform<'_>,
) -> Result<Vec<DefinedNameChange>> {
    if book.workbook.defined_names.is_empty() {
        return Ok(Vec::new());
    }
    let worksheets = book.workbook.get_worksheet_names();
    let context = CellReferenceRC {
        sheet: worksheets.first().cloned().ok_or("Pasta sem planilhas.")?,
        row: 1,
        column: 1,
    };
    let mut parser = new_parser_english(
        worksheets,
        book.workbook.get_defined_names_with_scope(),
        book.workbook.tables.clone(),
    );
    let mut edits = Vec::new();
    for (index, name) in book.workbook.defined_names.iter().enumerate() {
        if name.has_broken_reference() {
            continue;
        }
        let original = name.formula.trim();
        let body = original.strip_prefix('=').unwrap_or(original);
        let node = parser.parse(body, &context);
        let anchor = match &node {
            Node::ReferenceKind {
                sheet_name: Some(anchor),
                absolute_row: true,
                absolute_column: true,
                ..
            }
            | Node::RangeKind {
                sheet_name: Some(anchor),
                absolute_row1: true,
                absolute_column1: true,
                absolute_row2: true,
                absolute_column2: true,
                ..
            } => anchor,
            Node::NumberKind(_)
            | Node::BooleanKind(_)
            | Node::StringKind(_)
            | Node::ErrorKind(_)
            | Node::DefinedNameKind(_)
            | Node::TableNameKind(_)
            | Node::StructuredReferenceKind { .. } => continue,
            _ => {
                return Err(format!(
                    "O nome \"{}\" precisa apontar para uma célula ou um intervalo absoluto em uma aba para esta operação.",
                    name.name
                ));
            }
        };
        let mut shifted = node.clone();
        rewrite(&mut shifted, (1, 1), (1, 1), transform)?;
        if shifted == node {
            continue;
        }
        let replacement = if matches!(shifted, Node::ErrorKind(Error::REF)) {
            format!("{}!#REF!", quote_name(anchor))
        } else {
            to_excel_string(&shifted, &context)
        };
        let prefix = if original.starts_with('=') { "=" } else { "" };
        edits.push(DefinedNameChange {
            index,
            original: name.formula.clone(),
            replacement: format!("{prefix}{replacement}"),
        });
    }
    Ok(edits)
}

#[derive(Default)]
pub(crate) struct FormulaEdits {
    changes: Vec<FormulaChange>,
    data_table_spills: Vec<DataTableSpillChange>,
    names: Vec<DefinedNameChange>,
    conditional: Vec<conditional::ConditionalEdit>,
    recalculate: bool,
    cached_row_updates: Option<Vec<(u32, i32, i32)>>,
}

/// References known to retain their stored offsets when whole rows are deleted.
/// Other templates still use the coordinate-based rewrite for each formula cell.
struct WholeRowReferences {
    affected_sheet: u32,
    formula_sheet: u32,
    first_deleted: i32,
}

impl WholeRowReferences {
    fn unaffected(&self, node: &Node) -> bool {
        let stationary = self.formula_sheet != self.affected_sheet;
        match node {
            Node::ReferenceKind {
                sheet_index,
                absolute_row,
                row,
                ..
            } => {
                if *sheet_index != self.affected_sheet {
                    stationary || *absolute_row
                } else if *absolute_row {
                    *row < self.first_deleted
                } else {
                    !stationary && *row == 0
                }
            }
            Node::RangeKind {
                sheet_index,
                absolute_row1,
                absolute_row2,
                row1,
                row2,
                ..
            } => {
                let fixed = *absolute_row1 && *absolute_row2;
                if *sheet_index != self.affected_sheet {
                    stationary || fixed
                } else if fixed {
                    (*row1, *row2) == (1, LAST_ROW) || (*row1).max(*row2) < self.first_deleted
                } else {
                    // Both ends move with the origin. Mixed endpoints still
                    // need the rewrite, including ranges reaching the last row.
                    !stationary && !*absolute_row1 && !*absolute_row2 && (*row1, *row2) == (0, 0)
                }
            }
            Node::OpConcatenateKind { left, right }
            | Node::OpSumKind { left, right, .. }
            | Node::OpProductKind { left, right, .. }
            | Node::OpPowerKind { left, right }
            | Node::CompareKind { left, right, .. } => {
                self.unaffected(left) && self.unaffected(right)
            }
            Node::FunctionKind { args, .. } => args.iter().all(|arg| self.unaffected(arg)),
            Node::UnaryKind { right, .. } | Node::ImplicitIntersection { child: right, .. } => {
                self.unaffected(right)
            }
            Node::BooleanKind(_)
            | Node::NumberKind(_)
            | Node::StringKind(_)
            | Node::TableNameKind(_)
            | Node::DefinedNameKind(_)
            | Node::StructuredReferenceKind { .. }
            | Node::WrongReferenceKind { .. }
            | Node::WrongRangeKind { .. }
            | Node::ErrorKind(_)
            | Node::EmptyArgKind => true,
            _ => false,
        }
    }
}

impl FormulaEdits {
    pub fn prepare(book: &Book, transform: &GridTransform<'_>) -> Result<Self> {
        let names = prepare_defined_names(book, transform)?;
        let conditional = conditional::prepare(book, transform)?;
        let locale = get_locale(&book.get_locale())?;
        let language = get_language(&book.get_language())?;
        let mut parser = Parser::new(
            book.workbook
                .worksheets
                .iter()
                .map(|sheet| sheet.name.clone())
                .collect(),
            book.workbook.get_defined_names_with_scope(),
            book.workbook.tables.clone(),
            locale,
            language,
        );
        let mut changes = Vec::new();
        let mut data_table_spills = Vec::new();
        let mut recalculate = book.has_conditional_rules();
        let first_deleted = match transform {
            GridTransform::Delete(rows) if rows.placeholder.is_none() => {
                rows.blocks.first().map(|&(first, _)| first)
            }
            _ => None,
        };
        for (sheet, worksheet) in book.workbook.worksheets.iter().enumerate() {
            if worksheet.shared_formulas.is_empty() {
                continue;
            }
            recalculate = true;
            let sheet = sheet as u32;
            let templates = book.parsed_formulas.get(sheet as usize);
            let unchanged = first_deleted
                .zip(templates)
                .map(|(first_deleted, templates)| {
                    let references = WholeRowReferences {
                        affected_sheet: transform.sheet(),
                        formula_sheet: sheet,
                        first_deleted,
                    };
                    templates
                        .iter()
                        .map(|(node, _)| references.unaffected(node))
                        .collect::<Vec<_>>()
                });
            for (row, column, cell) in worksheet.sheet_data.calculation_cells() {
                if let Cell::CellFormula { f, .. } = cell
                    && unchanged.as_ref().and_then(|items| items.get(*f as usize)) == Some(&true)
                {
                    continue;
                }
                let Some(destination) = transform.map_cell(sheet, row, column) else {
                    continue;
                };
                if let Cell::SpillCell { a, .. } = cell
                    && book.data_table_at(sheet, (row, column)).is_some()
                {
                    let new_anchor = transform
                        .map_cell(sheet, a.0, a.1)
                        .ok_or("A alteração separaria os resultados da Tabela de Dados.")?;
                    if new_anchor != *a {
                        data_table_spills.push(DataTableSpillChange {
                            sheet,
                            before: (row, column),
                            after: destination,
                            old_anchor: *a,
                            new_anchor,
                        });
                    }
                    continue;
                }
                let f = cell.get_formula().ok_or(
                    "A edição de linhas e colunas exige fórmulas escalares, sem matrizes.",
                )?;
                let (original, _) = templates
                    .and_then(|formulas| formulas.get(f as usize))
                    .ok_or("Fórmula original ausente.")?;
                let context = CellReferenceRC {
                    sheet: worksheet.name.clone(),
                    row: destination.0,
                    column: destination.1,
                };
                let body = if let Cell::ArrayFormula { .. } = cell {
                    let table = DataTableDefinition::from_formula(original).ok_or(
                        "A edição de linhas e colunas exige fórmulas escalares, sem matrizes.",
                    )?;
                    let map = |input| match input {
                        DataTableInput::Cell(r, c) => transform
                            .map_cell(sheet, r, c)
                            .map_or(DataTableInput::Deleted, |(r, c)| DataTableInput::Cell(r, c)),
                        other => other,
                    };
                    let updated = DataTableDefinition {
                        row: map(table.row),
                        column: map(table.column),
                    };
                    if updated == table {
                        continue;
                    }
                    let separator = if locale.numbers.symbols.decimal == "." {
                        ','
                    } else {
                        ';'
                    };
                    updated.formula(separator)[1..].to_owned()
                } else {
                    let mut shifted = original.as_ref().clone();
                    rewrite(&mut shifted, (row, column), destination, transform)?;
                    if &shifted == original.as_ref() {
                        continue;
                    }
                    to_localized_string(&shifted, &context, locale, language)
                };
                let replacement = parser.parse(&body, &context);
                if matches!(replacement, Node::ParseErrorKind { .. }) {
                    return Err(format!(
                        "Não foi possível reescrever a fórmula em {}.",
                        worksheet.name
                    ));
                }
                changes.push(FormulaChange {
                    sheet,
                    before: (row, column),
                    after: destination,
                    original: cell.clone(),
                    replacement,
                    updated: None,
                });
            }
        }
        Ok(Self {
            changes,
            data_table_spills,
            names,
            conditional,
            recalculate,
            cached_row_updates: None,
        })
    }

    pub fn prepare_cached_row_updates(&mut self, book: &Book, deleted: &DeletedRows<'_>) {
        if self.recalculate
            && self.names.is_empty()
            && self.conditional.is_empty()
            && deleted.placeholder.is_none()
        {
            self.cached_row_updates = book.cached_formulas_affected_by_row_deletion(
                deleted.sheet,
                deleted.removed,
                deleted.offsets,
            );
        }
    }

    pub fn apply(&mut self, model: &mut Model<'static>, undo: bool) -> Result<()> {
        self.apply_changes(model, undo)?;
        if let Some(dirty) = self.cached_row_updates.take() {
            model.evaluate_cached_scalar_changes(&dirty);
        } else if self.recalculate {
            model.evaluate();
        }
        Ok(())
    }

    pub(crate) fn apply_changes(&mut self, model: &mut Model<'static>, undo: bool) -> Result<()> {
        for change in &mut self.changes {
            if undo || change.updated.is_some() {
                let ((row, column), cell) = if undo {
                    (change.before, &change.original)
                } else {
                    (change.after, change.updated.as_ref().unwrap())
                };
                model.workbook.worksheets[change.sheet as usize]
                    .sheet_data
                    .set_cell(row, column, cell.clone());
            } else {
                let index =
                    model.register_shared_formula(change.sheet, change.replacement.clone())?;
                let worksheet = model.workbook.worksheet_mut(change.sheet)?;
                if self.cached_row_updates.is_some()
                    || matches!(change.original, Cell::ArrayFormula { .. })
                {
                    let mut cached = change.original.clone();
                    if let Cell::CellFormula { f, .. } | Cell::ArrayFormula { f, .. } = &mut cached
                    {
                        *f = index;
                    }
                    worksheet
                        .sheet_data
                        .set_cell(change.after.0, change.after.1, cached);
                } else {
                    worksheet.set_cell_with_formula(
                        change.after.0,
                        change.after.1,
                        index,
                        change.original.get_style(),
                    )?;
                }
                change.updated = worksheet
                    .sheet_data
                    .cell(change.after.0, change.after.1)
                    .map(|cell| cell.into_owned());
            }
        }
        for change in &self.data_table_spills {
            let ((row, column), anchor) = if undo {
                (change.before, change.old_anchor)
            } else {
                (change.after, change.new_anchor)
            };
            if let Some(Cell::SpillCell { a, .. }) = model.workbook.worksheets
                [change.sheet as usize]
                .sheet_data
                .cell_mut(row, column)
            {
                *a = anchor;
            }
        }
        if !self.names.is_empty() {
            for change in &self.names {
                let formula = if undo {
                    &change.original
                } else {
                    &change.replacement
                };
                model.workbook.defined_names[change.index]
                    .formula
                    .clone_from(formula);
            }
            model.refresh_defined_name_formulas();
        }
        for edit in &self.conditional {
            let rules = if undo { &edit.original } else { &edit.updated };
            model.workbook.worksheets[edit.sheet as usize]
                .conditional_formatting
                .clone_from(rules);
        }
        Ok(())
    }

    pub fn restore_after_failed_edit(&self, model: &mut Model<'static>) {
        for change in &self.changes {
            model.workbook.worksheets[change.sheet as usize]
                .sheet_data
                .set_cell(change.after.0, change.after.1, change.original.clone());
        }
    }
}

pub(crate) fn rewrite_table_templates(
    book: &Book,
    table: &crate::xlsx_filter::SavedTable,
    sheet: u32,
    limits: &TableLimits,
    calculated: &GridTransform<'_>,
    totals: &GridTransform<'_>,
) -> Result<Option<String>> {
    let mut parser = None;
    let name = &book.workbook.worksheets[sheet as usize].name;
    table.map_column_formulas(|index, kind, formula| {
        let column = limits.area.left + index as i32;
        let (anchor, destination, transform) = match kind {
            TableFormulaKind::Calculated => {
                let headers = book.workbook.tables[&limits.name].header_row_count as i32;
                let anchor = (limits.area.top + headers, column);
                let (top, _) = calculated
                    .map_cell(sheet, limits.area.top, column)
                    .ok_or("O início da tabela deve ser preservado.")?;
                (anchor, (top + headers, column), calculated)
            }
            TableFormulaKind::Totals if limits.area.bottom > limits.body_bottom => {
                let anchor = (limits.area.bottom, column);
                let destination = totals
                    .map_cell(sheet, anchor.0, column)
                    .ok_or("A linha de totais deve ser preservada.")?;
                (anchor, destination, totals)
            }
            TableFormulaKind::Totals => return Ok(None),
        };
        let context = CellReferenceRC {
            sheet: name.clone(),
            row: anchor.0,
            column: anchor.1,
        };
        let body = formula.strip_prefix('=').unwrap_or(formula);
        let parser = parser.get_or_insert_with(|| {
            new_parser_english(
                book.workbook
                    .worksheets
                    .iter()
                    .map(|sheet| sheet.name.clone())
                    .collect(),
                book.workbook.get_defined_names_with_scope(),
                book.workbook.tables.clone(),
            )
        });
        let original = parser.parse(body, &context);
        let mut replacement = original.clone();
        rewrite(&mut replacement, anchor, destination, transform)?;
        if replacement == original && anchor == destination {
            return Ok(None);
        }
        let after = CellReferenceRC {
            row: destination.0,
            column: destination.1,
            ..context
        };
        let result = to_excel_string(&replacement, &after);
        Ok((result != body).then_some(result))
    })
}

pub(crate) fn rewrite(
    node: &mut Node,
    before: (i32, i32),
    after: (i32, i32),
    transform: &GridTransform<'_>,
) -> Result<()> {
    let absolute = |index, fixed, anchor| if fixed { index } else { anchor + index };
    let relative = |index, fixed, anchor| if fixed { index } else { index - anchor };
    match node {
        Node::ReferenceKind {
            sheet_index,
            absolute_row,
            absolute_column,
            row,
            column,
            ..
        } => {
            let original_row = absolute(*row, *absolute_row, before.0);
            let original_col = absolute(*column, *absolute_column, before.1);
            let mapped = transform.map_formula_reference(*sheet_index, original_row, original_col);
            if let Some((mapped_row, mapped_col)) = mapped {
                *row = relative(mapped_row, *absolute_row, after.0);
                *column = relative(mapped_col, *absolute_column, after.1);
            } else {
                if matches!(transform, GridTransform::TableRows { protect: true, .. }) {
                    return Err("Uma fórmula usa um endereço da linha de totais. Use uma referência estruturada a #Totals antes de ocultá-la.".into());
                }
                *node = Node::ErrorKind(Error::REF);
            }
        }
        Node::RangeKind {
            sheet_index,
            absolute_row1,
            row1,
            absolute_row2,
            row2,
            absolute_column1,
            absolute_column2,
            column1,
            column2,
            ..
        } => {
            let rows = (
                absolute(*row1, *absolute_row1, before.0),
                absolute(*row2, *absolute_row2, before.0),
            );
            let columns = (
                absolute(*column1, *absolute_column1, before.1),
                absolute(*column2, *absolute_column2, before.1),
            );
            if let GridTransform::TableRows {
                rows: removed,
                left,
                right,
                protect: true,
            } = transform
                && *sheet_index == transform.sheet()
                && columns.0.min(columns.1) <= *right
                && columns.0.max(columns.1) >= *left
                && let Some(&(first, last)) = removed.blocks.first()
                && rows.0.min(rows.1) <= last
                && rows.0.max(rows.1) >= first
            {
                return Err("Uma fórmula usa um intervalo que inclui a linha de totais. Use uma referência estruturada a #Totals antes de ocultá-la.".into());
            }
            // Whole-column and whole-row references have fixed grid boundaries.
            let full_rows = *absolute_row1 && *absolute_row2 && rows == (1, LAST_ROW);
            let full_columns =
                *absolute_column1 && *absolute_column2 && columns == (1, LAST_COLUMN);
            let full_axis = if transform.is_column_edit() {
                full_columns
            } else {
                full_rows
            };
            let mapped = if *sheet_index == transform.sheet() {
                transform.map_reference_range(rows, columns, full_axis)
            } else {
                Some((rows, columns))
            };
            if let Some(((first_row, last_row), (first_col, last_col))) = mapped {
                *row1 = relative(first_row, *absolute_row1, after.0);
                *row2 = relative(last_row, *absolute_row2, after.0);
                *column1 = relative(first_col, *absolute_column1, after.1);
                *column2 = relative(last_col, *absolute_column2, after.1);
            } else {
                if matches!(transform, GridTransform::TableRows { protect: true, .. }) {
                    return Err("Uma fórmula usa um endereço da linha de totais. Use uma referência estruturada a #Totals antes de ocultá-la.".into());
                }
                *node = Node::ErrorKind(Error::REF);
            }
        }
        Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            rewrite(left, before, after, transform)?;
            rewrite(right, before, after, transform)?;
        }
        Node::FunctionKind { args, .. } => {
            for arg in args {
                rewrite(arg, before, after, transform)?;
            }
        }
        Node::UnaryKind { right, .. } | Node::ImplicitIntersection { child: right, .. } => {
            rewrite(right, before, after, transform)?;
        }
        Node::BooleanKind(_)
        | Node::NumberKind(_)
        | Node::StringKind(_)
        | Node::TableNameKind(_)
        | Node::DefinedNameKind(_)
        | Node::StructuredReferenceKind { .. }
        | Node::WrongReferenceKind { .. }
        | Node::WrongRangeKind { .. }
        | Node::ErrorKind(_)
        | Node::EmptyArgKind => {}
        _ => {
            return Err(
                "Uma fórmula usa referências que a edição de linhas e colunas ainda não pode atualizar."
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_templates_match_coordinate_rewrites_after_deletion() {
        let sheets = vec!["Dados".to_owned(), "Apoio".to_owned()];
        let mut parser = new_parser_english(sheets.clone(), Vec::new(), Default::default());
        let removed = [false, false, false, false, true, false, false, true, false];
        let offsets: Vec<_> = removed
            .iter()
            .scan(0, |count, &removed| {
                *count += i32::from(removed);
                Some(*count)
            })
            .collect();
        let deleted = DeletedRows::new(0, &removed, &offsets, 2);
        let transform = GridTransform::Delete(&deleted);
        for (sheet, row, formula, stable) in [
            (0, 8, "SUM(B8:D8)+$A$1", true),
            (0, 8, "Apoio!$A$2+A8", true),
            (0, 8, "Apoio!A8+A8", false),
            (0, 8, "SUM(B7:B8)", false),
            (0, 8, "SUM(B:B)", true),
            (1, 8, "SUM(Dados!B:B)+Apoio!$C$9", true),
            (1, 8, "SUM(Dados!$B$2:D$3)", true),
            (1, 8, "Dados!$B$7", false),
            (0, LAST_ROW, "SUM($B$2:B1048576)", false),
        ] {
            let column = 5;
            let context = CellReferenceRC {
                sheet: sheets[sheet as usize].clone(),
                row,
                column,
            };
            let original = parser.parse(formula, &context);
            let after = transform.map_cell(sheet, row, column).unwrap();
            let references = WholeRowReferences {
                affected_sheet: 0,
                formula_sheet: sheet,
                first_deleted: 4,
            };
            assert_eq!(references.unaffected(&original), stable, "{formula}");
            let mut rewritten = original.clone();
            rewrite(&mut rewritten, (row, column), after, &transform).unwrap();
            if stable {
                assert_eq!(rewritten, original, "{formula}");
            } else {
                assert_ne!(rewritten, original, "{formula}");
            }
        }
    }
}
