use super::{Book, GridRange, Result, address, table_limits};
use crate::{
    filter::{ColorFilterKind, IconFilter},
    xlsx_filter::SavedSort,
};
use ironcalc::base::{
    cf_types::CellIcon,
    expressions::{
        parser::{Node, stringify::to_localized_string},
        types::CellReferenceRC,
    },
    language::get_language,
    locale::get_locale,
    types::{Cell, FormulaValue, Link, Worksheet},
};
use serde::Deserialize;
use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

mod outline;
use outline::{OutlineSortEdit, intersects_outline, outline_blocks};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortOrientation {
    #[default]
    Rows,
    Columns,
}

impl SortOrientation {
    fn span(self, area: GridRange) -> std::ops::RangeInclusive<i32> {
        match self {
            Self::Rows => area.top..=area.bottom,
            Self::Columns => area.left..=area.right,
        }
    }

    fn keys(self, area: GridRange) -> std::ops::RangeInclusive<i32> {
        match self {
            Self::Rows => area.left..=area.right,
            Self::Columns => area.top..=area.bottom,
        }
    }

    fn cell(self, position: i32, key: i32) -> (i32, i32) {
        match self {
            Self::Rows => (position, key),
            Self::Columns => (key, position),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct SortKey {
    pub column: i32,
    pub direction: SortDirection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    Value(SortDirection),
    Color {
        kind: ColorFilterKind,
        rgb: Option<u32>,
        last: bool,
    },
    Icon {
        icon: IconFilter,
        last: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortLevel {
    /// Worksheet column for a row sort, worksheet row for a column sort.
    pub column: i32,
    pub order: SortOrder,
}

impl From<SortKey> for SortLevel {
    fn from(key: SortKey) -> Self {
        Self {
            column: key.column,
            order: SortOrder::Value(key.direction),
        }
    }
}

#[derive(Default)]
pub struct SortAppearance {
    pub fills: Vec<Option<u32>>,
    pub fonts: Vec<Option<u32>>,
    pub icons: Vec<IconFilter>,
}

#[derive(Clone)]
pub struct SortTarget {
    pub area: GridRange,
    pub has_header: bool,
    pub fixed_header: bool,
    pub grouped_rows: bool,
    pub grouped_columns: bool,
    pub orientation: SortOrientation,
    pub(crate) sheet: u32,
    pub(crate) table: Option<String>,
}

impl SortTarget {
    pub fn allows_horizontal(&self) -> bool {
        !self.fixed_header && self.table.is_none() && self.area.left < self.area.right
    }

    pub fn data_area(&self) -> GridRange {
        GridRange {
            top: self.area.top
                + i32::from(
                    self.orientation == SortOrientation::Rows
                        && (self.has_header || self.fixed_header),
                ),
            ..self.area
        }
    }
}

impl Book {
    pub fn sort_target(
        &self,
        sheet: u32,
        selection: GridRange,
        active: (i32, i32),
    ) -> Result<SortTarget> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let (row, column) = active;
        if let Some(table) = table_limits(self, sheet, row, column) {
            let area = GridRange {
                bottom: table.body_bottom,
                ..table.area
            };
            if !contains(area, selection) {
                return Err("Selecione células no cabeçalho ou no corpo da tabela.".into());
            }
            if self
                .table_parts
                .get(&table.name)
                .is_none_or(|part| part.empty)
            {
                return Err("Adicione dados ao corpo da tabela.".into());
            }
            return Ok(SortTarget {
                area,
                has_header: true,
                fixed_header: true,
                grouped_rows: intersects_outline(worksheet, area, SortOrientation::Rows),
                grouped_columns: false,
                orientation: SortOrientation::Rows,
                sheet,
                table: Some(table.name),
            });
        }
        let saved = self
            .saved_filters
            .get(&sheet)
            .map(|state| GridRange::between((state.top, state.left), (state.bottom, state.right)))
            .filter(|area| contains(*area, selection));
        let inferred = selection.top == selection.bottom && selection.left == selection.right;
        let area = if let Some(area) = saved {
            area
        } else if inferred {
            current_region(worksheet, active)
        } else {
            selection
        };
        for table in self
            .workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == worksheet.name)
        {
            let Some((start, end)) = table.reference.split_once(':') else {
                continue;
            };
            if let Some((start, end)) = address(start).zip(address(end))
                && intersects(area, GridRange::between(start, end))
            {
                return Err(
                    "Escolha uma tabela com cabeçalho ou selecione um intervalo fora dela.".into(),
                );
            }
        }
        if area.top == area.bottom && area.left == area.right {
            return Err("Selecione um intervalo com mais de uma célula.".into());
        }
        Ok(SortTarget {
            area,
            has_header: saved.is_some() || inferred,
            fixed_header: saved.is_some(),
            grouped_rows: intersects_outline(worksheet, area, SortOrientation::Rows),
            grouped_columns: intersects_outline(worksheet, area, SortOrientation::Columns),
            orientation: SortOrientation::Rows,
            sheet,
            table: None,
        })
    }

    pub fn sort_appearance(&self, target: &SortTarget, key: i32) -> Result<SortAppearance> {
        let data = target.data_area();
        let orientation = target.orientation;
        if !orientation.keys(data).contains(&key) {
            return Err("Escolha uma linha ou coluna do intervalo a classificar.".into());
        }
        let sheet = self.workbook.worksheet(target.sheet)?;
        let hidden = hidden_positions(sheet, data, orientation);
        let mut fills = BTreeSet::new();
        let mut fonts = BTreeSet::new();
        let mut icons = BTreeSet::new();
        let mut without_icon = false;
        let check_icons = !sheet.conditional_formatting.is_empty();
        let mut scan = |position| {
            let (row, column) = orientation.cell(position, key);
            let (fill, font) = self.filter_cell_colors(target.sheet, row, column);
            fills.insert(fill);
            fonts.insert(font);
            if check_icons {
                match self.get_cell_icon(target.sheet, row, column) {
                    CellIcon::Excel(icon) => {
                        icons.insert(IconFilter {
                            set: icon.set,
                            index: Some(icon.index),
                        });
                    }
                    CellIcon::Absent => without_icon = true,
                    CellIcon::Other => {}
                }
            }
        };
        if let Some(blocks) = outline_blocks(sheet, data, orientation, &hidden)? {
            blocks
                .iter()
                .filter(|block| !block.fixed)
                .for_each(|block| scan(block.key));
        } else {
            orientation
                .span(data)
                .filter(|position| !hidden.contains(position))
                .for_each(scan);
        }
        let mut icons: Vec<_> = icons.into_iter().collect();
        if without_icon && let Some(first) = icons.first() {
            icons.push(IconFilter {
                set: first.set,
                index: None,
            });
        }
        Ok(SortAppearance {
            fills: fills.into_iter().collect(),
            fonts: fonts.into_iter().collect(),
            icons,
        })
    }

    pub fn saved_sort_levels(&self, target: &mut SortTarget) -> Option<Vec<SortLevel>> {
        let (area, orientation, levels) = self
            .saved_sort(target)?
            .levels(|kind, id| self.dxf_filter_color(kind, id))?;
        let selected = target.area;
        if orientation == SortOrientation::Columns {
            if !target.allows_horizontal() || area != selected {
                return None;
            }
            target.orientation = orientation;
            return Some(levels);
        }
        if area.left != selected.left
            || area.right != selected.right
            || area.bottom != selected.bottom
            || area.top < selected.top
            || area.top > selected.top + 1
            || target.fixed_header && area.top != selected.top + 1
        {
            return None;
        }
        target.has_header = area.top > selected.top;
        target.orientation = orientation;
        Some(levels)
    }

    fn saved_sort(&self, target: &SortTarget) -> Option<&SavedSort> {
        if let Some(table) = &target.table {
            self.table_parts.get(table)?.sort.as_ref()
        } else {
            self.saved_sorts.get(&target.sheet)
        }
    }

    pub fn plan_sort_levels(
        &mut self,
        target: SortTarget,
        levels: &[SortLevel],
    ) -> Result<SortEdit> {
        if !self.formula_values_current {
            self.evaluate();
        }
        let mut edit = plan_sort(self, target, levels)?;
        if edit.record_count() > 1 {
            let initial_count = self.workbook.styles.dxfs.len();
            let sort = SavedSort::for_levels(edit.data, edit.orientation(), levels, |kind, rgb| {
                self.register_color_format(kind, rgb)
            });
            match sort {
                Ok(sort) => edit.set_sort(self, sort),
                Err(error) => {
                    self.workbook.styles.dxfs.truncate(initial_count);
                    return Err(error);
                }
            }
        }
        Ok(edit)
    }
}

fn contains(outer: GridRange, inner: GridRange) -> bool {
    outer.top <= inner.top
        && outer.bottom >= inner.bottom
        && outer.left <= inner.left
        && outer.right >= inner.right
}

fn intersects(a: GridRange, b: GridRange) -> bool {
    a.top <= b.bottom && b.top <= a.bottom && a.left <= b.right && b.left <= a.right
}

pub(super) fn current_region(worksheet: &Worksheet, (row, column): (i32, i32)) -> GridRange {
    let data = &worksheet.sheet_data;
    let mut area = GridRange::between((row, column), (row, column));
    let extent = worksheet.dimension();
    let cell_has_data = |cell: &Cell| !matches!(cell, Cell::EmptyCell { .. });
    loop {
        let before = area;
        let column_has_data = |col| {
            (area.top..=area.bottom).any(|r| {
                data.cell(r, col)
                    .is_some_and(|cell| cell_has_data(cell.as_ref()))
            })
        };
        while area.left > extent.min_column && column_has_data(area.left - 1) {
            area.left -= 1;
        }
        while area.right < extent.max_column && column_has_data(area.right + 1) {
            area.right += 1;
        }
        let row_has_data = |r| {
            data.cells_in_row_between(r, area.left, area.right)
                .any(|(_, cell)| cell_has_data(cell.as_ref()))
        };
        while area.top > extent.min_row && row_has_data(area.top - 1) {
            area.top -= 1;
        }
        while area.bottom < extent.max_row && row_has_data(area.bottom + 1) {
            area.bottom += 1;
        }
        if before == area {
            return area;
        }
    }
}

#[derive(PartialEq, PartialOrd)]
enum ValueKey {
    Number(f64),
    Text(Arc<[u8]>),
    Boolean(bool),
    Error,
    Blank,
}

impl ValueKey {
    fn compare(&self, other: &Self, direction: SortDirection) -> Ordering {
        match (self, other) {
            (Self::Blank, Self::Blank) => Ordering::Equal,
            (Self::Blank, _) => Ordering::Greater,
            (_, Self::Blank) => Ordering::Less,
            _ => {
                let order = self.partial_cmp(other).unwrap_or(Ordering::Equal);
                if direction == SortDirection::Ascending {
                    order
                } else {
                    order.reverse()
                }
            }
        }
    }
}

fn value_key(
    cell: Option<&Cell>,
    strings: &[String],
    cache: &mut HashMap<String, Arc<[u8]>>,
) -> ValueKey {
    let text = match cell {
        None | Some(Cell::EmptyCell { .. }) => return ValueKey::Blank,
        Some(
            Cell::NumberCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Number(v),
                ..
            },
        ) if v.is_finite() => {
            return ValueKey::Number(*v);
        }
        Some(
            Cell::BooleanCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Boolean(v),
                ..
            },
        ) => return ValueKey::Boolean(*v),
        Some(Cell::SharedString { si, .. }) => strings.get(*si as usize).map_or("", String::as_str),
        Some(Cell::CellFormula {
            v: FormulaValue::Text(value),
            ..
        }) => value,
        _ => return ValueKey::Error,
    };
    let key = if let Some(key) = cache.get(text) {
        Arc::clone(key)
    } else {
        let key: Arc<[u8]> = text_sort_key(text).into();
        cache.insert(text.to_owned(), Arc::clone(&key));
        key
    };
    ValueKey::Text(key)
}

fn text_sort_key(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }
    #[cfg(windows)]
    {
        use std::{
            ptr::{null, null_mut},
            slice,
        };
        use windows_sys::Win32::Globalization::{LCMAP_SORTKEY, LCMapStringEx, NORM_IGNORECASE};
        let input: Vec<u16> = text.encode_utf16().collect();
        let length = input.len() as i32;
        let flags = LCMAP_SORTKEY | NORM_IGNORECASE;
        // With LCMAP_SORTKEY, Win32 returns and accepts lengths in bytes.
        let size = unsafe {
            LCMapStringEx(
                null(),
                flags,
                input.as_ptr(),
                length,
                null_mut(),
                0,
                null(),
                null(),
                0,
            )
        };
        if size > 0 {
            let mut output = vec![0u16; (size as usize).div_ceil(2)];
            let written = unsafe {
                LCMapStringEx(
                    null(),
                    flags,
                    input.as_ptr(),
                    length,
                    output.as_mut_ptr(),
                    size,
                    null(),
                    null(),
                    0,
                )
            };
            if written > 0 && written <= size {
                return unsafe {
                    slice::from_raw_parts(output.as_ptr().cast::<u8>(), written as usize)
                }
                .to_vec();
            }
        }
    }
    text.to_lowercase().into_bytes()
}

