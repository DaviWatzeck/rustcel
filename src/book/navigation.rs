use super::{Book, GridRange, LAST_COLUMN, LAST_ROW, Result, sort::current_region};
use ironcalc::base::types::{Cell, FormulaValue, Worksheet};
use std::{collections::BTreeSet, ops::RangeInclusive, sync::Arc};

mod differences;
pub use differences::DifferenceAxis;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialSelection {
    CurrentRegion,
    CurrentArray,
    LastCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialCriteria {
    Formulas,
    Constants,
}

pub enum CellScope<'a> {
    Sheet,
    Range(GridRange),
    Areas(&'a CellAreas),
}

impl CellScope<'_> {
    pub(super) fn bounds(&self, worksheet: &Worksheet) -> GridRange {
        match self {
            Self::Sheet => {
                let extent = worksheet.dimension();
                GridRange::between(
                    (extent.min_row, extent.min_column),
                    (extent.max_row, extent.max_column),
                )
            }
            Self::Range(range) => *range,
            Self::Areas(areas) => areas.bounds(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellKinds {
    pub numbers: bool,
    pub text: bool,
    pub logical: bool,
    pub errors: bool,
}

impl Default for CellKinds {
    fn default() -> Self {
        Self {
            numbers: true,
            text: true,
            logical: true,
            errors: true,
        }
    }
}

#[derive(Debug)]
struct RowBand {
    rows: RangeInclusive<i32>,
    columns: Arc<[RangeInclusive<i32>]>,
}

/// A selection represented by column runs shared by consecutive rows.
#[derive(Debug)]
pub struct CellAreas {
    bands: Vec<RowBand>,
    count: u64,
    columns: Vec<bool>,
    bounds: GridRange,
}

impl CellAreas {
    fn from_sorted_cells(cells: impl Iterator<Item = (i32, i32)>) -> Option<Self> {
        let mut bands: Vec<RowBand> = Vec::new();
        let mut cells = cells.peekable();
        while let Some((row, column)) = cells.next() {
            let mut columns = vec![column..=column];
            while let Some((_, column)) = cells.next_if(|&(next_row, _)| next_row == row) {
                let run = columns.last_mut().unwrap();
                if *run.end() + 1 == column {
                    *run = *run.start()..=column;
                } else {
                    columns.push(column..=column);
                }
            }
            if let Some(last) = bands.last_mut()
                && *last.rows.end() + 1 == row
                && last.columns.as_ref() == columns.as_slice()
            {
                last.rows = *last.rows.start()..=row;
            } else {
                bands.push(RowBand {
                    rows: row..=row,
                    columns: columns.into(),
                });
            }
        }
        Self::from_bands(bands)
    }

    fn from_bands(bands: Vec<RowBand>) -> Option<Self> {
        let first = bands.first()?;
        let last = bands.last()?;
        let mut selected_columns = vec![false; LAST_COLUMN as usize + 1];
        let mut previous = None;
        let mut width = 0;
        let mut count = 0;
        for band in &bands {
            if previous.is_none_or(|prev| !Arc::ptr_eq(prev, &band.columns)) {
                width = 0;
                for run in band.columns.iter() {
                    let (left, right) = (*run.start() as usize, *run.end() as usize);
                    selected_columns[left..=right].fill(true);
                    width += (right - left + 1) as u64;
                }
                previous = Some(&band.columns);
            }
            count += u64::from((*band.rows.end() - *band.rows.start() + 1) as u32) * width;
        }
        let left = selected_columns
            .iter()
            .position(|&selected| selected)
            .unwrap() as i32;
        let right = selected_columns
            .iter()
            .rposition(|&selected| selected)
            .unwrap() as i32;
        let bounds = GridRange::between((*first.rows.start(), left), (*last.rows.end(), right));
        Some(Self {
            bands,
            count,
            columns: selected_columns,
            bounds,
        })
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    fn columns_at(&self, row: i32) -> &[RangeInclusive<i32>] {
        let index = self.bands.partition_point(|band| *band.rows.end() < row);
        self.bands
            .get(index)
            .filter(|band| band.rows.contains(&row))
            .map_or(&[], |band| band.columns.as_ref())
    }

    pub fn contains(&self, row: i32, column: i32) -> bool {
        let runs = self.columns_at(row);
        let index = runs.partition_point(|run| *run.end() < column);
        runs.get(index).is_some_and(|run| run.contains(&column))
    }

    pub fn has_row(&self, row: i32) -> bool {
        !self.columns_at(row).is_empty()
    }

    pub(super) fn intersects_row(&self, row: i32, left: i32, right: i32) -> bool {
        let runs = self.columns_at(row);
        let index = runs.partition_point(|run| *run.end() < left);
        runs.get(index).is_some_and(|run| *run.start() <= right)
    }

    pub fn has_column(&self, column: i32) -> bool {
        self.columns.get(column as usize).copied().unwrap_or(false)
    }

    pub fn next_row_at(&self, row: i32) -> Option<i32> {
        let index = self.bands.partition_point(|band| *band.rows.end() < row);
        self.bands
            .get(index)
            .map(|band| row.max(*band.rows.start()))
    }

    pub fn first_range(&self) -> GridRange {
        let band = &self.bands[0];
        let run = &band.columns[0];
        GridRange::between(
            (*band.rows.start(), *run.start()),
            (*band.rows.end(), *run.end()),
        )
    }

    pub fn rectangle(&self) -> Option<GridRange> {
        (self.bands.len() == 1 && self.bands[0].columns.len() == 1).then(|| self.first_range())
    }

    pub fn rectangles(&self) -> impl Iterator<Item = GridRange> + '_ {
        self.bands.iter().flat_map(|band| {
            band.columns.iter().map(|run| {
                GridRange::between(
                    (*band.rows.start(), *run.start()),
                    (*band.rows.end(), *run.end()),
                )
            })
        })
    }

    pub(super) fn has_matching_columns(&self) -> bool {
        self.bands
            .iter()
            .all(|band| band.columns == self.bands[0].columns)
    }

    pub fn bounds(&self) -> GridRange {
        self.bounds
    }

    pub fn coordinates(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.bands.iter().flat_map(|band| {
            band.rows.clone().flat_map(|row| {
                band.columns
                    .iter()
                    .flat_map(move |run| run.clone().map(move |column| (row, column)))
            })
        })
    }

    pub(super) fn cells_in(&self, range: GridRange) -> u64 {
        let first = self
            .bands
            .partition_point(|band| *band.rows.end() < range.top);
        self.bands[first..]
            .iter()
            .take_while(|band| *band.rows.start() <= range.bottom)
            .map(|band| {
                let rows =
                    *band.rows.end().min(&range.bottom) - *band.rows.start().max(&range.top) + 1;
                let columns: u64 = band
                    .columns
                    .iter()
                    .filter_map(|run| {
                        let start = *run.start().max(&range.left);
                        let end = *run.end().min(&range.right);
                        (start <= end).then_some((end - start + 1) as u64)
                    })
                    .sum();
                rows as u64 * columns
            })
            .sum()
    }
}

fn intersect_runs(
    runs: &[RangeInclusive<i32>],
    visible: &[RangeInclusive<i32>],
) -> Arc<[RangeInclusive<i32>]> {
    let mut columns = Vec::new();
    let mut index = 0;
    for run in runs {
        while let Some(shown) = visible.get(index) {
            if shown.start() > run.end() {
                break;
            }
            let left = (*run.start()).max(*shown.start());
            let right = (*run.end()).min(*shown.end());
            if left <= right {
                columns.push(left..=right);
            }
            if shown.end() >= run.end() {
                break;
            }
            index += 1;
        }
    }
    columns.into()
}

fn push_band(
    bands: &mut Vec<RowBand>,
    rows: RangeInclusive<i32>,
    columns: Arc<[RangeInclusive<i32>]>,
) {
    if rows.is_empty() || columns.is_empty() {
        return;
    }
    if let Some(previous) = bands.last_mut()
        && *previous.rows.end() + 1 == *rows.start()
        && previous.columns.as_ref() == columns.as_ref()
    {
        previous.rows = *previous.rows.start()..=*rows.end();
    } else {
        bands.push(RowBand { rows, columns });
    }
}

/// Subtract a stream of occupied intervals in column order, including overlaps.
fn blank_runs(
    selected: &Arc<[RangeInclusive<i32>]>,
    occupied: impl Iterator<Item = (i32, i32)>,
) -> Arc<[RangeInclusive<i32>]> {
    let mut occupied = occupied.peekable();
    if occupied.peek().is_none() {
        return selected.clone();
    }
    let mut columns = Vec::new();
    for run in selected.iter() {
        let mut first = *run.start();
        let last = *run.end();
        while let Some(&(left, right)) = occupied.peek() {
            if left > last {
                break;
            }
            if right < first {
                occupied.next();
                continue;
            }
            if first < left {
                columns.push(first..=left - 1);
            }
            first = right + 1;
            if first > last {
                break;
            }
            occupied.next();
        }
        if first <= last {
            columns.push(first..=last);
        }
    }
    columns.into()
}

impl Book {
    pub fn special_selection(
        &self,
        sheet: u32,
        active: (i32, i32),
        selection: SpecialSelection,
    ) -> Result<GridRange> {
        let worksheet = self
            .workbook
            .worksheets
            .get(sheet as usize)
            .ok_or("Planilha não encontrada.")?;
        if !(1..=LAST_ROW).contains(&active.0) || !(1..=LAST_COLUMN).contains(&active.1) {
            return Err("Célula fora dos limites da planilha.".into());
        }
        match selection {
            SpecialSelection::CurrentRegion => Ok(current_region(worksheet, active)),
            SpecialSelection::CurrentArray => {
                let anchor = match worksheet.cell(active.0, active.1).as_deref() {
                    Some(Cell::SpillCell { a, .. }) => *a,
                    _ => active,
                };
                let cell = worksheet.cell(anchor.0, anchor.1);
                let Some(Cell::ArrayFormula {
                    r: (width, height), ..
                }) = cell.as_deref()
                else {
                    return Err("A célula ativa não faz parte de uma matriz.".into());
                };
                Ok(GridRange::between(
                    anchor,
                    (anchor.0 + height - 1, anchor.1 + width - 1),
                ))
            }
            SpecialSelection::LastCell => {
                let dimension = worksheet.dimension();
                let last = (dimension.max_row, dimension.max_column);
                Ok(GridRange::between(last, last))
            }
        }
    }

    pub fn select_by_type(
        &mut self,
        sheet: u32,
        scope: CellScope<'_>,
        criteria: SpecialCriteria,
        kinds: CellKinds,
    ) -> Result<CellAreas> {
        if !(kinds.numbers || kinds.text || kinds.logical || kinds.errors) {
            return Err("Marque pelo menos um tipo de valor.".into());
        }
        if let CellScope::Range(range) = scope {
            range.validate()?;
        }
        self.workbook.worksheet(sheet)?;
        let all_kinds = kinds == CellKinds::default();
        if criteria == SpecialCriteria::Formulas && !all_kinds && !self.formula_values_current {
            self.evaluate();
        }
        let worksheet: &Worksheet = self.workbook.worksheet(sheet)?;
        let area = scope.bounds(worksheet);
        let includes = |row, column| match scope {
            CellScope::Areas(areas) => areas.contains(row, column),
            _ => true,
        };
        let data = &worksheet.sheet_data;
        let selected = match criteria {
            SpecialCriteria::Formulas => CellAreas::from_sorted_cells(
                data.calculation_cells()
                    .skip_while(|(row, _, _)| *row < area.top)
                    .take_while(|(row, _, _)| *row <= area.bottom)
                    .filter_map(|(row, column, cell)| match cell {
                        Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => {
                            let matches = match v {
                                FormulaValue::Number(_) => kinds.numbers,
                                FormulaValue::Text(_) => kinds.text,
                                FormulaValue::Boolean(_) => kinds.logical,
                                FormulaValue::Error { .. } => kinds.errors,
                                FormulaValue::Unevaluated => all_kinds,
                            };
                            (matches && area.contains(row, column) && includes(row, column))
                                .then_some((row, column))
                        }
                        _ => None,
                    }),
            ),
            SpecialCriteria::Constants => CellAreas::from_sorted_cells(
                data.row_indices()
                    .skip_while(|row| *row < area.top)
                    .take_while(|row| *row <= area.bottom)
                    .flat_map(|row| {
                        data.cells_in_row_between(row, area.left, area.right)
                            .filter_map(move |(column, cell)| {
                                let matches = match cell.as_ref() {
                                    Cell::NumberCell { .. } => kinds.numbers,
                                    Cell::SharedString { .. } => kinds.text,
                                    Cell::BooleanCell { .. } => kinds.logical,
                                    Cell::ErrorCell { .. } => kinds.errors,
                                    _ => false,
                                };
                                (matches && includes(row, column)).then_some((row, column))
                            })
                    }),
            ),
        };
        selected.ok_or_else(|| "Nenhuma célula atende aos critérios selecionados.".into())
    }

    pub fn select_blank_cells(&self, sheet: u32, scope: CellScope<'_>) -> Result<CellAreas> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let area = scope.bounds(worksheet);
        area.validate()?;
        let data = &worksheet.sheet_data;
        let mut stored_rows = data
            .row_indices()
            .skip_while(|&row| row < area.top)
            .take_while(|&row| row <= area.bottom)
            .peekable();

        // Only nonempty anchors make the covered cells of a merge occupied.
        let mut boundaries = Vec::new();
        for (index, merge) in worksheet.merged_cells.iter().enumerate() {
            let top = merge.row.max(area.top);
            let bottom = merge.last_row().min(area.bottom);
            let left = merge.column.max(area.left);
            let right = merge.last_column().min(area.right);
            if top <= bottom
                && left <= right
                && !worksheet.is_empty_cell(merge.row, merge.column)?
            {
                let key = (left, right, index);
                boundaries.push((top, true, key));
                boundaries.push((bottom + 1, false, key));
            }
        }
        boundaries.sort_unstable();
        let mut boundaries = boundaries.into_iter().peekable();
        let mut merged_columns = BTreeSet::new();

        let rectangle = [RowBand {
            rows: area.top..=area.bottom,
            columns: Arc::from([area.left..=area.right]),
        }];
        let selected = match scope {
            CellScope::Areas(areas) => areas.bands.as_slice(),
            _ => &rectangle,
        };
        let mut blanks = Vec::new();
        for band in selected {
            let mut row = *band.rows.start();
            let end = *band.rows.end() + 1;
            let left = *band.columns.first().unwrap().start();
            let right = *band.columns.last().unwrap().end();
            while row < end {
                while let Some((_, begins, key)) =
                    boundaries.next_if(|&(boundary, _, _)| boundary <= row)
                {
                    if begins {
                        merged_columns.insert(key);
                    } else {
                        merged_columns.remove(&key);
                    }
                }
                let mut merged = merged_columns
                    .iter()
                    .map(|&(left, right, _)| (left, right))
                    .peekable();
                while stored_rows.next_if(|&stored| stored < row).is_some() {}
                if stored_rows.next_if_eq(&row).is_some() {
                    let mut stored = data
                        .cells_in_row_between(row, left, right)
                        .filter_map(|(column, cell)| {
                            (!matches!(cell.as_ref(), Cell::EmptyCell { .. }))
                                .then_some((column, column))
                        })
                        .peekable();
                    let occupied = std::iter::from_fn(|| match (stored.peek(), merged.peek()) {
                        (Some(&(left, _)), Some(&(right, _))) if left <= right => stored.next(),
                        (_, Some(_)) => merged.next(),
                        _ => stored.next(),
                    });
                    push_band(&mut blanks, row..=row, blank_runs(&band.columns, occupied));
                    row += 1;
                } else {
                    let next = end
                        .min(stored_rows.peek().copied().unwrap_or(end))
                        .min(boundaries.peek().map_or(end, |&(boundary, _, _)| boundary));
                    push_band(
                        &mut blanks,
                        row..=next - 1,
                        blank_runs(&band.columns, merged),
                    );
                    row = next;
                }
            }
        }
        CellAreas::from_bands(blanks).ok_or_else(|| "Nenhuma célula em branco na seleção.".into())
    }

    pub fn select_visible_cells(&self, sheet: u32, scope: CellScope<'_>) -> Result<CellAreas> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let area = scope.bounds(worksheet);
        area.validate()?;

        let mut shown = vec![true; (area.right - area.left + 1) as usize];
        // The worksheet uses the first matching column definition.
        for column in worksheet.cols.iter().rev() {
            let left = column.min.max(area.left);
            let right = column.max.min(area.right);
            if left <= right {
                shown[(left - area.left) as usize..=(right - area.left) as usize]
                    .fill(!column.hidden);
            }
        }
        for &(first, last) in worksheet.outline.columns.hidden_spans() {
            let first = first.max(area.left);
            let last = last.min(area.right);
            if first <= last {
                shown[(first - area.left) as usize..=(last - area.left) as usize].fill(false);
            }
        }
        let mut start = area.left;
        let columns: Vec<_> = shown
            .chunk_by(|left, right| left == right)
            .filter_map(|run| {
                let first = start;
                start += run.len() as i32;
                run[0].then_some(first..=start - 1)
            })
            .collect();
        let mut hidden: Vec<_> = worksheet
            .rows
            .iter()
            .filter(|row| row.hidden && (area.top..=area.bottom).contains(&row.r))
            .map(|row| row.r)
            .collect();
        hidden.extend(
            worksheet
                .outline
                .rows
                .hidden_spans()
                .iter()
                .flat_map(|&(first, last)| first.max(area.top)..=last.min(area.bottom)),
        );
        hidden.sort_unstable();
        hidden.dedup();

        let rectangle = [RowBand {
            rows: area.top..=area.bottom,
            columns: Arc::from([area.left..=area.right]),
        }];
        let selected = match scope {
            CellScope::Areas(areas) => areas.bands.as_slice(),
            _ => &rectangle,
        };
        let mut bands: Vec<RowBand> = Vec::new();
        for band in selected {
            let columns = intersect_runs(&band.columns, &columns);
            if columns.is_empty() {
                continue;
            }
            let mut first = *band.rows.start();
            let last = *band.rows.end();
            let start = hidden.partition_point(|&row| row < first);
            for row in hidden[start..]
                .iter()
                .copied()
                .take_while(|&row| row <= last)
                .chain(std::iter::once(last + 1))
            {
                push_band(&mut bands, first..=row - 1, columns.clone());
                first = row + 1;
            }
        }
        CellAreas::from_bands(bands).ok_or_else(|| "A seleção não contém células visíveis.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, blank};

    #[test]
    fn blank_cells_include_format_only_and_distinguish_empty_results_from_empty_cells() {
        let mut book = blank();
        book.update_cell_with_text(0, 1, 1, "Rótulo").unwrap();
        book.update_cell_with_number(0, 1, 3, 0.).unwrap();
        book.set_user_input(0, 2, 1, "=\"\"".into()).unwrap();
        book.update_cell_with_text(0, 3, 1, " ").unwrap();
        book.format_grid(
            0,
            GridRange::between((3, 2), (3, 2)),
            &FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.set_row_hidden(0, 2, true).unwrap();
        assert_eq!(
            book.select_blank_cells(0, CellScope::Sheet)
                .unwrap()
                .coordinates()
                .collect::<Vec<_>>(),
            [(1, 2), (2, 2), (2, 3), (3, 2), (3, 3),]
        );
        let scope =
            CellAreas::from_sorted_cells([(1, 2), (2, 1), (2, 3), (3, 1), (3, 2)].into_iter())
                .unwrap();
        assert_eq!(
            book.select_blank_cells(0, CellScope::Areas(&scope))
                .unwrap()
                .coordinates()
                .collect::<Vec<_>>(),
            [(1, 2), (2, 3), (3, 2),]
        );
        assert!(
            book.select_blank_cells(0, CellScope::Range(GridRange::between((1, 1), (3, 1))))
                .is_err()
        );
    }

    #[test]
    fn blank_selection_skips_full_merge_extents_without_expanding_the_grid() {
        use ironcalc::base::types::MergedCell;

        let mut book = blank();
        book.update_cell_with_text(0, 2, 2, "Mesclada").unwrap();
        book.update_cell_with_number(0, LAST_ROW, LAST_COLUMN, 7.)
            .unwrap();
        let worksheet = book.workbook.worksheet_mut(0).unwrap();
        worksheet.merged_cells.extend([
            MergedCell {
                row: 2,
                column: 2,
                width: 2,
                height: 999_999,
            },
            MergedCell {
                row: 3,
                column: 4,
                width: 1,
                height: 2,
            },
        ]);
        let whole_grid = GridRange::between((1, 1), (LAST_ROW, LAST_COLUMN));
        let blanks = book
            .select_blank_cells(0, CellScope::Range(whole_grid))
            .unwrap();
        assert_eq!(blanks.bands.len(), 4);
        assert_eq!(
            blanks.count(),
            LAST_ROW as u64 * LAST_COLUMN as u64 - 2 * 999_999 - 1
        );
        assert!(blanks.contains(1, 2));
        assert!(!blanks.contains(5, 3));
        assert!(blanks.contains(4, 4));
        assert!(!blanks.contains(1_000_000, 3));
        assert!(blanks.contains(1_000_001, 3));
    }

    #[test]
    fn visible_cells_keep_the_selected_shape_and_compress_large_ranges() {
        let mut book = blank();
        book.set_row_hidden(0, 2, true).unwrap();
        book.set_column_hidden(0, 2, true).unwrap();
        let area = GridRange::between((1, 1), (LAST_ROW, LAST_COLUMN));
        let selected = book
            .select_visible_cells(0, CellScope::Range(area))
            .unwrap();
        assert_eq!(
            selected.count(),
            (LAST_ROW as u64 - 1) * (LAST_COLUMN as u64 - 1)
        );
        assert_eq!(selected.bands.len(), 2);
        assert!(Arc::ptr_eq(
            &selected.bands[0].columns,
            &selected.bands[1].columns
        ));
        assert!(selected.contains(LAST_ROW, LAST_COLUMN));
        assert!(!selected.contains(2, 1));
        assert!(!selected.contains(3, 2));
        for (row, col) in [(1, 1), (2, 1), (3, 2), (LAST_ROW, LAST_COLUMN)] {
            book.update_cell_with_number(0, row, col, 7.).unwrap();
        }
        let mut cleared = book.clear_cell_areas(0, &selected).unwrap();
        assert_eq!(cleared.len(), 2);
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "7");
        assert_eq!(book.get_formatted_cell_value(0, 3, 2).unwrap(), "7");
        cleared.swap(&mut book);
        assert_eq!(
            book.get_formatted_cell_value(0, LAST_ROW, LAST_COLUMN)
                .unwrap(),
            "7"
        );
        let hidden = GridRange::between((1, 2), (4, 2));
        assert!(
            book.select_visible_cells(0, CellScope::Range(hidden))
                .is_err()
        );

        let original =
            CellAreas::from_sorted_cells([(1, 1), (1, 2), (2, 1), (3, 4)].into_iter()).unwrap();
        let selected = book
            .select_visible_cells(0, CellScope::Areas(&original))
            .unwrap();
        assert_eq!(
            selected.coordinates().collect::<Vec<_>>(),
            vec![(1, 1), (3, 4)]
        );
        assert!(!selected.intersects_row(3, 1, 3));
        assert!(selected.intersects_row(3, 3, 5));
    }

    #[test]
    fn special_cell_types_follow_results_and_the_scope_of_the_selection() {
        let mut book = blank();
        book.set_language("en").unwrap();
        for (column, formula) in [(1, "=1+1"), (3, "=\"\""), (5, "=1=1"), (7, "=1/0")] {
            book.set_user_input(0, 2, column, formula.into()).unwrap();
        }
        book.update_cell_with_number(0, 1, 1, 0.).unwrap();
        book.update_cell_with_text(0, 1, 3, "Item").unwrap();
        book.update_cell_with_bool(0, 1, 5, true).unwrap();
        book.set_user_input(0, 1, 7, "#N/A".into()).unwrap();
        book.set_user_input(0, 6, 1, "=SEQUENCE(2)".into()).unwrap();

        let no_kinds = CellKinds {
            numbers: false,
            text: false,
            logical: false,
            errors: false,
        };
        for (kinds, column) in [
            (
                CellKinds {
                    numbers: true,
                    ..no_kinds
                },
                1,
            ),
            (
                CellKinds {
                    text: true,
                    ..no_kinds
                },
                3,
            ),
            (
                CellKinds {
                    logical: true,
                    ..no_kinds
                },
                5,
            ),
            (
                CellKinds {
                    errors: true,
                    ..no_kinds
                },
                7,
            ),
        ] {
            for (row, criteria) in [
                (1, SpecialCriteria::Constants),
                (2, SpecialCriteria::Formulas),
            ] {
                let selection = book
                    .select_by_type(
                        0,
                        CellScope::Range(GridRange::between((1, 1), (2, 7))),
                        criteria,
                        kinds,
                    )
                    .unwrap();
                assert_eq!(
                    selection.coordinates().collect::<Vec<_>>(),
                    vec![(row, column)]
                );
            }
        }
        let selection = book
            .select_by_type(
                0,
                CellScope::Sheet,
                SpecialCriteria::Formulas,
                CellKinds::default(),
            )
            .unwrap();
        assert_eq!(selection.count(), 5);
        assert!(selection.contains(6, 1));
        assert!(!selection.contains(7, 1));
        assert!(
            book.select_by_type(
                0,
                CellScope::Areas(&selection),
                SpecialCriteria::Constants,
                CellKinds::default(),
            )
            .is_err()
        );
        assert!(
            book.select_by_type(0, CellScope::Sheet, SpecialCriteria::Formulas, no_kinds,)
                .is_err()
        );
        // A mixed selection containing an array is rolled back if any cell can't be cleared.
        assert!(book.clear_cell_areas(0, &selection).is_err());
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "2");
    }

    #[test]
    fn special_selection_uses_data_regions_array_anchors_and_formatted_extents() {
        use SpecialSelection::*;

        let mut book = blank();
        let range = |start, end| GridRange::between(start, end);
        assert_eq!(
            book.special_selection(0, (8, 8), LastCell).unwrap(),
            range((1, 1), (1, 1))
        );
        book.paste_text(0, (2, 2), "Produto\tValor\nItem\t9\nTotal\t9")
            .unwrap();
        book.update_cell_with_number(0, 2, 5, 10.).unwrap();
        book.format_grid(
            0,
            range((15, 7), (15, 7)),
            &FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.set_language("en").unwrap();
        book.set_user_input(0, 10, 2, "=SEQUENCE(3)".to_owned())
            .unwrap();
        book.evaluate();

        assert_eq!(
            book.special_selection(0, (3, 3), CurrentRegion).unwrap(),
            range((2, 2), (4, 3))
        );
        for active in [(10, 2), (12, 2)] {
            assert_eq!(
                book.special_selection(0, active, CurrentArray).unwrap(),
                range((10, 2), (12, 2))
            );
        }
        assert_eq!(
            book.special_selection(0, (3, 3), LastCell).unwrap(),
            range((15, 7), (15, 7))
        );
        assert!(book.special_selection(0, (3, 3), CurrentArray).is_err());
        assert!(book.special_selection(0, (0, 1), CurrentRegion).is_err());
        assert!(book.special_selection(9, (1, 1), LastCell).is_err());
    }
}
