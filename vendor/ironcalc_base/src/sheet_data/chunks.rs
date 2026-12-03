//! The rows of a sheet, by position: chunks of consecutive rows, allocated as
//! they are needed.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use bitcode::{Decode, Encode};

use super::row::Row;
use crate::constants::LAST_ROW;
use crate::types::{Cell, FormulaValue};

const CHUNK_BITS: u32 = 10;
const CHUNK_ROWS: usize = 1 << CHUNK_BITS;
const CHUNK_MASK: usize = CHUNK_ROWS - 1;

/// The cells of a worksheet, by row and column. Both are 1-indexed.
///
/// A row can exist without cells: `set_row` with no cells creates one. The xlsx
/// importer does that for rows that carry a height or a style and nothing
/// else, and the exporter writes a `<row>` element for every row that exists
/// here, so such rows survive a round trip. Removing the last cell of a row
/// with `remove_cell` removes the row.
///
/// Rows outside the sheet, below 1 or beyond the last row, cannot hold cells:
/// writing to them does nothing and reading them finds nothing.
#[derive(Encode, Decode, Debug, Clone, Default)]
pub struct SheetData {
    /// `chunks[i]` holds rows `i * CHUNK_ROWS ..`, if any of them exists.
    chunks: Vec<Option<Arc<Chunk>>>,
    /// How many rows exist.
    row_count: usize,
}

/// Rows held outside the grid, with their original positions and storage.
#[derive(Default)]
pub struct DetachedRows(Vec<(i32, Row)>);

/// Cached scalar formula locations translated to the compacted row numbers.
pub struct CompactedFormulaSpans(Vec<Vec<FormulaSpan>>);

#[derive(Encode, Decode, Debug, Clone)]
struct Chunk {
    /// Always `CHUNK_ROWS` long.
    rows: Vec<Option<Row>>,
    /// How many of them exist. A chunk with none is freed.
    used: usize,
    #[bitcode(skip)]
    formula_spans: OnceLock<Option<Vec<FormulaSpan>>>,
    #[bitcode(skip)]
    numeric_columns: OnceLock<Arc<Vec<(i32, Box<[ProjectedNumber]>)>>>,
}

/// Consecutive scalar formulas using the same template in one column.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FormulaSpan {
    pub template: usize,
    pub column: i32,
    first: i32,
    last: i32,
}

/// Compact read-only values for columns repeatedly walked by aggregations.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ProjectedNumber {
    Value(f64),
    NestedSubtotal(f64),
    Ignored,
    Lookup,
}

pub(crate) struct NumericColumn<'a> {
    chunks: Vec<Option<&'a [ProjectedNumber]>>,
}

impl NumericColumn<'_> {
    #[inline]
    pub(crate) fn get(&self, row: i32) -> ProjectedNumber {
        if let Some((chunk, offset)) = locate(row) {
            if let Some(Some(values)) = self.chunks.get(chunk) {
                return values[offset];
            }
        }
        ProjectedNumber::Lookup
    }
}

impl FormulaSpan {
    pub(crate) fn rows(self, base: i32) -> (i32, i32) {
        (base + self.first, base + self.last)
    }
}

impl Chunk {
    fn new() -> Self {
        let mut rows = Vec::new();
        rows.resize_with(CHUNK_ROWS, || None);
        Chunk {
            rows,
            used: 0,
            formula_spans: OnceLock::new(),
            numeric_columns: OnceLock::new(),
        }
    }

    fn scalar_formula_spans(&self) -> Option<&[FormulaSpan]> {
        self.formula_spans
            .get_or_init(|| {
                let mut spans: Vec<FormulaSpan> = Vec::new();
                let mut last_span = HashMap::new();
                for (row, cells) in self.rows.iter().enumerate() {
                    let Some(Row::Cells(cells)) = cells else {
                        continue;
                    };
                    let row = row as i32;
                    for (column, cell) in cells {
                        let template = match cell {
                            Cell::CellFormula { f, v, .. }
                                if !matches!(v, FormulaValue::Unevaluated) =>
                            {
                                usize::try_from(*f).ok()?
                            }
                            Cell::CellFormula { .. }
                            | Cell::ArrayFormula { .. }
                            | Cell::SpillCell { .. } => return None,
                            _ => continue,
                        };
                        let index = last_span.entry((template, *column)).or_insert(spans.len());
                        if let Some(span) =
                            spans.get_mut(*index).filter(|span| span.last + 1 == row)
                        {
                            span.last = row;
                        } else {
                            *index = spans.len();
                            spans.push(FormulaSpan {
                                template,
                                column: *column,
                                first: row,
                                last: row,
                            });
                        }
                    }
                }
                Some(spans)
            })
            .as_deref()
    }

