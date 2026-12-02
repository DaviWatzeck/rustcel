use super::{Book, GridRange, Result, address, table_limits};
use crate::xlsx_filter::SavedSort;
use ironcalc::base::{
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
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct SortKey {
    pub column: i32,
    pub direction: SortDirection,
}

#[derive(Clone)]
pub struct SortTarget {
    pub area: GridRange,
    pub has_header: bool,
    pub fixed_header: bool,
    pub(crate) sheet: u32,
    pub(crate) table: Option<String>,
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
                return Err("Adicione dados à tabela antes de classificar.".into());
            }
            return Ok(SortTarget {
                area,
                has_header: true,
                fixed_header: true,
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
        if area.top == area.bottom {
            return Err("Selecione um intervalo com mais de uma linha.".into());
        }
        Ok(SortTarget {
            area,
            has_header: saved.is_some() || inferred,
            fixed_header: saved.is_some(),
            sheet,
            table: None,
        })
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
    source: i32,
    destination: i32,
    column: i32,
    original: Cell,
    text: String,
    sorted: Option<Cell>,
}

pub struct SortEdit {
    target: SortTarget,
    data: GridRange,
    rows: Vec<i32>,
    forward: Vec<usize>,
    backward: Vec<usize>,
    empty_rows: HashSet<i32>,
    full_width: bool,
    formulas: Vec<SortFormula>,
    sort: Option<SavedSort>,
    changed: bool,
    applied: bool,
}

impl SortEdit {
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        let sheet_index = self.target.sheet;
        self.reorder(
            &mut book.model.workbook.worksheets[sheet_index as usize],
            undo,
        );
        for change in &mut self.formulas {
            if undo {
                book.model.workbook.worksheets[sheet_index as usize]
                    .sheet_data
                    .set_cell(change.source, change.column, change.original.clone());
            } else if let Some(cell) = &change.sorted {
                book.model.workbook.worksheets[sheet_index as usize]
                    .sheet_data
                    .set_cell(change.destination, change.column, cell.clone());
            } else {
                let update = book.model.update_cell_with_formula(
                    sheet_index,
                    change.destination,
                    change.column,
                    change.text.clone(),
                );
                if let Err(err) = update {
                    self.rollback(book);
                    return Err(err);
                }
                let cell = book.model.workbook.worksheets[sheet_index as usize]
                    .cell(change.destination, change.column)
                    .map(|cell| cell.into_owned());
                if !matches!(cell, Some(Cell::CellFormula { .. })) {
                    self.rollback(book);
                    return Err("A classificação exige fórmulas escalares no intervalo.".into());
                }
                change.sorted = cell;
            }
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
            sheet
                .sheet_data
                .set_cell(change.destination, change.column, change.original.clone());
        }
        self.reorder(sheet, true);
        book.evaluate();
    }

    fn reorder(&self, sheet: &mut Worksheet, undo: bool) {
        let sources = if undo { &self.backward } else { &self.forward };
        let mut visited = vec![false; sources.len()];
        for (index, &source) in sources.iter().enumerate() {
            if visited[index] || source == index {
                continue;
            }
            let first = self.read_segment(sheet, self.rows[index]);
            let mut destination = index;
            while sources[destination] != index {
                let next = sources[destination];
                let segment = self.read_segment(sheet, self.rows[next]);
                self.write_segment(sheet, self.rows[destination], segment);
                visited[destination] = true;
                destination = next;
            }
            self.write_segment(sheet, self.rows[destination], first);
            visited[destination] = true;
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

pub fn sort_rows(
    book: &Book,
    target: SortTarget,
    primary: SortKey,
    secondary: Option<SortKey>,
) -> Result<SortEdit> {
    let mut data = target.area;
    data.top += i32::from(target.has_header || target.fixed_header);
    if data.top > data.bottom
        || data.top < 1
        || data.bottom > 1_048_576
        || data.left < 1
        || data.right > 16_384
        || !(data.left..=data.right).contains(&primary.column)
        || secondary.is_some_and(|key| {
            key.column == primary.column || !(data.left..=data.right).contains(&key.column)
        })
    {
        return Err("Escolha colunas diferentes dentro dos dados a classificar.".into());
    }
    let sheet = book.workbook.worksheet(target.sheet)?;
    if !sheet.comments.is_empty()
        || !sheet.conditional_formatting.is_empty()
        || sheet.merged_cells.iter().any(|m| {
            intersects(
                data,
                GridRange::between((m.row, m.column), (m.last_row(), m.last_column())),
            )
        })
    {
        return Err("A classificação deste intervalo exige dados sem comentários, regras condicionais ou células mescladas.".into());
    }
    let hidden: HashSet<_> = sheet
        .rows
        .iter()
        .filter(|row| row.hidden)
        .map(|row| row.r)
        .collect();
    let rows: Vec<_> = (data.top..=data.bottom)
        .filter(|r| !hidden.contains(r))
        .collect();
    let mut cache = HashMap::new();
    let mut ranked: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, &row)| {
            let mut key = |column| {
                let cell = sheet.cell(row, column);
                value_key(cell.as_deref(), &book.workbook.shared_strings, &mut cache)
            };
            (
                i,
                key(primary.column),
                secondary.map(|field| key(field.column)),
            )
        })
        .collect();
    ranked.sort_by(|(_, a, then_a), (_, b, then_b)| {
        a.compare(b, primary.direction)
            .then_with(|| match (then_a, then_b, secondary) {
                (Some(a), Some(b), Some(field)) => a.compare(b, field.direction),
                _ => Ordering::Equal,
            })
    });
    let forward: Vec<_> = ranked.into_iter().map(|(i, _, _)| i).collect();
    drop(cache);
    let mut backward = vec![0; forward.len()];
    for (destination, &source) in forward.iter().enumerate() {
        backward[source] = destination;
    }
    let formulas = prepare_formulas(book, sheet, &target, data, &rows, &forward)?;
    let sort = SavedSort::for_rows(data, primary, secondary);
    let previous = if let Some(table) = &target.table {
        book.table_parts
            .get(table)
            .and_then(|part| part.sort.as_ref())
    } else {
        book.saved_sorts.get(&target.sheet)
    };
    let changed = rows.len() > 1
        && (previous != Some(&sort)
            || forward
                .iter()
                .enumerate()
                .any(|(destination, &source)| destination != source));
    let extent = sheet.dimension();
    let empty_rows = sheet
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
        .collect();
    Ok(SortEdit {
        target,
        data,
        rows,
        forward,
        backward,
        empty_rows,
        formulas,
        sort: Some(sort),
        changed,
        full_width: data.left <= extent.min_column && data.right >= extent.max_column,
        applied: false,
    })
}

fn prepare_formulas(
    book: &Book,
    sheet: &Worksheet,
    target: &SortTarget,
    data: GridRange,
    rows: &[i32],
    forward: &[usize],
) -> Result<Vec<SortFormula>> {
    if sheet.shared_formulas.is_empty() {
        return Ok(Vec::new());
    }
    let locale = get_locale(&book.get_locale())?;
    let language = get_language(&book.get_language())?;
    let mut formulas = Vec::new();
    for (destination, &source) in forward
        .iter()
        .enumerate()
        .filter(|(destination, source)| *destination != **source)
    {
        let (source, destination) = (rows[source], rows[destination]);
        for (column, cell) in sheet
            .sheet_data
            .cells_in_row_between(source, data.left, data.right)
        {
            let formula = match cell.as_ref() {
                Cell::CellFormula { f, .. } => *f,
                Cell::ArrayFormula { .. } | Cell::SpillCell { .. } => {
                    return Err("A classificação exige fórmulas escalares no intervalo.".into());
                }
                _ => continue,
            };
            let (original, _) = book.parsed_formulas[target.sheet as usize]
                .get(formula as usize)
                .ok_or("Fórmula de origem ausente.")?;
            let mut updated = original.as_ref().clone();
            keep_qualified_rows(&mut updated, source - destination);
            if &updated != original.as_ref() {
                let context = CellReferenceRC {
                    sheet: sheet.name.clone(),
                    row: destination,
                    column,
                };
                let body = to_localized_string(&updated, &context, locale, language);
                formulas.push(SortFormula {
                    source,
                    destination,
                    column,
                    original: cell.into_owned(),
                    text: format!("={body}"),
                    sorted: None,
                });
            }
        }
    }
    Ok(formulas)
}

fn keep_qualified_rows(node: &mut Node, offset: i32) {
    match node {
        Node::ReferenceKind {
            sheet_name: Some(_),
            absolute_row: false,
            row,
            ..
        }
        | Node::WrongReferenceKind {
            sheet_name: Some(_),
            absolute_row: false,
            row,
            ..
        } => *row += offset,
        Node::RangeKind {
            sheet_name: Some(_),
            absolute_row1,
            row1,
            absolute_row2,
            row2,
            ..
        }
        | Node::WrongRangeKind {
            sheet_name: Some(_),
            absolute_row1,
            row1,
            absolute_row2,
            row2,
            ..
        } => {
            if !*absolute_row1 {
                *row1 += offset;
            }
            if !*absolute_row2 {
                *row2 += offset;
            }
        }
        Node::OpRangeKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            keep_qualified_rows(left, offset);
            keep_qualified_rows(right, offset);
        }
        Node::FunctionKind { args, .. } | Node::NamedFunctionKind { args, .. } => {
            for arg in args {
                keep_qualified_rows(arg, offset);
            }
        }
        Node::LambdaCallKind { lambda, args } => {
            keep_qualified_rows(lambda, offset);
            for arg in args {
                keep_qualified_rows(arg, offset);
            }
        }
        Node::LambdaDefKind { body: child, .. }
        | Node::ImplicitIntersection { child, .. }
        | Node::SpillRangeOperator { child }
        | Node::UnaryKind { right: child, .. } => keep_qualified_rows(child, offset),
        _ => {}
    }
}