struct SortFormula {
    source: (i32, i32),
    destination: (i32, i32),
    original: Cell,
    text: String,
    sorted: Option<Cell>,
}

pub struct SortEdit {
    target: SortTarget,
    data: GridRange,
    positions: Vec<i32>,
    record_count: usize,
    forward: Vec<usize>,
    backward: Vec<usize>,
    empty_rows: HashSet<i32>,
    full_width: bool,
    formulas: Vec<SortFormula>,
    outline: Option<OutlineSortEdit>,
    sort: Option<SavedSort>,
    changed: bool,
    applied: bool,
}

impl SortEdit {
    pub fn row_count(&self) -> usize {
        if self.orientation() == SortOrientation::Rows {
            self.record_count
        } else {
            0
        }
    }

    pub fn record_count(&self) -> usize {
        self.record_count
    }

    pub fn orientation(&self) -> SortOrientation {
        self.target.orientation
    }

    pub fn sheet(&self) -> u32 {
        self.target.sheet
    }

    pub fn moves_grouped_rows(&self) -> bool {
        matches!(self.outline, Some(OutlineSortEdit::Rows { .. }))
    }

    pub fn moves_grouped_columns(&self) -> bool {
        matches!(self.outline, Some(OutlineSortEdit::Columns { .. }))
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    fn set_sort(&mut self, book: &Book, sort: SavedSort) {
        self.changed |= self.record_count() > 1 && book.saved_sort(&self.target) != Some(&sort);
        self.sort = Some(sort);
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        let sheet_index = self.target.sheet;
        self.reorder(
            &mut book.model.workbook.worksheets[sheet_index as usize],
            undo,
        );
        for change in &mut self.formulas {
            let (row, column) = change.destination;
            if undo {
                let (original_row, original_column) = change.source;
                book.model.workbook.worksheets[sheet_index as usize]
                    .sheet_data
                    .set_cell(original_row, original_column, change.original.clone());
            } else if let Some(cell) = &change.sorted {
                book.model.workbook.worksheets[sheet_index as usize]
                    .sheet_data
                    .set_cell(row, column, cell.clone());
            } else {
                let update = book.model.update_cell_with_formula(
                    sheet_index,
                    row,
                    column,
                    change.text.clone(),
                );
                if let Err(err) = update {
                    self.rollback(book);
                    return Err(err);
                }
                let cell = book.model.workbook.worksheets[sheet_index as usize]
                    .cell(row, column)
                    .map(|cell| cell.into_owned());
                if !matches!(cell, Some(Cell::CellFormula { .. })) {
                    self.rollback(book);
                    return Err("A classificação exige fórmulas escalares no intervalo.".into());
                }
                change.sorted = cell;
            }
        }
        if let Some(outline) = &mut self.outline {
            outline.swap(&mut book.workbook.worksheets[sheet_index as usize]);
        }
        book.evaluate();
        if let Some(table) = &self.target.table {
            std::mem::swap(
                &mut book
                    .table_parts
                    .get_mut(table)
                    .expect("tabela original")
                    .sort,
                &mut self.sort,
            );
        } else {
            let previous = book.saved_sorts.remove(&sheet_index);
            if let Some(sort) = std::mem::replace(&mut self.sort, previous) {
                book.saved_sorts.insert(sheet_index, sort);
            }
        }
        self.applied = !undo;
        Ok(())
    }

    fn rollback(&self, book: &mut Book) {
        let sheet = &mut book.model.workbook.worksheets[self.target.sheet as usize];
        for change in &self.formulas {
            sheet.sheet_data.set_cell(
                change.destination.0,
                change.destination.1,
                change.original.clone(),
            );
        }
        self.reorder(sheet, true);
        book.evaluate();
    }

    fn reorder(&self, sheet: &mut Worksheet, undo: bool) {
        if self.orientation() == SortOrientation::Columns {
            self.reorder_columns(sheet, undo);
            return;
        }
        let sources = if undo { &self.backward } else { &self.forward };
        let mut visited = vec![false; sources.len()];
        for (index, &source) in sources.iter().enumerate() {
            if visited[index] || source == index {
                continue;
            }
            let first = self.read_segment(sheet, self.positions[index]);
            let mut destination = index;
            while sources[destination] != index {
                let next = sources[destination];
                let segment = self.read_segment(sheet, self.positions[next]);
                self.write_segment(sheet, self.positions[destination], segment);
                visited[destination] = true;
                destination = next;
            }
            self.write_segment(sheet, self.positions[destination], first);
            visited[destination] = true;
        }
    }

    fn reorder_columns(&self, sheet: &mut Worksheet, undo: bool) {
        let order = if undo { &self.forward } else { &self.backward };
        if order.iter().copied().eq(0..order.len()) {
            return;
        }
        let data = self.data;
        let columns = column_destinations(data, &self.positions, order);
        let map = |column: i32| {
            columns
                .get((column - data.left) as usize)
                .copied()
                .unwrap_or(column)
        };
        let rows: Vec<_> = sheet
            .sheet_data
            .row_indices_in_band(data.left, data.right)
            .skip_while(|&row| row < data.top)
            .take_while(|&row| row <= data.bottom)
            .collect();
        for row in rows {
            let mut cells: Vec<_> = sheet
                .sheet_data
                .cells_in_row_between(row, 1, 16_384)
                .map(|(column, cell)| (map(column), cell.into_owned()))
                .collect();
            cells.sort_unstable_by_key(|&(column, _)| column);
            sheet.sheet_data.set_row(row, cells);
        }
        let moved_links: Vec<_> = sheet
            .links
            .iter()
            .filter(|&(&(row, column), _)| data.contains(row, column) && map(column) != column)
            .map(|(&position, link)| (position, link.clone()))
            .collect();
        for (position, _) in &moved_links {
            sheet.links.remove(position);
        }
        for ((row, column), link) in moved_links {
            sheet.links.insert((row, map(column)), link);
        }
    }

    fn read_segment(&self, sheet: &Worksheet, row: i32) -> RowSegment {
        let cells = sheet
            .sheet_data
            .cells_in_row_between(row, self.data.left, self.data.right)
            .map(|(column, cell)| (column, cell.into_owned()))
            .collect();
        let links = if sheet.links.is_empty() {
            Vec::new()
        } else {
            (self.data.left..=self.data.right)
                .filter_map(|column| Some((column, sheet.links.get(&(row, column))?.clone())))
                .collect()
        };
        RowSegment { cells, links }
    }

    fn write_segment(&self, sheet: &mut Worksheet, row: i32, mut segment: RowSegment) {
        if !self.full_width {
            let mut combined: Vec<_> = sheet
                .sheet_data
                .cells_in_row_between(row, 1, self.data.left - 1)
                .map(|(column, cell)| (column, cell.into_owned()))
                .collect();
            combined.append(&mut segment.cells);
            combined.extend(
                sheet
                    .sheet_data
                    .cells_in_row_between(row, self.data.right + 1, 16_384)
                    .map(|(column, cell)| (column, cell.into_owned())),
            );
            segment.cells = combined;
        }
        if segment.cells.is_empty() && !self.empty_rows.contains(&row) {
            sheet.sheet_data.remove_row(row);
        } else {
            sheet.sheet_data.set_row(row, segment.cells);
        }
        if !sheet.links.is_empty() {
            for column in self.data.left..=self.data.right {
                sheet.links.remove(&(row, column));
            }
        }
        sheet.links.extend(
            segment
                .links
                .into_iter()
                .map(|(column, link)| ((row, column), link)),
        );
    }
}

struct RowSegment {
    cells: Vec<(i32, Cell)>,
    links: Vec<(i32, Link)>,
}

fn column_destinations(data: GridRange, positions: &[i32], order: &[usize]) -> Vec<i32> {
    let mut columns: Vec<_> = (data.left..=data.right).collect();
    for (&source, &destination) in positions.iter().zip(order) {
        columns[(source - data.left) as usize] = positions[destination];
    }
    columns
}

pub fn sort_rows(
    book: &Book,
    target: SortTarget,
    primary: SortKey,
    secondary: Option<SortKey>,
) -> Result<SortEdit> {
    if secondary.is_some_and(|key| key.column == primary.column) {
        return Err("Escolha colunas diferentes dentro dos dados a classificar.".into());
    }
    let levels: Vec<_> = [Some(primary), secondary]
        .into_iter()
        .flatten()
        .map(SortLevel::from)
        .collect();
    let mut edit = plan_sort(book, target, &levels)?;
    if edit.record_count() > 1 {
        let sort = SavedSort::for_levels(edit.data, edit.orientation(), &levels, |_, _| {
            unreachable!("sort by value")
        })?;
        edit.set_sort(book, sort);
    }
    Ok(edit)
}

fn hidden_positions(
    sheet: &Worksheet,
    data: GridRange,
    orientation: SortOrientation,
) -> HashSet<i32> {
    match orientation {
        SortOrientation::Rows => sheet
            .rows
            .iter()
            .filter(|row| row.hidden)
            .map(|row| row.r)
            .collect(),
        SortOrientation::Columns => {
            let mut hidden = vec![false; (data.right - data.left + 1) as usize];
            for col in sheet.cols.iter().rev() {
                let first = col.min.max(data.left);
                let last = col.max.min(data.right);
                if first <= last {
                    hidden[(first - data.left) as usize..=(last - data.left) as usize]
                        .fill(col.hidden);
                }
            }
            (data.left..=data.right)
                .zip(hidden)
                .filter_map(|(col, hidden)| hidden.then_some(col))
                .collect()
        }
    }
}

fn plan_sort(book: &Book, target: SortTarget, levels: &[SortLevel]) -> Result<SortEdit> {
    let data = target.data_area();
    data.validate()?;
    let orientation = target.orientation;
    let horizontal = orientation == SortOrientation::Columns;
    let span = orientation.span(data);
    let origin = *span.start();
    if levels.is_empty()
        || levels
            .iter()
            .any(|level| !orientation.keys(data).contains(&level.column))
    {
        return Err("Escolha os critérios dentro do intervalo da classificação.".into());
    }
    let sheet = book.workbook.worksheet(target.sheet)?;
    if horizontal
        && (!target.allows_horizontal()
            || book.saved_filters.get(&target.sheet).is_some_and(|filter| {
                intersects(
                    data,
                    GridRange::between((filter.top, filter.left), (filter.bottom, filter.right)),
                )
            }))
    {
        return Err(
            "Classifique de esquerda para direita em um intervalo sem tabela ou AutoFiltro.".into(),
        );
    }
    let hidden = hidden_positions(sheet, data, orientation);
    let blocks = outline_blocks(sheet, data, orientation, &hidden)?;
    let grouped = blocks.is_some();
    let annotations = if grouped && horizontal {
        GridRange {
            top: 1,
            bottom: 1_048_576,
            ..data
        }
    } else if grouped {
        GridRange {
            left: 1,
            right: 16_384,
            ..data
        }
    } else {
        data
    };
    if sheet.comments.iter().any(|comment| {
        address(&comment.cell_ref).is_some_and(|(row, col)| annotations.contains(row, col))
    }) || sheet.merged_cells.iter().any(|m| {
        intersects(
            annotations,
            GridRange::between((m.row, m.column), (m.last_row(), m.last_column())),
        )
    }) {
        return Err(
            "A classificação deste intervalo exige dados sem comentários ou células mescladas."
                .into(),
        );
    }
    let (positions, forward, record_count) = if let Some(blocks) = blocks {
        let keys: Vec<_> = blocks.iter().map(|block| block.key).collect();
        let mut order: Vec<_> = (0..blocks.len()).collect();
        let mut start = 0;
        let mut row_count = 0;
        // A hidden summary fixes its entire block in place. Sort the visible
        // runs around such blocks so variable-size groups stay contiguous.
        for end in blocks
            .iter()
            .enumerate()
            .filter_map(|(i, block)| block.fixed.then_some(i))
            .chain([blocks.len()])
        {
            if end - start > 1 {
                rank_records(book, &target, levels, &keys, &mut order[start..end]);
                row_count += blocks[start..end]
                    .iter()
                    .map(|block| block.indices(origin).len())
                    .sum::<usize>();
            }
            start = end + 1;
        }
        let forward = order
            .into_iter()
            .flat_map(|index| blocks[index].indices(origin))
            .collect();
        (span.collect(), forward, row_count)
    } else {
        let rows: Vec<_> = span.filter(|row| !hidden.contains(row)).collect();
        let mut forward: Vec<_> = (0..rows.len()).collect();
        rank_records(book, &target, levels, &rows, &mut forward);
        let row_count = rows.len();
        (rows, forward, row_count)
    };
    let mut backward = vec![0; forward.len()];
    for (destination, &source) in forward.iter().enumerate() {
        backward[source] = destination;
    }
    let changed = forward
        .iter()
        .enumerate()
        .any(|(destination, &source)| destination != source);
    if grouped
        && changed
        && !horizontal
        && book.active_filters(target.sheet).any(|(_, filter)| {
            let body = filter.top + 1..=filter.bottom;
            !(*body.start() <= data.top && data.bottom <= *body.end())
                && *body.start() <= data.bottom
                && data.top <= *body.end()
                && backward.iter().enumerate().any(|(source, &destination)| {
                    body.contains(&(data.top + source as i32))
                        != body.contains(&(data.top + destination as i32))
                })
        })
    {
        return Err(
            "Classifique dentro da área filtrada ou limpe o filtro que cruza a seleção.".into(),
        );
    }
    let outline = (grouped && changed)
        .then(|| {
            let destinations: Vec<_> = backward.iter().map(|&index| positions[index]).collect();
            OutlineSortEdit::plan(sheet, data, orientation, &destinations)
        })
        .transpose()?;
    let formulas = prepare_formulas(book, sheet, &target, data, &positions, &forward, &backward)?;
    let full_width = !horizontal
        && (grouped || {
            let extent = sheet.dimension();
            data.left <= extent.min_column && data.right >= extent.max_column
        });
    let empty_rows = if horizontal {
        HashSet::new()
    } else {
        sheet
            .sheet_data
            .rows()
            .into_iter()
            .filter(|r| {
                (data.top..=data.bottom).contains(r)
                    && sheet
                        .sheet_data
                        .cells_in_row_between(*r, 1, 16_384)
                        .next()
                        .is_none()
            })
            .collect()
    };
    Ok(SortEdit {
        target,
        data,
        positions,
        record_count,
        forward,
        backward,
        empty_rows,
        formulas,
        outline,
        sort: None,
        changed,
        full_width,
        applied: false,
    })
}

fn rank_records(
    book: &Book,
    target: &SortTarget,
    levels: &[SortLevel],
    rows: &[i32],
    forward: &mut [usize],
) {
    let sheet_index = target.sheet;
    let sheet = &book.workbook.worksheets[sheet_index as usize];
    let mut cache = HashMap::new();
    // Each stable pass preserves the order established by less important levels.
    for &level in levels.iter().rev() {
        match level.order {
            SortOrder::Value(direction) => {
                let mut ranked: Vec<_> = forward
                    .iter()
                    .map(|&index| {
                        let (row, column) = target.orientation.cell(rows[index], level.column);
                        let cell = sheet.cell(row, column);
                        (
                            index,
                            value_key(cell.as_deref(), &book.workbook.shared_strings, &mut cache),
                        )
                    })
                    .collect();
                ranked.sort_by(|(_, a), (_, b)| a.compare(b, direction));
                for (entry, (index, _)) in forward.iter_mut().zip(ranked) {
                    *entry = index;
                }
            }
            order => {
                let mut ahead = Vec::with_capacity(forward.len());
                let mut behind = Vec::new();
                for &index in forward.iter() {
                    let (row, column) = target.orientation.cell(rows[index], level.column);
                    let match_before_rest = match order {
                        SortOrder::Color { kind, rgb, last } => {
                            let (fill, font) = book.filter_cell_colors(sheet_index, row, column);
                            let actual = if kind == ColorFilterKind::Fill {
                                fill
                            } else {
                                font
                            };
                            (actual == rgb) != last
                        }
                        SortOrder::Icon { icon, last } => {
                            icon.matches(book.get_cell_icon(sheet_index, row, column)) != last
                        }
                        SortOrder::Value(_) => unreachable!(),
                    };
                    if match_before_rest {
                        ahead.push(index);
                    } else {
                        behind.push(index);
                    }
                }
                ahead.extend(behind);
                forward.copy_from_slice(&ahead);
            }
        }
    }
}

fn prepare_formulas(
    book: &Book,
    sheet: &Worksheet,
    target: &SortTarget,
    data: GridRange,
    positions: &[i32],
    forward: &[usize],
    backward: &[usize],
) -> Result<Vec<SortFormula>> {
    if sheet.shared_formulas.is_empty() {
        return Ok(Vec::new());
    }
    let locale = get_locale(&book.get_locale())?;
    let language = get_language(&book.get_language())?;
    let mut formulas = Vec::new();
    let mut move_formula = |source: (i32, i32),
                            destination: (i32, i32),
                            cell: std::borrow::Cow<'_, Cell>|
     -> Result<()> {
        if source == destination {
            return Ok(());
        }
        let formula = match cell.as_ref() {
            Cell::CellFormula { f, .. } => *f,
            Cell::ArrayFormula { .. } | Cell::SpillCell { .. } => {
                return Err("A classificação exige fórmulas escalares no intervalo.".into());
            }
            _ => return Ok(()),
        };
        let (original, _) = book.parsed_formulas[target.sheet as usize]
            .get(formula as usize)
            .ok_or("Fórmula de origem ausente.")?;
        let mut updated = original.as_ref().clone();
        keep_qualified_references(
            &mut updated,
            (source.0 - destination.0, source.1 - destination.1),
        );
        if &updated != original.as_ref() {
            let context = CellReferenceRC {
                sheet: sheet.name.clone(),
                row: destination.0,
                column: destination.1,
            };
            let body = to_localized_string(&updated, &context, locale, language);
            formulas.push(SortFormula {
                source,
                destination,
                original: cell.into_owned(),
                text: format!("={body}"),
                sorted: None,
            });
        }
        Ok(())
    };
    if target.orientation == SortOrientation::Columns {
        let destinations = column_destinations(data, positions, backward);
        for (row, column, cell) in
            sheet
                .sheet_data
                .cells_in_rectangle(data.top, data.left, data.bottom, data.right)
        {
            move_formula(
                (row, column),
                (row, destinations[(column - data.left) as usize]),
                cell,
            )?;
        }
        return Ok(formulas);
    }
    for (destination, &source) in forward
        .iter()
        .enumerate()
        .filter(|(destination, source)| *destination != **source)
    {
        let (source, destination) = (positions[source], positions[destination]);
        for (column, cell) in sheet
            .sheet_data
            .cells_in_row_between(source, data.left, data.right)
        {
            move_formula((source, column), (destination, column), cell)?;
        }
    }
    Ok(formulas)
}

fn keep_qualified_references(node: &mut Node, offset: (i32, i32)) {
    match node {
        Node::ReferenceKind {
            sheet_name: Some(_),
            absolute_row,
            row,
            absolute_column,
            column,
            ..
        }
        | Node::WrongReferenceKind {
            sheet_name: Some(_),
            absolute_row,
            row,
            absolute_column,
            column,
            ..
        } => {
            if !*absolute_row {
                *row += offset.0;
            }
            if !*absolute_column {
                *column += offset.1;
            }
        }
        Node::RangeKind {
            sheet_name: Some(_),
            absolute_row1,
            row1,
            absolute_row2,
            row2,
            absolute_column1,
            column1,
            absolute_column2,
            column2,
            ..
        }
        | Node::WrongRangeKind {
            sheet_name: Some(_),
            absolute_row1,
            row1,
            absolute_row2,
            row2,
            absolute_column1,
            column1,
            absolute_column2,
            column2,
            ..
        } => {
            if !*absolute_row1 {
                *row1 += offset.0;
            }
            if !*absolute_row2 {
                *row2 += offset.0;
            }
            if !*absolute_column1 {
                *column1 += offset.1;
            }
            if !*absolute_column2 {
                *column2 += offset.1;
            }
        }
        Node::OpRangeKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            keep_qualified_references(left, offset);
            keep_qualified_references(right, offset);
        }
        Node::FunctionKind { args, .. } | Node::NamedFunctionKind { args, .. } => {
            for arg in args {
                keep_qualified_references(arg, offset);
            }
        }
        Node::LambdaCallKind { lambda, args } => {
            keep_qualified_references(lambda, offset);
            for arg in args {
                keep_qualified_references(arg, offset);
            }
        }
        Node::LambdaDefKind { body: child, .. }
        | Node::ImplicitIntersection { child, .. }
        | Node::SpillRangeOperator { child }
        | Node::UnaryKind { right: child, .. } => keep_qualified_references(child, offset),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{FormatPatch, OutlineAction, OutlineAxis, blank};
    use ironcalc::base::{
        cf_types::{CfRuleInput, Cfvo, ExcelIcon, ExcelIconSet, Icon, IconThreshold},
        types::Color,
    };

    fn text(book: &Book, row: i32, column: i32) -> String {
        book.get_formatted_cell_value(0, row, column).unwrap()
    }

    fn group(book: &mut Book, first: i32, last: i32) {
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(first, last))
            .unwrap()
            .unwrap();
    }