    fn edit(chunk: &mut Arc<Self>) -> &mut Self {
        let chunk = Arc::make_mut(chunk);
        chunk.formula_spans.take();
        chunk.numeric_columns.take();
        chunk
    }
}

/// The chunk and the place in it of a row, if the row is within the sheet.
#[inline]
fn locate(row: i32) -> Option<(usize, usize)> {
    if !(1..=LAST_ROW).contains(&row) {
        return None;
    }
    let row = row as usize;
    Some((row >> CHUNK_BITS, row & CHUNK_MASK))
}

impl SheetData {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(super) fn row(&self, row: i32) -> Option<&Row> {
        let (chunk, index) = locate(row)?;
        self.chunks.get(chunk)?.as_ref()?.rows[index].as_ref()
    }

    #[inline]
    fn row_mut(&mut self, row: i32) -> Option<&mut Row> {
        let (chunk, index) = locate(row)?;
        Chunk::edit(self.chunks.get_mut(chunk)?.as_mut()?).rows[index].as_mut()
    }

    /// The row, created if it does not exist. `None` outside the sheet.
    fn row_or_insert(&mut self, row: i32) -> Option<&mut Row> {
        let (chunk, index) = locate(row)?;
        if chunk >= self.chunks.len() {
            self.chunks.resize_with(chunk + 1, || None);
        }
        let chunk = Chunk::edit(self.chunks[chunk].get_or_insert_with(|| Arc::new(Chunk::new())));
        if chunk.rows[index].is_none() {
            chunk.rows[index] = Some(Row::default());
            chunk.used += 1;
            self.row_count += 1;
        }
        chunk.rows[index].as_mut()
    }

    /// Every row that exists with its number, in ascending order.
    fn rows_in_order(&self) -> impl Iterator<Item = (i32, &Row)> {
        self.rows_in_order_between(1, LAST_ROW)
    }