    #[test]
    fn horizontal_sort_uses_multiple_rows_and_keeps_hidden_columns_and_links() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Fixo\tB1\tC1\tD1\tE1\tF1\nValor\t20\t99\t10\t10\t15\nNome\tB\tFixo\tD\tC\tE",
        )
        .unwrap();
        let (other, _) = book.new_sheet();
        book.rename_sheet(&other, "Outra").unwrap();
        book.update_cell_with_number(1, 2, 5, 41.).unwrap();
        book.update_cell_with_formula(0, 4, 2, "=B2*2".into())
            .unwrap();
        book.update_cell_with_formula(0, 4, 5, "=Outra!E2".into())
            .unwrap();
        book.evaluate();
        book.edit_columns_hidden(0, 3, 3, true).unwrap();
        let link = Link::Internal {
            location: "Outra!E2".into(),
            tooltip: None,
        };
        book.workbook.worksheets[0]
            .links
            .insert((3, 5), link.clone());

        let area = GridRange::between((2, 2), (4, 6));
        let mut target = book.sort_target(0, area, (2, 2)).unwrap();
        target.orientation = SortOrientation::Columns;
        let levels = [2, 3].map(|column| SortLevel {
            column,
            order: SortOrder::Value(SortDirection::Ascending),
        });
        let mut edit = book.plan_sort_levels(target, &levels).unwrap();
        assert_eq!(edit.record_count(), 4);
        let labels = |book: &Book| {
            (2..=6)
                .map(|column| text(book, 3, column))
                .collect::<Vec<_>>()
        };
        edit.swap(&mut book).unwrap();
        assert_eq!(labels(&book), ["C", "Fixo", "D", "E", "B"]);
        assert!(book.is_column_hidden(0, 3).unwrap());
        assert_eq!(text(&book, 1, 2), "B1");
        assert_eq!(text(&book, 2, 1), "Valor");
        assert_eq!(text(&book, 4, 2), "41");
        assert_eq!(text(&book, 4, 6), "40");
        assert_eq!(book.get_localized_cell_content(0, 4, 6).unwrap(), "=F2*2");
        assert_eq!(
            book.get_localized_cell_content(0, 4, 2).unwrap(),
            "=Outra!E2"
        );
        assert_eq!(book.workbook.worksheets[0].links.get(&(3, 2)), Some(&link));
        edit.swap(&mut book).unwrap();
        assert_eq!(labels(&book), ["B", "Fixo", "D", "C", "E"]);
        assert_eq!(book.workbook.worksheets[0].links.get(&(3, 5)), Some(&link));
        edit.swap(&mut book).unwrap();

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("classificacao-horizontal.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(labels(&reopened), labels(&book));
        let mut target = reopened.sort_target(0, area, (2, 2)).unwrap();
        assert_eq!(reopened.saved_sort_levels(&mut target).unwrap(), levels);
        assert_eq!(target.orientation, SortOrientation::Columns);
    }

    #[test]
    fn horizontal_sort_moves_column_groups_widths_and_nested_visibility() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 2),
            "1\t2\t100\t3\t4\t5\t10\nZ1\tZ2\tZ\tA1\tA2\tA3\tA",
        )
        .unwrap();
        book.workbook.worksheets[0]
            .set_column_width(2, 155.)
            .unwrap();
        book.edit_columns_hidden(0, 3, 3, true).unwrap();
        for (first, last) in [(2, 3), (5, 7), (6, 6)] {
            book.edit_outline(0, OutlineAxis::Columns, OutlineAction::Group(first, last))
                .unwrap();
        }
        let groups = book.workbook.worksheets[0].outline.columns.groups();
        let (first, nested) = (groups[0], groups[2]);
        for group in [first, nested] {
            book.edit_outline(0, OutlineAxis::Columns, OutlineAction::Toggle(group))
                .unwrap();
        }
        let previous = book.workbook.worksheets[0].outline.clone();
        let area = GridRange::between((1, 2), (2, 8));
        let mut target = book.sort_target(0, area, (1, 2)).unwrap();
        target.orientation = SortOrientation::Columns;
        let mut edit = book
            .plan_sort_levels(
                target,
                &[SortLevel {
                    column: 1,
                    order: SortOrder::Value(SortDirection::Ascending),
                }],
            )
            .unwrap();
        assert!(edit.moves_grouped_columns());
        edit.swap(&mut book).unwrap();
        let values: Vec<_> = (2..=8).map(|column| text(&book, 2, column)).collect();
        assert_eq!(values, ["A1", "A2", "A3", "A", "Z1", "Z2", "Z"]);
        let sheet = &book.workbook.worksheets[0];
        assert_eq!(sheet.outline.columns.hidden_spans(), &[(3, 3), (6, 7)]);
        assert_eq!(sheet.get_actual_column_width(6).unwrap(), 155.);
        assert!(
            sheet
                .cols
                .iter()
                .any(|column| column.hidden && column.min <= 7 && column.max >= 7)
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].outline, previous);
        assert_eq!(
            book.workbook.worksheets[0]
                .get_actual_column_width(2)
                .unwrap(),
            155.
        );
    }

    #[test]
    fn a_table_or_autofilter_cannot_be_sorted_horizontally() {
        for table in [false, true] {
            let mut book = blank();
            book.paste_text(0, (1, 1), "Estado\tValor\nSim\t20\nNão\t10")
                .unwrap();
            let area = GridRange::between((1, 1), (3, 2));
            if table {
                book.create_table(0, area, "Registros", true).unwrap();
            } else {
                book.edit_toggle_range_auto_filter(0, area).unwrap();
            }
            let mut target = book.sort_target(0, area, (1, 1)).unwrap();
            assert!(!target.allows_horizontal());
            target.orientation = SortOrientation::Columns;
            assert!(
                book.plan_sort_levels(
                    target,
                    &[SortLevel {
                        column: 2,
                        order: SortOrder::Value(SortDirection::Ascending)
                    }]
                )
                .is_err()
            );
            assert_eq!(text(&book, 2, 1), "Sim");
        }
    }

    #[test]
    fn summary_values_sort_variable_size_groups_with_nested_rows_and_undo() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tValor\nZ2\t4\nZ1\t6\nZ\t\nA2\t6\nA1\t2\nA0\t1\nA\t\nTotal fora da seleção\t19",
        )
        .unwrap();
        book.update_cell_with_formula(0, 4, 2, "=SUBTOTAL(9;B2:B3)".into())
            .unwrap();
        book.update_cell_with_formula(0, 8, 2, "=SUBTOTAL(9;B5:B7)".into())
            .unwrap();
        book.edit_rows_hidden(0, 3, 3, true).unwrap();
        book.set_row_height(0, 3, 40.).unwrap();
        group(&mut book, 2, 3);
        group(&mut book, 5, 7);
        group(&mut book, 6, 6);
        let rows = &book.workbook.worksheets[0].outline.rows;
        let (first, nested) = (rows.groups()[0], rows.groups()[2]);
        for group in [first, nested] {
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Toggle(group))
                .unwrap();
        }
        let original_outline = book.workbook.worksheets[0].outline.clone();
        let area = GridRange::between((1, 1), (8, 2));
        let mut target = book.sort_target(0, area, (1, 1)).unwrap();
        target.has_header = true;
        let key = SortKey {
            column: 2,
            direction: SortDirection::Ascending,
        };
        let mut edit = book.plan_sort_levels(target, &[key.into()]).unwrap();
        let ids = |book: &Book| (2..=8).map(|row| text(book, row, 1)).collect::<Vec<_>>();
        let before = ids(&book);
        edit.swap(&mut book).unwrap();
        assert!(edit.moves_grouped_rows());
        assert_eq!(edit.row_count(), 7);
        assert_eq!(ids(&book), ["A2", "A1", "A0", "A", "Z2", "Z1", "Z"]);
        assert_eq!(text(&book, 5, 2), "9");
        assert_eq!(text(&book, 8, 2), "10");
        assert_eq!(text(&book, 9, 2), "19");
        assert_eq!(
            book.get_localized_cell_content(0, 5, 2).unwrap(),
            "=SUBTOTAL(9;B2:B4)"
        );
        assert_eq!(
            book.get_localized_cell_content(0, 8, 2).unwrap(),
            "=SUBTOTAL(9;B6:B7)"
        );
        let sheet = &book.workbook.worksheets[0];
        assert_eq!(sheet.outline.rows.hidden_spans(), &[(3, 3), (6, 7)]);
        assert!(
            sheet
                .rows
                .iter()
                .any(|row| row.r == 7 && row.hidden && row.custom_height)
        );
        let sorted_outline = sheet.outline.clone();
        edit.swap(&mut book).unwrap();
        assert_eq!(ids(&book), before);
        assert_eq!(book.workbook.worksheets[0].outline, original_outline);
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].outline, sorted_outline);

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("grupos-classificados.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (mut reopened, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(ids(&reopened), ids(&book));
        assert_eq!(reopened.workbook.worksheets[0].outline, sorted_outline);
        let mut target = reopened.sort_target(0, area, (1, 1)).unwrap();
        assert_eq!(
            reopened.saved_sort_levels(&mut target).unwrap(),
            [key.into()]
        );
        reopened
            .edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(3))
            .unwrap();
        assert!(!reopened.is_row_hidden(0, 6).unwrap());
        assert!(reopened.is_row_hidden(0, 7).unwrap());
    }

    #[test]
    fn summary_colors_sort_groups_above_details_and_keep_hidden_summary_fixed() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\nZ\nZ1\nA\nA1\nFixo\nF1\nK\nK1\nB\nB1")
            .unwrap();
        book.workbook.worksheets[0].outline.summary_below = false;
        for row in [3, 5, 7, 9, 11] {
            group(&mut book, row, row);
        }
        for (row, fill) in [(4, "#00D0D0"), (10, "#00D0D0"), (3, "#E00000")] {
            book.format_grid(
                0,
                GridRange::between((row, 1), (row, 1)),
                &FormatPatch {
                    fill: Some(fill.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        book.edit_rows_hidden(0, 6, 6, true).unwrap();
        let area = GridRange::between((1, 1), (11, 1));
        let mut target = book.sort_target(0, area, (1, 1)).unwrap();
        target.has_header = true;
        assert_eq!(
            book.sort_appearance(&target, 1).unwrap().fills,
            [None, Some(0x00D0D0)]
        );
        let mut edit = book
            .plan_sort_levels(
                target,
                &[SortLevel {
                    column: 1,
                    order: SortOrder::Color {
                        kind: ColorFilterKind::Fill,
                        rgb: Some(0x00D0D0),
                        last: false,
                    },
                }],
            )
            .unwrap();
        edit.swap(&mut book).unwrap();
        let rows: Vec<_> = (2..=11).map(|row| text(&book, row, 1)).collect();
        assert_eq!(
            rows,
            ["A", "A1", "Z", "Z1", "Fixo", "F1", "B", "B1", "K", "K1"]
        );
        assert!(book.is_row_hidden(0, 6).unwrap());
    }

    #[test]
    fn incomplete_groups_and_split_records_leave_the_workbook_intact() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Z1\tx\nZ\ty\nA1\tz\nA\tw")
            .unwrap();
        group(&mut book, 1, 1);
        group(&mut book, 3, 3);
        let outline = book.workbook.worksheets[0].outline.clone();
        for area in [
            GridRange::between((2, 1), (4, 2)),
            GridRange::between((1, 1), (4, 1)),
        ] {
            let target = book.sort_target(0, area, (area.top, area.left)).unwrap();
            let levels = [SortKey {
                column: 1,
                direction: SortDirection::Ascending,
            }
            .into()];
            assert!(book.plan_sort_levels(target, &levels).is_err());
        }
        assert_eq!(book.workbook.worksheets[0].outline, outline);
        assert_eq!(text(&book, 1, 1), "Z1");
        assert_eq!(text(&book, 4, 2), "w");
    }

    #[test]
    fn filtered_details_follow_the_groups_and_stay_filtered_after_expansion() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tValor\tMostrar\nZ1\t1\tNÃO\nZ2\t2\tSIM\nZ\t100\tSIM\nA1\t4\tNÃO\nA\t10\tSIM",
        )
        .unwrap();
        let area = GridRange::between((1, 1), (6, 3));
        book.edit_toggle_range_auto_filter(0, area).unwrap();
        let filter = book.filter_target(0, 1, 3).unwrap();
        book.edit_filter_values(filter, vec!["SIM".into()]).unwrap();
        group(&mut book, 2, 3);
        group(&mut book, 5, 5);
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(1))
            .unwrap();
        assert_eq!(book.saved_view(0).unwrap().1, [4, 6]);
        let target = book.sort_target(0, area, (1, 1)).unwrap();
        let mut edit = book
            .plan_sort_levels(
                target,
                &[SortKey {
                    column: 2,
                    direction: SortDirection::Ascending,
                }
                .into()],
            )
            .unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(text(&book, 3, 1), "A");
        assert_eq!(book.saved_view(0).unwrap().1, [3, 6]);
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(2))
            .unwrap();
        assert_eq!(book.saved_view(0).unwrap().1, [3, 5, 6]);
        assert!(book.is_row_hidden(0, 2).unwrap());
        assert!(book.is_row_hidden(0, 4).unwrap());
    }

    #[test]
    fn multiple_color_levels_keep_hidden_rows_and_survive_reopening() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tSérie\tNota\tDobro\nZ\tUm\t30\t=C2*2\nX\tDois\t20\t=C3*2\nY\tUm\t10\t=C4*2\nW\tTrês\t20\t=C5*2\nD\tDois\t5\t=C6*2\nH\tOculto\t1\t=C7*2",
        ).unwrap();
        for (row, fill) in [
            (2, "#E00000"),
            (3, "#00D0D0"),
            (4, "#E00000"),
            (6, "#00D0D0"),
        ] {
            book.format_grid(
                0,
                GridRange::between((row, 1), (row, 1)),
                &FormatPatch {
                    fill: Some(fill.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        book.edit_rows_hidden(0, 7, 7, true).unwrap();
        let chosen = GridRange::between((1, 1), (1, 1));
        let target = book.sort_target(0, chosen, (1, 1)).unwrap();
        let levels = [
            SortLevel {
                column: 1,
                order: SortOrder::Color {
                    kind: ColorFilterKind::Fill,
                    rgb: Some(0xE00000),
                    last: false,
                },
            },
            SortLevel {
                column: 1,
                order: SortOrder::Color {
                    kind: ColorFilterKind::Fill,
                    rgb: Some(0x00D0D0),
                    last: true,
                },
            },
            SortLevel {
                column: 3,
                order: SortOrder::Value(SortDirection::Ascending),
            },
            SortLevel {
                column: 1,
                order: SortOrder::Color {
                    kind: ColorFilterKind::Font,
                    rgb: None,
                    last: false,
                },
            },
        ];
        let mut edit = book.plan_sort_levels(target, &levels).unwrap();
        assert_eq!(edit.row_count(), 5);
        edit.swap(&mut book).unwrap();
        let ids = |book: &Book| (2..=7).map(|row| text(book, row, 1)).collect::<Vec<_>>();
        assert_eq!(ids(&book), ["Y", "Z", "W", "D", "X", "H"]);
        assert_eq!(text(&book, 2, 4), "20");
        assert_eq!(book.get_localized_cell_content(0, 2, 4).unwrap(), "=C2*2");
        assert_eq!(book.filter_cell_colors(0, 2, 1).0, Some(0xE00000));
        assert_eq!(book.filter_cell_colors(0, 4, 1).0, None);

        let stage = tempfile::tempdir().unwrap();
        let path = stage.path().join("classificado.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let mut target = reopened.sort_target(0, chosen, (1, 1)).unwrap();
        assert_eq!(reopened.saved_sort_levels(&mut target).unwrap(), levels);
        assert_eq!(ids(&reopened), ["Y", "Z", "W", "D", "X", "H"]);
        assert!(target.has_header);

        edit.swap(&mut book).unwrap();
        assert_eq!(ids(&book), ["Z", "X", "Y", "W", "D", "H"]);
        let mut target = book.sort_target(0, chosen, (1, 1)).unwrap();
        assert!(book.saved_sort_levels(&mut target).is_none());
        edit.swap(&mut book).unwrap();
        assert_eq!(ids(&book), ["Y", "Z", "W", "D", "X", "H"]);
    }

    #[test]
    fn table_sort_can_prioritize_conditional_icons_and_serialize_the_order() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Nome\tNota\nA\t10\nB\t40\nC\t20\nD\t80")
            .unwrap();
        let range = GridRange::between((1, 1), (5, 2));
        book.create_table(0, range, "Notas", true).unwrap();
        let set = ExcelIconSet::TrafficLights1;
        let thresholds = [0., 30., 70.]
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let icon = ExcelIcon {
                    set,
                    index: index as u8,
                };
                IconThreshold {
                    icon: Icon::Excel(icon),
                    cfvo: Cfvo::Number(value),
                    color: Color::Rgb(icon.rgb().unwrap().into()),
                    is_strict: false,
                }
            })
            .collect();
        book.add_conditional_formatting(
            0,
            "B2:B5",
            CfRuleInput::IconSet {
                thresholds,
                show_value: true,
            },
        )
        .unwrap();
        book.evaluate();
        let chosen = GridRange::between((1, 2), (1, 2));
        let target = book.sort_target(0, chosen, (1, 2)).unwrap();
        let icon = IconFilter::new(set, Some(2)).unwrap();
        assert!(
            book.sort_appearance(&target, 2)
                .unwrap()
                .icons
                .contains(&icon)
        );
        let levels = [SortLevel {
            column: 2,
            order: SortOrder::Icon { icon, last: false },
        }];
        let mut edit = book.plan_sort_levels(target, &levels).unwrap();
        edit.swap(&mut book).unwrap();
        let ids = |book: &Book| (2..=5).map(|r| text(book, r, 1)).collect::<Vec<_>>();
        assert_eq!(ids(&book), ["D", "A", "B", "C"]);
        assert!(icon.matches(book.get_cell_icon(0, 2, 2)));
        let stage = tempfile::tempdir().unwrap();
        let path = stage.path().join("icones.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let mut target = reopened.sort_target(0, chosen, (1, 2)).unwrap();
        assert_eq!(reopened.saved_sort_levels(&mut target).unwrap(), levels);
        assert_eq!(ids(&reopened), ["D", "A", "B", "C"]);
        edit.swap(&mut book).unwrap();
        assert_eq!(ids(&book), ["A", "B", "C", "D"]);
    }
}