    fn rows_in_order_between(&self, first: i32, last: i32) -> impl Iterator<Item = (i32, &Row)> {
        let first = first.max(1) as usize;
        let last = last.clamp(0, LAST_ROW) as usize;
        self.chunks
            .iter()
            .enumerate()
            .take((last >> CHUNK_BITS) + 1)
            .skip(first >> CHUNK_BITS)
            .filter_map(|(chunk_index, chunk)| Some((chunk_index, chunk.as_ref()?)))
            .flat_map(move |(chunk_index, chunk)| {
                let base = chunk_index << CHUNK_BITS;
                let start = first.saturating_sub(base);
                let end = (last + 1 - base).min(CHUNK_ROWS);
                chunk
                    .rows
                    .get(start..end)
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, row)| {
                        let number = base + start + index;
                        Some((number as i32, row.as_ref()?))
                    })
            })
    }

    /// The cell at a position, if there is one.
    #[inline]
    pub fn cell(&self, row: i32, column: i32) -> Option<Cow<'_, Cell>> {
        self.row(row)?.get(column)
    }

    /// The cell at a position, to be changed in place.
    pub fn cell_mut(&mut self, row: i32, column: i32) -> Option<&mut Cell> {
        self.row_mut(row)?.get_mut(column)
    }

    /// Puts a cell at a position and returns the one that was there.
    pub fn set_cell(&mut self, row: i32, column: i32, cell: Cell) -> Option<Cell> {
        self.row_or_insert(row)?.insert(column, cell)
    }

    /// Removes the cell at a position and returns it.
    pub fn remove_cell(&mut self, row: i32, column: i32) -> Option<Cell> {
        let row_data = self.row_mut(row)?;
        let cell = row_data.remove(column)?;
        if row_data.is_empty() {
            self.remove_row(row);
        }
        Some(cell)
    }

    /// True if the sheet has no rows.
    pub fn is_empty(&self) -> bool {
        self.row_count == 0
    }

    /// Bounding rows and columns of the stored cells. Blank row records do not
    /// extend the data range, and each nonempty row already keeps its column order.
    pub(crate) fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let mut populated = self
            .rows_in_order()
            .filter_map(|(row, data)| data.column_bounds().map(|(left, right)| (row, left, right)));
        let (top, mut left, mut right) = populated.next()?;
        let mut bottom = top;
        for (row, first, last) in populated {
            bottom = row;
            left = left.min(first);
            right = right.max(last);
        }
        Some((top, left, bottom, right))
    }

    /// Renumbers formula templates when independent imported rows are combined.
    /// Returns false if a cell references a template outside the map.
    pub fn remap_imported_formulas(&mut self, indices: &[i32]) -> bool {
        for chunk in self.chunks.iter_mut().flatten() {
            for row in Chunk::edit(chunk).rows.iter_mut().flatten() {
                let Row::Cells(cells) = row else { continue };
                for (_, cell) in cells {
                    if let Cell::CellFormula { f, .. } | Cell::ArrayFormula { f, .. } = cell {
                        let Some(&index) = indices.get(*f as usize) else {
                            return false;
                        };
                        *f = index;
                    }
                }
            }
        }
        true
    }

    /// Resolves a detached text import's string indices and temporary date style.
    pub fn remap_imported_text(&mut self, shared_indices: &[i32], date_style: i32) {
        for chunk in self.chunks.iter_mut().flatten() {
            for row in Arc::make_mut(chunk).rows.iter_mut().flatten() {
                let Row::Cells(cells) = row else { continue };
                for (_, cell) in cells {
                    match cell {
                        Cell::SharedString { si, .. } => *si = shared_indices[*si as usize],
                        Cell::NumberCell { s, .. } if *s == -1 => *s = date_style,
                        _ => {}
                    }
                }
            }
        }
    }

    /// Moves independently read rows without copying cells. Overlapping rows
    /// signal an input that must be read as one ordered stream.
    pub fn append_imported_rows(&mut self, other: Self) -> bool {
        if self.chunks.len() < other.chunks.len() {
            self.chunks.resize_with(other.chunks.len(), || None);
        }
        for (index, incoming) in other.chunks.into_iter().enumerate() {
            let Some(incoming) = incoming else { continue };
            match self.chunks[index].as_mut() {
                Some(existing) => {
                    let existing = Chunk::edit(existing);
                    for (row, cells) in Arc::unwrap_or_clone(incoming).rows.into_iter().enumerate()
                    {
                        if let Some(cells) = cells {
                            if existing.rows[row].is_some() {
                                return false;
                            }
                            existing.rows[row] = Some(cells);
                            existing.used += 1;
                            self.row_count += 1;
                        }
                    }
                }
                None => {
                    self.row_count += incoming.used;
                    self.chunks[index] = Some(incoming);
                }
            }
        }
        true
    }

    /// Every cell of the sheet with its row and column, in natural order:
    /// by row, and within a row by column.
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32, Cow<'_, Cell>)> {
        self.rows_in_order().flat_map(|(row, row_data)| {
            row_data
                .iter()
                .map(move |(column, cell)| (row, column, cell))
        })
    }

    /// The stored cells inside the inclusive rectangle, in worksheet order.
    pub fn cells_in_rectangle(
        &self,
        first_row: i32,
        first_column: i32,
        last_row: i32,
        last_column: i32,
    ) -> impl Iterator<Item = (i32, i32, Cow<'_, Cell>)> {
        self.cells_in_rectangle_where(first_row, first_column, last_row, last_column, |_| true)
    }

    pub(crate) fn cells_in_rectangle_where(
        &self,
        first_row: i32,
        first_column: i32,
        last_row: i32,
        last_column: i32,
        include_row: impl Fn(i32) -> bool,
    ) -> impl Iterator<Item = (i32, i32, Cow<'_, Cell>)> {
        self.rows_in_order_between(first_row, last_row)
            .filter(move |(row, _)| include_row(*row))
            .flat_map(move |(row, data)| {
                data.iter_from(first_column)
                    .take_while(move |(column, _)| *column <= last_column)
                    .map(move |(column, cell)| (row, column, cell))
            })
    }

    /// Formula and spill records, with their row and column in worksheet order.
    pub fn calculation_cells(&self) -> impl Iterator<Item = (i32, i32, &Cell)> {
        self.calculation_cells_except_templates(&[])
    }

    /// Walks formula records, skipping cached scalar blocks whose templates
    /// all remain unchanged. Mixed or unavailable blocks still use the
    /// ordinary cell walk.
    pub fn calculation_cells_except_templates<'a>(
        &'a self,
        unchanged: &'a [bool],
    ) -> impl Iterator<Item = (i32, i32, &'a Cell)> + 'a {
        self.chunks
            .iter()
            .enumerate()
            .filter_map(move |(index, chunk)| {
                let chunk = chunk.as_ref()?;
                if !unchanged.is_empty()
                    && chunk.scalar_formula_spans().is_some_and(|spans| {
                        spans
                            .iter()
                            .all(|span| unchanged.get(span.template) == Some(&true))
                    })
                {
                    return None;
                }
                Some((index << CHUNK_BITS, chunk))
            })
            .flat_map(move |(base, chunk)| {
                chunk
                    .rows
                    .iter()
                    .enumerate()
                    .flat_map(move |(offset, row)| {
                        let cells = match row {
                            Some(Row::Cells(cells)) => cells.as_slice(),
                            _ => &[],
                        };
                        cells.iter().filter_map(move |(column, cell)| match cell {
                            Cell::CellFormula { f, .. }
                                if unchanged.get(*f as usize) == Some(&true) =>
                            {
                                None
                            }
                            Cell::CellFormula { .. }
                            | Cell::ArrayFormula { .. }
                            | Cell::SpillCell { .. } => {
                                Some(((base + offset) as i32, *column, cell))
                            }
                            _ => None,
                        })
                    })
            })
    }

    /// Projects a bounded set of columns used by large static aggregations.
    /// Editing a chunk drops its projections alongside its formula index.
    pub(crate) fn prepare_numeric_columns(&self, columns: &[i32], nested: &[bool]) {
        if columns.is_empty() {
            return;
        }
        for chunk in self.chunks.iter().flatten() {
            chunk.numeric_columns.get_or_init(|| {
                let mut projected: Vec<_> = columns
                    .iter()
                    .map(|&column| {
                        (
                            column,
                            vec![ProjectedNumber::Ignored; CHUNK_ROWS].into_boxed_slice(),
                        )
                    })
                    .collect();
                for (index, stored) in chunk.rows.iter().enumerate() {
                    let Some(row) = stored else { continue };
                    for (column, values) in &mut projected {
                        values[index] = match row.get(*column).as_deref() {
                            None | Some(Cell::EmptyCell { .. } | Cell::BooleanCell { .. }) => {
                                ProjectedNumber::Ignored
                            }
                            Some(Cell::NumberCell { v, .. }) => ProjectedNumber::Value(*v),
                            Some(Cell::CellFormula {
                                f,
                                v: FormulaValue::Number(v),
                                ..
                            }) => match nested.get(*f as usize) {
                                Some(true) => ProjectedNumber::NestedSubtotal(*v),
                                Some(false) => ProjectedNumber::Value(*v),
                                None => ProjectedNumber::Lookup,
                            },
                            Some(Cell::CellFormula {
                                v: FormulaValue::Text(_) | FormulaValue::Boolean(_),
                                ..
                            }) => ProjectedNumber::Ignored,
                            _ => ProjectedNumber::Lookup,
                        };
                    }
                }
                Arc::new(projected)
            });
        }
    }

    pub(crate) fn numeric_projection_bytes(&self, columns: usize) -> usize {
        self.chunks.iter().flatten().count()
            * CHUNK_ROWS
            * columns
            * std::mem::size_of::<ProjectedNumber>()
    }

    pub(crate) fn numeric_column(&self, column: i32) -> Option<NumericColumn<'_>> {
        let chunks = self
            .chunks
            .iter()
            .map(|chunk| {
                let columns = chunk.as_ref()?.numeric_columns.get()?;
                columns
                    .iter()
                    .find(|(index, _)| *index == column)
                    .map(|(_, values)| values.as_ref())
            })
            .collect::<Vec<_>>();
        chunks
            .iter()
            .any(Option::is_some)
            .then_some(NumericColumn { chunks })
    }

    /// Formula positions grouped by worksheet chunk. A chunk with arrays or
    /// missing cached results requires the general evaluator.
    pub(crate) fn scalar_formula_spans(
        &self,
    ) -> impl Iterator<Item = (i32, Option<&[FormulaSpan]>)> {
        self.chunks.iter().enumerate().filter_map(|(index, chunk)| {
            let chunk = chunk.as_ref()?;
            Some(((index << CHUNK_BITS) as i32, chunk.scalar_formula_spans()))
        })
    }

    /// The rows that exist, in ascending order.
    pub fn rows(&self) -> Vec<i32> {
        self.row_indices().collect()
    }

    /// The indices of stored rows, in ascending order.
    pub fn row_indices(&self) -> impl Iterator<Item = i32> + '_ {
        self.rows_in_order().map(|(row, _)| row)
    }

    /// Whether moving complete rows from `first` onwards can represent a move
    /// limited to the given columns. Every stored row must have cells.
    pub fn rows_fit_column_band(&self, first: i32, left: i32, right: i32) -> bool {
        self.rows_in_order().all(|(number, row)| {
            row.column_bounds()
                .is_some_and(|(start, end)| number < first || (left <= start && end <= right))
        })
    }

    /// The indices of rows with at least one cell in the indicated columns.
    pub fn row_indices_in_band(&self, left: i32, right: i32) -> impl Iterator<Item = i32> + '_ {
        self.rows_in_order()
            .filter_map(move |(index, row)| row.intersects_band(left, right).then_some(index))
    }

    /// True for a row explicitly stored without cells.
    pub fn has_empty_row(&self, row: i32) -> bool {
        self.row(row).is_some_and(Row::is_empty)
    }

    /// The columns of a row that have cells, in ascending order.
    pub fn columns_in_row(&self, row: i32) -> Vec<i32> {
        match self.row(row) {
            Some(row_data) => row_data.iter().map(|(column, _)| column).collect(),
            None => Vec::new(),
        }
    }

    /// The cells of a row with their column, in ascending order of column.
    pub fn cells_in_row(&self, row: i32) -> Vec<(i32, Cow<'_, Cell>)> {
        match self.row(row) {
            Some(row_data) => row_data.iter().collect(),
            None => Vec::new(),
        }
    }

    /// The cells of a row from `first_column` to `last_column`, both included,
    /// with their column, in ascending order of column. Reading a stretch of a
    /// row this way finds the row once, not once per cell.
    pub fn cells_in_row_between(
        &self,
        row: i32,
        first_column: i32,
        last_column: i32,
    ) -> impl Iterator<Item = (i32, Cow<'_, Cell>)> {
        self.row(row)
            .map(|row_data| row_data.iter_from(first_column))
            .into_iter()
            .flatten()
            .take_while(move |(column, _)| *column <= last_column)
    }

    /// The numbers of a row from `first_column` to `last_column`, both
    /// included, if the row holds them as numbers and nothing else, with none
    /// missing. `None` is no news about the row: its cells say what it holds.
    #[inline]
    pub fn numbers_in_row_between(
        &self,
        row: i32,
        first_column: i32,
        last_column: i32,
    ) -> Option<&[f64]> {
        match self.row(row)? {
            Row::Numbers {
                first_column: row_first_column,
                values,
                ..
            } => {
                let first = Row::offset(*row_first_column, values, first_column)?;
                let last = Row::offset(*row_first_column, values, last_column)?;
                values.get(first..=last)
            }
            Row::Cells(_) => None,
        }
    }

    /// Removes every cell of a row, and the row.
    pub fn remove_row(&mut self, row: i32) {
        self.take_row(row);
    }

    fn take_row(&mut self, row: i32) -> Option<Row> {
        let (chunk_index, index) = locate(row)?;
        let chunk = Chunk::edit(self.chunks.get_mut(chunk_index)?.as_mut()?);
        let stored = chunk.rows[index].take()?;
        chunk.used -= 1;
        self.row_count -= 1;
        if chunk.used == 0 {
            self.chunks[chunk_index] = None;
        }
        Some(stored)
    }

    /// Moves a stored row into a vacant position without unpacking its cells.
    pub fn move_row(&mut self, source: i32, target: i32) {
        if source == target || locate(target).is_none() {
            return;
        }
        if let Some(stored) = self.take_row(source) {
            let destination = self.row_or_insert(target).expect("validated row");
            debug_assert!(destination.is_empty());
            *destination = stored;
        }
    }

    /// Compacts rows into vacant positions, in ascending order, reusing
    /// each pair of backing chunks for all consecutive moves it contains.
    pub fn move_rows_up(&mut self, moves: &[(i32, i32)]) {
        let chunks = |&(source, target): &(i32, i32)| {
            (
                (source >> CHUNK_BITS) as usize,
                (target >> CHUNK_BITS) as usize,
            )
        };
        for group in moves.chunk_by(|a, b| chunks(a) == chunks(b)) {
            let (from, to) = chunks(&group[0]);
            assert!(to <= from);
            if from == to {
                let Some(slot) = self.chunks.get_mut(from).and_then(Option::as_mut) else {
                    continue;
                };
                let chunk = Chunk::edit(slot);
                for &(source, target) in group {
                    if let Some(row) = chunk.rows[source as usize & CHUNK_MASK].take() {
                        let destination = &mut chunk.rows[target as usize & CHUNK_MASK];
                        debug_assert!(destination.is_none());
                        *destination = Some(row);
                    }
                }
                continue;
            }
            if from >= self.chunks.len() {
                continue;
            }
            let (first, rest) = self.chunks.split_at_mut(from);
            let Some(source_slot) = rest[0].as_mut() else {
                continue;
            };
            let source = Chunk::edit(source_slot);
            let target = Chunk::edit(first[to].get_or_insert_with(|| Arc::new(Chunk::new())));
            for &(from_row, to_row) in group {
                if let Some(row) = source.rows[from_row as usize & CHUNK_MASK].take() {
                    let destination = &mut target.rows[to_row as usize & CHUNK_MASK];
                    debug_assert!(destination.is_none());
                    *destination = Some(row);
                    source.used -= 1;
                    target.used += 1;
                }
            }
            if source.used == 0 {
                rest[0] = None;
            }
        }
    }

    /// Translate warm formula indexes along with a whole-row deletion.
    /// Every survivor in a consecutive span is still consecutive afterwards.
    pub fn compacted_formula_spans(&self, offsets: &[i32]) -> Option<CompactedFormulaSpans> {
        let mut mapped = Vec::new();
        let &count = offsets.last()?;
        let through = |row: i32| offsets.get(row as usize).copied().unwrap_or(count);
        for (index, chunk) in self.chunks.iter().enumerate() {
            let Some(chunk) = chunk else { continue };
            // Unprepared chunks and arrays keep the usual index rebuild.
            let spans = chunk.formula_spans.get()?.as_ref()?;
            let base = (index << CHUNK_BITS) as i32;
            for &span in spans {
                let (first, last) = span.rows(base);
                let mut start = (first - through(first - 1)) as usize;
                let end = (last - through(last)) as usize;
                while start <= end {
                    let target = start >> CHUNK_BITS;
                    let stop = end.min((target << CHUNK_BITS) | CHUNK_MASK);
                    if mapped.len() <= target {
                        mapped.resize_with(target + 1, Vec::new);
                    }
                    mapped[target].push(FormulaSpan {
                        first: (start & CHUNK_MASK) as i32,
                        last: (stop & CHUNK_MASK) as i32,
                        ..span
                    });
                    start = stop + 1;
                }
            }
        }
        Some(CompactedFormulaSpans(mapped))
    }

    pub fn restore_compacted_formula_spans(
        &self,
        CompactedFormulaSpans(mut mapped): CompactedFormulaSpans,
    ) {
        mapped.resize_with(self.chunks.len(), Vec::new);
        for (chunk, spans) in self.chunks.iter().zip(mapped) {
            if let Some(chunk) = chunk {
                // Untouched chunks already carry their valid locations.
                let _ = chunk.formula_spans.set(Some(spans));
            }
        }
    }

    /// Backs up the given rows without changing their cell representation.
    pub fn detach_rows(&mut self, indices: &[i32], backup: &mut DetachedRows) {
        debug_assert!(backup.0.is_empty());
        backup.0.reserve(indices.len());
        // Whole-sheet edits commonly detach hundreds of rows from each
        // chunk. Acquire and invalidate that chunk once for the entire run.
        for group in indices.chunk_by(|a, b| a >> CHUNK_BITS == b >> CHUNK_BITS) {
            let chunk_index = (group[0] >> CHUNK_BITS) as usize;
            let Some(slot) = self.chunks.get_mut(chunk_index) else {
                continue;
            };
            let Some(stored) = slot.as_mut() else {
                continue;
            };
            let chunk = Chunk::edit(stored);
            let before = backup.0.len();
            for &row in group {
                if (1..=LAST_ROW).contains(&row) {
                    if let Some(stored) = chunk.rows[(row as usize) & CHUNK_MASK].take() {
                        backup.0.push((row, stored));
                    }
                }
            }
            let taken = backup.0.len() - before;
            self.row_count -= taken;
            chunk.used -= taken;
            if chunk.used == 0 {
                *slot = None;
            }
        }
    }

    /// Restores backed-up rows to their original positions.
    pub fn restore_rows(&mut self, backup: &mut DetachedRows) {
        for (index, row) in backup.0.drain(..) {
            let destination = self.row_or_insert(index).expect("previously stored row");
            debug_assert!(destination.is_empty());
            *destination = row;
        }
    }

    fn take_row_band(&mut self, row: i32, (left, right): (i32, i32)) -> Option<Row> {
        let stored = self.row(row)?;
        let (first, last) = stored.column_bounds()?;
        if left <= first && last <= right {
            return self.take_row(row);
        }
        if !stored.intersects_band(left, right) {
            return None;
        }
        Some(
            self.row_mut(row)
                .expect("stored row")
                .take_band(left, right),
        )
    }

    fn put_row_band(&mut self, row: i32, band: Row) {
        let destination = self.row_or_insert(row).expect("valid row");
        if destination.is_empty() {
            *destination = band;
        } else {
            destination.insert_band(band);
        }
    }

    /// Moves the indicated columns to the same, vacant columns of another row.
    /// Cells outside those columns stay in their original positions.
    pub fn move_row_band(&mut self, source: i32, target: i32, columns: (i32, i32)) {
        if source != target && locate(target).is_some() {
            if let Some(band) = self.take_row_band(source, columns) {
                self.put_row_band(target, band);
            }
        }
    }

    /// Backs up cells in a column band without touching other columns.
    pub fn detach_row_bands(
        &mut self,
        indices: &[i32],
        columns: (i32, i32),
        backup: &mut DetachedRows,
    ) {
        debug_assert!(backup.0.is_empty());
        backup.0.reserve(indices.len());
        for &index in indices {
            if let Some(band) = self.take_row_band(index, columns) {
                backup.0.push((index, band));
            }
        }
    }

    /// Restores backed-up bands to vacant columns in their original rows.
    pub fn restore_row_bands(&mut self, backup: &mut DetachedRows) {
        for (index, band) in backup.0.drain(..) {
            self.put_row_band(index, band);
        }
    }

    /// Replaces the cells of a row. The row exists afterwards, even with no
    /// cells. If a column is given twice the last one stays.
    pub fn set_row(&mut self, row: i32, cells: impl IntoIterator<Item = (i32, Cell)>) {
        let Some(row_data) = self.row_or_insert(row) else {
            return;
        };
        // Collected at its exact size: a row grown cell by cell from empty
        // starts with room for four, and a sheet with a million short rows
        // paid for that four times over.
        let mut cells: Vec<(i32, Cell)> = cells.into_iter().collect();
        // A file gives the cells of a row from left to right, and then there
        // is nothing to sort and no column given twice.
        if !cells.is_sorted_by(|earlier, later| earlier.0 < later.0) {
            cells.sort_by_key(|(column, _)| *column);
            // Of two cells in the same column the later one stays: it is moved
            // into the slot of the earlier one, which `dedup_by` then keeps.
            cells.dedup_by(|later, earlier| {
                if later.0 == earlier.0 {
                    std::mem::swap(&mut later.1, &mut earlier.1);
                    true
                } else {
                    false
                }
            });
        }
        cells.shrink_to_fit();
        *row_data = Row::from_cells(cells);
    }
}

/// Two sheets are equal when they have the same rows and the same cells.
/// Which chunks happen to be allocated is not part of that.
impl PartialEq for SheetData {
    fn eq(&self, other: &Self) -> bool {
        self.row_count == other.row_count && self.rows_in_order().eq(other.rows_in_order())
    }
}
