use super::{
    Book, ListValidationEdit, Result, StyleEdit, ValidationConfirmation, ValueEntry,
    format::GridStyles,
};
use crate::xlsx_filter::DataValidations;
use ironcalc::base::{
    COLUMN_WIDTH_FACTOR,
    expressions::{
        parser::{Node, stringify::to_localized_string},
        types::CellReferenceRC,
        utils::{number_to_column, quote_name},
    },
    language::get_language,
    locale::get_locale,
    types::{Cell, CellXfs, FormulaValue, Link, SpillValue, Worksheet},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::Arc,
};

mod append;
mod arithmetic;
mod consolidate;
mod data_table;
mod entry;
mod fill;
mod goal_seek;
mod merging;
mod scenarios;
mod series;
mod text_columns;
mod width;
use append::{TableAppend, TableExtent, TableRowShift};
pub use arithmetic::PasteOperation;
pub use consolidate::{
    ConsolidationFunction, ConsolidationOptions, ConsolidationPlan, ConsolidationSource,
};
pub use data_table::{DataTableOptions, DataTablePlan, DataTableView};
pub use fill::FillDirection;
pub use goal_seek::{GoalEstimate, GoalSeekPlan, GoalSeekRequest};
pub use merging::{MergeAction, MergeEdit, MergeOutcome};
pub(super) use scenarios::ScenarioReport;
pub use scenarios::{ScenarioEdit, parse_scenario_cells, parse_scenario_results};
use series::SeriesValue;
pub use series::{DateUnit, SeriesKind, SeriesLayout, SeriesOptions};
pub use text_columns::{SplitColumnFormat, SplitDateOrder, TextColumnsPlan, TextSplit};
use width::{TableWidth, TableWidthEdit};

const MAX_ROW: i32 = 1_048_576;
const MAX_COLUMN: i32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GridRange {
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
}

impl GridRange {
    pub fn between(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            top: a.0.min(b.0),
            left: a.1.min(b.1),
            bottom: a.0.max(b.0),
            right: a.1.max(b.1),
        }
    }

    fn for_block(origin: (i32, i32), height: usize, width: usize) -> Result<Self> {
        let last_row = i64::from(origin.0) + height as i64 - 1;
        let last_column = i64::from(origin.1) + width as i64 - 1;
        if origin.0 < 1
            || origin.1 < 1
            || last_row > i64::from(MAX_ROW)
            || last_column > i64::from(MAX_COLUMN)
        {
            return Err("O bloco ultrapassa os limites da planilha.".into());
        }
        Ok(Self::between(origin, (last_row as i32, last_column as i32)))
    }

    pub(crate) fn contains(self, row: i32, column: i32) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&column)
    }

    pub(crate) fn intersection(self, other: Self) -> Option<Self> {
        let area = Self {
            top: self.top.max(other.top),
            left: self.left.max(other.left),
            bottom: self.bottom.min(other.bottom),
            right: self.right.min(other.right),
        };
        (area.top <= area.bottom && area.left <= area.right).then_some(area)
    }

    pub(crate) fn transposed(self) -> Self {
        Self {
            top: self.left,
            left: self.top,
            bottom: self.right,
            right: self.bottom,
        }
    }

    pub(super) fn all(self, includes: impl Fn(i32, i32) -> bool) -> bool {
        (self.top..=self.bottom).all(|row| (self.left..=self.right).all(|col| includes(row, col)))
    }

    pub(super) fn validate(self) -> Result<()> {
        if !(1..=self.bottom).contains(&self.top)
            || self.bottom > MAX_ROW
            || !(1..=self.right).contains(&self.left)
            || self.right > MAX_COLUMN
        {
            return Err("O intervalo ultrapassa os limites da planilha.".into());
        }
        Ok(())
    }
}

#[derive(Default, PartialEq)]
struct CellState {
    cell: Option<Cell>,
    link: Option<Link>,
}

impl CellState {
    fn read(book: &Book, sheet: u32, row: i32, column: i32) -> Result<Self> {
        let worksheet = book.workbook.worksheet(sheet)?;
        Ok(Self {
            cell: worksheet.cell(row, column).map(|cell| cell.into_owned()),
            link: worksheet.links.get(&(row, column)).cloned(),
        })
    }

    fn includes_array(&self) -> bool {
        matches!(
            self.cell,
            Some(Cell::ArrayFormula { .. } | Cell::SpillCell { .. })
        )
    }
}

struct HistoryCell {
    row: i32,
    column: i32,
    previous: CellState,
}

impl HistoryCell {
    fn swap(&mut self, sheet: &mut Worksheet) {
        let key = (self.row, self.column);
        let current = sheet
            .cell(self.row, self.column)
            .map(|cell| cell.into_owned());
        let link = sheet.links.remove(&key);
        if let Some(cell) = std::mem::replace(&mut self.previous.cell, current) {
            sheet.sheet_data.set_cell(self.row, self.column, cell);
        } else {
            sheet.sheet_data.remove_cell(self.row, self.column);
        }
        if let Some(previous) = std::mem::replace(&mut self.previous.link, link) {
            sheet.links.insert(key, previous);
        }
    }
}

pub struct BlockEdit {
    sheet: u32,
    cells: Vec<HistoryCell>,
    tables: Vec<(String, bool)>,
    extents: Vec<TableExtent>,
    widths: Vec<TableWidthEdit>,
    changed_table_records: bool,
    validations: Option<Option<DataValidations>>,
    shift: Option<TableRowShift>,
}

impl BlockEdit {
    pub fn len(&self) -> usize {
        self.cells.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn resized_table(&self) -> bool {
        !self.extents.is_empty() || !self.widths.is_empty()
    }

    pub fn changed_table_view(&self) -> bool {
        self.resized_table() || self.changed_table_records
    }

    pub fn swap(&mut self, book: &mut Book) {
        let values_were_current = book.formula_values_current;
        self.swap_states(book);
        self.recalculate(book, values_were_current);
    }

    fn recalculate(&self, book: &mut Book, values_were_current: bool) {
        const SCALAR_BLOCK_LIMIT: usize = 1024;
        let worksheet = &book.model.workbook.worksheets[self.sheet as usize];
        if values_were_current
            && book.calculation_mode() == super::CalculationMode::Automatic
            && !self.changed_table_view()
            && self.shift.is_none()
            && self.cells.len() <= SCALAR_BLOCK_LIMIT
            && self.cells.iter().all(|entry| {
                let is_constant =
                    |cell: &Cell| !cell.has_formula() && !matches!(cell, Cell::SpillCell { .. });
                entry.previous.cell.as_ref().is_none_or(is_constant)
                    && worksheet
                        .cell(entry.row, entry.column)
                        .as_deref()
                        .is_none_or(is_constant)
            })
        {
            let dirty: Vec<_> = self
                .cells
                .iter()
                .map(|entry| (self.sheet, entry.row, entry.column))
                .collect();
            book.sync_worksheet_filters();
            book.model.evaluate_cached_scalar_changes(&dirty);
            book.formula_values_current = !book.model.calculation_pending();
        } else {
            book.evaluate();
        }
    }

    pub(super) fn swap_states(&mut self, book: &mut Book) {
        let undo_shift = self.shift.as_ref().is_some_and(|shift| shift.applied);
        if !undo_shift && let Some(shift) = &mut self.shift {
            shift.swap(book).expect("prepared table row displacement");
        }
        let sheet = &mut book.model.workbook.worksheets[self.sheet as usize];
        for entry in &mut self.cells {
            entry.swap(sheet);
        }
        for (name, previous) in &mut self.tables {
            std::mem::swap(
                &mut book
                    .table_parts
                    .get_mut(name)
                    .expect("original table")
                    .empty,
                previous,
            );
        }
        for extent in &mut self.extents {
            extent.swap(book);
        }
        for width in &mut self.widths {
            width.swap(book);
        }
        if let Some(alternate) = &mut self.validations {
            let current = book.data_validations.remove(&self.sheet);
            if let Some(previous) = std::mem::replace(alternate, current) {
                book.data_validations.insert(self.sheet, previous);
            }
        }
        if !self.widths.is_empty() {
            book.rebuild_table_parser();
        }
        if undo_shift && let Some(shift) = &mut self.shift {
            shift.swap(book).expect("invertible table row displacement");
        }
    }
}

struct RichCell {
    value: Option<Cell>,
    style: i32,
    formula: Option<Arc<Node>>,
    link: Option<Link>,
}

impl RichCell {
    fn capture(book: &Book, sheet: u32, row: i32, column: i32) -> Result<Option<Self>> {
        let cell = Self::snapshot(book, sheet, row, column)?;
        Ok((!cell.is_array()).then_some(cell))
    }

    fn snapshot(book: &Book, sheet: u32, row: i32, column: i32) -> Result<Self> {
        let worksheet = book.workbook.worksheet(sheet)?;
        let value = worksheet.cell(row, column).map(|cell| cell.into_owned());
        let formula = match &value {
            Some(Cell::CellFormula { f, .. }) => Some(
                book.parsed_formulas[sheet as usize]
                    .get(*f as usize)
                    .ok_or("Fórmula de origem ausente.")?
                    .0
                    .clone(),
            ),
            _ => None,
        };
        Ok(Self {
            style: value.as_ref().map_or(0, Cell::get_style),
            value,
            formula,
            link: worksheet.links.get(&(row, column)).cloned(),
        })
    }

    fn is_array(&self) -> bool {
        matches!(
            self.value,
            Some(Cell::ArrayFormula { .. } | Cell::SpillCell { .. })
        )
    }

    fn has_value(&self) -> bool {
        self.value
            .as_ref()
            .is_some_and(|cell| !matches!(cell, Cell::EmptyCell { .. }))
    }
}

pub struct ClipboardBlock {
    pub text: String,
    cells: Vec<Vec<RichCell>>,
    source_sheet_id: u32,
    source_rows: Vec<i32>,
    source_columns: Vec<i32>,
    source_widths: Vec<f64>,
    contains_arrays: bool,
    validations: Option<DataValidations>,
}

impl ClipboardBlock {
    fn target_at(&self, origin: (i32, i32), transpose: bool) -> Result<GridRange> {
        let (rows, columns) = (self.cells.len(), self.cells[0].len());
        let (height, width) = if transpose {
            (columns, rows)
        } else {
            (rows, columns)
        };
        GridRange::for_block(origin, height, width)
    }

    fn cell_at(
        &self,
        (top, left): (i32, i32),
        row: i32,
        column: i32,
        transpose: bool,
    ) -> &RichCell {
        let (row, column) = ((row - top) as usize, (column - left) as usize);
        if transpose {
            &self.cells[column][row]
        } else {
            &self.cells[row][column]
        }
    }

    fn overlaps_source(&self, sheet_id: u32, destination: GridRange) -> bool {
        self.source_sheet_id == sheet_id
            && self
                .source_rows
                .iter()
                .any(|row| (destination.top..=destination.bottom).contains(row))
            && self
                .source_columns
                .iter()
                .any(|col| (destination.left..=destination.right).contains(col))
    }

    fn validations_for(&self, transpose: bool) -> Option<Cow<'_, DataValidations>> {
        self.validations.as_ref().map(|rules| {
            if transpose {
                Cow::Owned(rules.transposed())
            } else {
                Cow::Borrowed(rules)
            }
        })
    }

    fn check_target(
        &self,
        worksheet: &Worksheet,
        target: GridRange,
        transpose: bool,
    ) -> Result<()> {
        if transpose && self.overlaps_source(worksheet.sheet_id, target) {
            return Err("Escolha um destino que não se sobreponha às células copiadas.".into());
        }
        Ok(())
    }
}

enum WriteValue<'a> {
    Input(String),
    Replacement(String),
    Formula(Node),
    LinkedFormula(String),
    Calculated(FormulaValue),
    TableHeading(String),
    Copied(&'a RichCell, CopyStyle),
    CopiedValue(&'a RichCell, CopyStyle),
    Arithmetic(arithmetic::ArithmeticWrite<'a>),
    Series(SeriesValue<'a>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyStyle {
    Source,
    SourceExceptBorders {
        inherited: i32,
    },
    Destination {
        inherited: i32,
        number_format_source: Option<i32>,
    },
}

impl CopyStyle {
    fn copies_source(self) -> bool {
        !matches!(self, Self::Destination { .. })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum StyleComponent {
    NumberFormat(i32),
    Border(i32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PasteContent {
    All,
    AllExceptBorders,
    Values,
    Formulas,
    ValuesAndNumberFormats,
    FormulasAndNumberFormats,
}

impl PasteContent {
    fn copies_metadata(self) -> bool {
        matches!(self, Self::All | Self::AllExceptBorders)
    }

    fn copy_style(self, inherited: i32, source: i32) -> CopyStyle {
        match self {
            Self::All => CopyStyle::Source,
            Self::AllExceptBorders => CopyStyle::SourceExceptBorders { inherited },
            Self::Values | Self::Formulas => CopyStyle::Destination {
                inherited,
                number_format_source: None,
            },
            Self::ValuesAndNumberFormats | Self::FormulasAndNumberFormats => {
                CopyStyle::Destination {
                    inherited,
                    number_format_source: Some(source),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct PasteOptions {
    pub skip_blanks: bool,
    pub transpose: bool,
}

impl From<bool> for PasteOptions {
    fn from(skip_blanks: bool) -> Self {
        Self {
            skip_blanks,
            transpose: false,
        }
    }
}

fn intern_cell_format(styles: &mut Vec<CellXfs>, format: CellXfs) -> i32 {
    if let Some(index) = styles.iter().position(|candidate| *candidate == format) {
        return index as i32;
    }
    let index = styles.len() as i32;
    styles.push(format);
    index
}

fn append_tsv_field(out: &mut String, field: &str) {
    if field.contains(['\t', '\n', '\r', '"']) {
        out.push('"');
        for symbol in field.chars() {
            if symbol == '"' {
                out.push('"');
            }
            out.push(symbol);
        }
        out.push('"');
    } else {
        out.push_str(field);
    }
}

pub(crate) fn parse_tsv(text: &str) -> Result<Vec<Vec<String>>> {
    parse_tsv_rows(text, usize::MAX)
}

fn parse_tsv_rows(text: &str, max_rows: usize) -> Result<Vec<Vec<String>>> {
    parse_tsv_section(text, max_rows, usize::MAX)
}

fn parse_tsv_section(text: &str, max_rows: usize, max_columns: usize) -> Result<Vec<Vec<String>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut block = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut quote_closed = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.next_if_eq(&'"').is_some() {
                    field.push('"');
                } else {
                    quoted = false;
                    quote_closed = true;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() && !quote_closed => quoted = true,
            '\t' => {
                if record.len() < max_columns {
                    record.push(std::mem::take(&mut field));
                } else {
                    field.clear();
                }
                quote_closed = false;
            }
            '\r' | '\n' => {
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                if record.len() < max_columns {
                    record.push(std::mem::take(&mut field));
                } else {
                    field.clear();
                }
                block.push(std::mem::take(&mut record));
                if block.len() == max_rows {
                    return Ok(block);
                }
                quote_closed = false;
            }
            _ if quote_closed => return Err("Há caracteres depois de um valor entre aspas.".into()),
            _ => field.push(ch),
        }
    }
    if quoted {
        return Err("O texto colado tem um campo entre aspas sem fechamento.".into());
    }
    if !record.is_empty() || !field.is_empty() || quote_closed || block.is_empty() {
        if record.len() < max_columns {
            record.push(field);
        }
        block.push(record);
    }
    Ok(block)
}

impl Book {
    pub fn edit_value(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        value: String,
    ) -> Result<Option<BlockEdit>> {
        match self.prepare_value_entry(sheet, row, column, value)? {
            ValueEntry::Unchanged => Ok(None),
            ValueEntry::Applied(edit) => Ok(edit),
            ValueEntry::Confirm(confirm) => Ok(Some(confirm.accept(self))),
        }
    }

    /// Prepares a value entered in the grid and refreshes its formula dependents
    /// once the edit has been applied.
    pub fn prepare_calculated_value_entry(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        value: String,
    ) -> Result<ValueEntry> {
        let values_were_current = self.formula_values_current;
        let result = self.prepare_value_entry(sheet, row, column, value)?;
        match &result {
            ValueEntry::Applied(Some(edit)) => edit.recalculate(self, values_were_current),
            ValueEntry::Applied(None) => self.evaluate(),
            _ => {}
        }
        Ok(result)
    }

    pub fn prepare_value_entry(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        value: String,
    ) -> Result<ValueEntry> {
        if self.data_table_at(sheet, (row, column)).is_some() {
            return Err("Altere as entradas da Tabela de Dados ou remova o intervalo de resultados inteiro.".into());
        }
        let range = GridRange::for_block((row, column), 1, 1)?;
        let has_value = !value.is_empty();
        let appends = if has_value {
            self.table_appends(sheet, range, |_| true)?
        } else {
            Vec::new()
        };
        let widths = if has_value {
            self.table_widths(
                sheet,
                range,
                |_| true,
                |_| Some(value.strip_prefix('\'').unwrap_or(&value)),
            )?
        } else {
            Vec::new()
        };
        if self.validation_rule(sheet, row, column).is_none()
            && appends.is_empty()
            && widths.is_empty()
            && self
                .table_destination(sheet, row, column, has_value)?
                .is_none()
        {
            let previous = CellState::read(self, sheet, row, column)?;
            self.write_input(sheet, row, column, value)?;
            let current = CellState::read(self, sheet, row, column)?;
            if previous.includes_array() || current.includes_array() {
                return Ok(ValueEntry::Applied(None));
            }
            if previous == current {
                return Ok(ValueEntry::Unchanged);
            }
            return Ok(ValueEntry::Applied(Some(BlockEdit {
                sheet,
                cells: vec![HistoryCell {
                    row,
                    column,
                    previous,
                }],
                tables: Vec::new(),
                extents: Vec::new(),
                widths: Vec::new(),
                changed_table_records: false,
                validations: None,
                shift: None,
            })));
        }
        let writes = std::iter::once((row, column, WriteValue::Input(value)));
        let mut edit = self.write_cells(sheet, writes, &appends, &widths)?;
        let Some(rule) = self
            .validation_rule(sheet, row, column)
            .filter(|rule| has_value && rule.flag("showErrorMessage"))
            .cloned()
        else {
            return Ok(ValueEntry::Applied(Some(edit)));
        };
        let formula = rule.source.has_formulas()
            || self.workbook.worksheets[sheet as usize]
                .cell(row, column)
                .is_some_and(|cell| cell.has_formula());
        if formula {
            self.evaluate();
        }
        let accepted = self.validation_accepts(sheet, (row, column), &rule);
        if matches!(accepted, Ok(true)) {
            return Ok(ValueEntry::Applied(Some(edit)));
        }
        edit.swap_states(self);
        if formula {
            self.evaluate();
        }
        accepted?;
        ValidationConfirmation::from_rejected_rule(&rule, edit)
    }

    pub fn copy_grid(&self, sheet: u32, range: GridRange) -> Result<ClipboardBlock> {
        self.copy_grid_with_visibility(sheet, range, false, None)
    }

    pub fn copy_visible_grid(&self, sheet: u32, range: GridRange) -> Result<ClipboardBlock> {
        self.copy_grid_with_visibility(sheet, range, true, None)
    }

    pub fn copy_cell_areas(
        &self,
        sheet: u32,
        areas: &super::CellAreas,
        visible_only: bool,
    ) -> Result<ClipboardBlock> {
        if !areas.has_matching_columns() {
            return Err(
                "Para copiar áreas separadas, selecione as mesmas colunas em cada linha.".into(),
            );
        }
        self.copy_grid_with_visibility(sheet, areas.bounds(), visible_only, Some(areas))
    }

    fn copy_grid_with_visibility(
        &self,
        sheet: u32,
        range: GridRange,
        visible_columns_only: bool,
        areas: Option<&super::CellAreas>,
    ) -> Result<ClipboardBlock> {
        if range.top < 1 || range.left < 1 || range.bottom > MAX_ROW || range.right > MAX_COLUMN {
            return Err("A seleção ultrapassa os limites da planilha.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut columns = Vec::new();
        for column in range.left..=range.right {
            if areas.is_none_or(|areas| areas.has_column(column))
                && (!visible_columns_only || !worksheet.is_column_hidden(column)?)
            {
                columns.push(column);
            }
        }
        if columns.is_empty() {
            return Err("A seleção não contém células visíveis.".into());
        }
        let hidden: HashSet<_> = worksheet
            .rows
            .iter()
            .filter(|row| row.hidden)
            .map(|row| row.r)
            .collect();
        let rows = (range.top..=range.bottom).filter(|row| {
            !hidden.contains(row)
                && !worksheet.outline.rows.hides(*row)
                && areas.is_none_or(|areas| areas.has_row(*row))
        });
        self.capture_grid(sheet, range, columns, rows, true)
    }

    pub(super) fn capture_grid(
        &self,
        sheet: u32,
        range: GridRange,
        columns: Vec<i32>,
        rows: impl IntoIterator<Item = i32>,
        clipboard: bool,
    ) -> Result<ClipboardBlock> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let source_widths = columns
            .iter()
            .map(|&column| {
                worksheet
                    .get_actual_column_width(column)
                    .map(|width| width / COLUMN_WIDTH_FACTOR)
            })
            .collect::<Result<Vec<_>>>()?;
        let styles = GridStyles::new(worksheet, range, columns.iter().copied())?;
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut contains_arrays = false;
        let rules = self.data_validations.get(&sheet).filter(|_| clipboard);
        let mut copied_rows = Vec::new();
        for row in rows {
            copied_rows.push(row);
            let mut captured = Vec::new();
            for (index, &column) in columns.iter().enumerate() {
                if clipboard {
                    if index != 0 {
                        text.push('\t');
                    }
                    append_tsv_field(
                        &mut text,
                        &self.get_formatted_cell_value(sheet, row, column)?,
                    );
                }
                let mut cell = RichCell::snapshot(self, sheet, row, column)?;
                if cell.value.is_none() {
                    cell.style = styles.inherited(row, index);
                }
                contains_arrays |= cell.is_array();
                captured.push(cell);
            }
            cells.push(captured);
            if clipboard {
                text.push_str("\r\n");
            }
        }
        if cells.is_empty() {
            return Err("A seleção não contém células visíveis.".into());
        }
        let validations = rules.and_then(|rules| rules.copied(&copied_rows, &columns));
        Ok(ClipboardBlock {
            text,
            cells,
            source_sheet_id: worksheet.sheet_id,
            source_rows: copied_rows,
            source_columns: columns,
            source_widths,
            contains_arrays,
            validations,
        })
    }

    pub fn paste_grid(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_cell_contents(sheet, origin, data, PasteContent::All, false)
    }

    pub fn paste_values(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_cell_contents(sheet, origin, data, PasteContent::Values, false)
    }

    pub fn paste_formulas(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_cell_contents(sheet, origin, data, PasteContent::Formulas, false)
    }

    pub fn paste_values_and_number_formats(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_cell_contents(
            sheet,
            origin,
            data,
            PasteContent::ValuesAndNumberFormats,
            false,
        )
    }

    pub fn paste_formulas_and_number_formats(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_cell_contents(
            sheet,
            origin,
            data,
            PasteContent::FormulasAndNumberFormats,
            false,
        )
    }

    pub fn paste_formats(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(StyleEdit, GridRange)> {
        self.paste_formats_with(sheet, origin, data, false)
    }

    pub fn paste_formats_with(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
        options: impl Into<PasteOptions>,
    ) -> Result<(StyleEdit, GridRange)> {
        let PasteOptions {
            skip_blanks,
            transpose,
        } = options.into();
        let range = data.target_at(origin, transpose)?;
        data.check_target(self.workbook.worksheet(sheet)?, range, transpose)?;
        let mut variants = HashMap::new();
        let includes = |row, column| data.cell_at(origin, row, column, transpose).has_value();
        let edit = self.restyle_grid(
            sheet,
            range,
            skip_blanks.then_some(&includes as &dyn Fn(i32, i32) -> bool),
            |book, row, column, destination| {
                let source = data.cell_at(origin, row, column, transpose).style;
                if source == destination {
                    return Ok(destination);
                }
                let styles = &mut book.model.workbook.styles.cell_xfs;
                let destination = styles
                    .get(destination as usize)
                    .ok_or("Formato de destino inválido.")?;
                let source_style = styles
                    .get(source as usize)
                    .ok_or("Formato de origem inválido.")?;
                let quote_prefix = destination.quote_prefix;
                let protection = destination.apply_protection;
                if (source_style.quote_prefix, source_style.apply_protection)
                    == (quote_prefix, protection)
                {
                    return Ok(source);
                }
                let key = (source, quote_prefix, protection);
                if let Some(&index) = variants.get(&key) {
                    return Ok(index);
                }
                let mut style = source_style.clone();
                style.quote_prefix = quote_prefix;
                style.apply_protection = protection;
                let index = intern_cell_format(styles, style);
                variants.insert(key, index);
                Ok(index)
            },
        )?;
        Ok((edit, range))
    }

    pub fn paste_validation(
        &mut self,
        sheet: u32,
        selection: GridRange,
        data: &ClipboardBlock,
    ) -> Result<(Option<ListValidationEdit>, GridRange)> {
        self.paste_validation_with(sheet, selection, data, false)
    }

    pub fn paste_validation_with(
        &mut self,
        sheet: u32,
        selection: GridRange,
        data: &ClipboardBlock,
        options: impl Into<PasteOptions>,
    ) -> Result<(Option<ListValidationEdit>, GridRange)> {
        let PasteOptions {
            skip_blanks,
            transpose,
        } = options.into();
        let worksheet = self.workbook.worksheet(sheet)?;
        selection.validate()?;
        let height = data.cells.len();
        let width = data.cells[0].len();
        let single = height == 1 && width == 1;
        let origin = (selection.top, selection.left);
        let destination = if single {
            selection
        } else {
            data.target_at(origin, transpose)?
        };
        data.check_target(worksheet, destination, transpose)?;
        let current = self.data_validations.get(&sheet);
        if (skip_blanks && single && !data.cells[0][0].has_value())
            || (data.validations.is_none()
                && current.is_none_or(|rules| !rules.overlaps(destination)))
        {
            return Ok((None, destination));
        }
        let empty = DataValidations::default();
        let current = current.unwrap_or(&empty);
        let copied = data.validations_for(transpose);
        let next = if skip_blanks && !single {
            current.pasted_sparse(destination, copied.as_deref(), |row, col| {
                data.cell_at(origin, row, col, transpose).has_value()
            })
        } else {
            current.pasted(destination, copied.as_deref(), single)
        };
        Ok((ListValidationEdit::apply(self, sheet, next), destination))
    }

    pub fn paste_column_widths(
        &mut self,
        sheet: u32,
        selection: GridRange,
        data: &ClipboardBlock,
    ) -> Result<Option<super::DimensionEdit>> {
        selection.validate()?;
        let widths = &data.source_widths;
        let selected = (selection.right - selection.left + 1) as usize;
        let count = if selected.is_multiple_of(widths.len()) {
            selected
        } else {
            widths.len()
        };
        let range = GridRange::for_block((selection.top, selection.left), 1, count)?;
        self.apply_column_widths(sheet, range.left, range.right, widths)
    }

    pub fn paste_link(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
    ) -> Result<(BlockEdit, GridRange)> {
        let range =
            GridRange::for_block(origin, data.source_rows.len(), data.source_columns.len())?;
        let (source_index, source_sheet) = self
            .workbook
            .worksheets
            .iter()
            .enumerate()
            .find(|(_, worksheet)| worksheet.sheet_id == data.source_sheet_id)
            .ok_or("A aba de origem do vínculo já não está disponível.")?;
        let same_sheet = sheet as usize == source_index;
        if same_sheet && data.overlaps_source(source_sheet.sheet_id, range) {
            return Err("O destino do vínculo se sobrepõe às células copiadas.".into());
        }
        let sheet_prefix = if same_sheet {
            "=".to_owned()
        } else {
            format!("={}!", quote_name(&source_sheet.name))
        };
        let references: Vec<_> = data
            .source_columns
            .iter()
            .map(|&col| {
                let column = number_to_column(col).expect("valid copied column");
                format!("{sheet_prefix}${column}$")
            })
            .collect();
        let appends = self.table_appends(sheet, range, |_| true)?;
        let writes = data
            .source_rows
            .iter()
            .enumerate()
            .flat_map(|(row, source_row)| {
                references.iter().enumerate().map(move |(column, prefix)| {
                    (
                        origin.0 + row as i32,
                        origin.1 + column as i32,
                        WriteValue::LinkedFormula(format!("{prefix}{source_row}")),
                    )
                })
            });
        let edit = self.write_block(sheet, writes, &appends, &[])?;
        Ok((edit, range))
    }

    pub fn paste_cell_contents(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        data: &ClipboardBlock,
        content: PasteContent,
        options: impl Into<PasteOptions>,
    ) -> Result<(BlockEdit, GridRange)> {
        let PasteOptions {
            skip_blanks,
            transpose,
        } = options.into();
        let includes =
            |row, col| !skip_blanks || data.cell_at(origin, row, col, transpose).has_value();
        if content == PasteContent::All && data.contains_arrays && !transpose {
            return self.paste_text_filtered(sheet, origin, &data.text, includes);
        }
        if data.contains_arrays
            && matches!(
                content,
                PasteContent::Formulas | PasteContent::FormulasAndNumberFormats
            )
        {
            return Err("Colar fórmulas exige fórmulas escalares. Use Colar valores para os resultados matriciais.".into());
        }
        let values_only = matches!(
            content,
            PasteContent::Values | PasteContent::ValuesAndNumberFormats
        );
        let range = data.target_at(origin, transpose)?;
        let worksheet = self.workbook.worksheet(sheet)?;
        data.check_target(worksheet, range, transpose)?;
        let has_value = |overlap: GridRange| {
            (overlap.top..=overlap.bottom).any(|row| {
                (overlap.left..=overlap.right)
                    .any(|column| data.cell_at(origin, row, column, transpose).has_value())
            })
        };
        let mut appends = self.table_appends(sheet, range, has_value)?;
        let mut widths = if self
            .workbook
            .tables
            .values()
            .any(|table| table.sheet_name == worksheet.name)
        {
            let header = if transpose {
                parse_tsv_section(&data.text, data.cells.len(), 1)?
            } else {
                parse_tsv_rows(&data.text, 1)?
            };
            self.table_widths(sheet, range, has_value, |column| {
                let offset = (column - origin.1) as usize;
                if transpose {
                    header.get(offset)?.first().map(String::as_str)
                } else {
                    header[0].get(offset).map(String::as_str)
                }
            })?
        } else {
            Vec::new()
        };
        if skip_blanks {
            let complete = |added: GridRange| {
                range
                    .intersection(added)
                    .is_none_or(|area| area.all(includes))
            };
            appends.retain(|append| complete(append.added_area()));
            widths.retain(|width| complete(width.added_area()));
        }
        let inherited_styles = if content != PasteContent::All {
            Some(GridStyles::new(worksheet, range, range.left..=range.right)?)
        } else {
            None
        };
        let inherited_styles = inherited_styles.as_ref();
        let writes = (range.top..=range.bottom).flat_map(|row| {
            (range.left..=range.right).filter_map(move |column| {
                if !includes(row, column) {
                    return None;
                }
                let cell = data.cell_at(origin, row, column, transpose);
                let inherited = inherited_styles.map_or(0, |styles| {
                    styles.inherited(row, (column - range.left) as usize)
                });
                let style = content.copy_style(inherited, cell.style);
                let value = if values_only || cell.is_array() {
                    WriteValue::CopiedValue(cell, style)
                } else {
                    WriteValue::Copied(cell, style)
                };
                Some((row, column, value))
            })
        });
        let mut edit = self.write_block(sheet, writes, &appends, &widths)?;
        if content.copies_metadata()
            && !edit.is_empty()
            && (data.validations.is_some() || self.data_validations.contains_key(&sheet))
        {
            let prior = self
                .data_validations
                .get(&sheet)
                .cloned()
                .unwrap_or_default();
            let copied = data.validations_for(transpose);
            let updated = if skip_blanks {
                prior.pasted_sparse(range, copied.as_deref(), includes)
            } else {
                prior.pasted(range, copied.as_deref(), false)
            };
            if updated != prior {
                self.replace_block_rules(&mut edit, updated);
            }
        }
        Ok((edit, range))
    }

    fn apply_copied_style(
        &mut self,
        sheet: u32,
        (row, column): (i32, i32),
        component: Option<StyleComponent>,
        cache: &mut HashMap<(i32, StyleComponent), i32>,
    ) -> Result<()> {
        let Some(component) = component else {
            return Ok(());
        };
        let worksheet = &self.model.workbook.worksheets[sheet as usize];
        let destination = worksheet
            .cell(row, column)
            .ok_or("Célula ausente após a colagem.")?
            .get_style();
        let styles = &mut self.model.workbook.styles.cell_xfs;
        let target = styles
            .get(destination as usize)
            .ok_or("Formato de destino inválido.")?;
        let replaced = match component {
            StyleComponent::NumberFormat(source) => {
                let source = styles
                    .get(source as usize)
                    .ok_or("Formato de origem inválido.")?;
                if target.num_fmt_id == source.num_fmt_id {
                    return Ok(());
                }
                StyleComponent::NumberFormat(source.num_fmt_id)
            }
            StyleComponent::Border(original) => {
                let original = styles
                    .get(original as usize)
                    .ok_or("Formato de destino inválido.")?;
                if target.border_id == original.border_id
                    && (target.apply_border || target.xf_id == original.xf_id)
                {
                    return Ok(());
                }
                StyleComponent::Border(original.border_id)
            }
        };
        let key = (destination, replaced);
        let index = if let Some(&index) = cache.get(&key) {
            index
        } else {
            let mut merged = target.clone();
            match replaced {
                StyleComponent::NumberFormat(id) => {
                    merged.num_fmt_id = id;
                    merged.apply_number_format = true;
                }
                StyleComponent::Border(id) => {
                    merged.border_id = id;
                    merged.apply_border = true;
                }
            }
            let index = intern_cell_format(styles, merged);
            cache.insert(key, index);
            index
        };
        self.model.workbook.worksheets[sheet as usize].set_cell_style(row, column, index)
    }

    fn write_copied_value(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        source: &RichCell,
        formatting: CopyStyle,
    ) -> Result<()> {
        let s = match formatting {
            CopyStyle::Source | CopyStyle::SourceExceptBorders { .. } => source.style,
            CopyStyle::Destination { inherited, .. } => self
                .workbook
                .worksheet(sheet)?
                .cell(row, column)
                .map_or(inherited, |cell| cell.get_style()),
        };
        let text = |book: &mut Self, value: &str| -> Result<Cell> {
            // Keep the style already chosen when the model interns the literal text.
            book.model.workbook.worksheets[sheet as usize]
                .sheet_data
                .set_cell(row, column, Cell::EmptyCell { s });
            book.model
                .update_cell_with_text(sheet, row, column, value)?;
            let mut stored = book
                .workbook
                .worksheet(sheet)?
                .cell(row, column)
                .ok_or("Valor de texto ausente depois da colagem.")?
                .into_owned();
            stored.set_style(s);
            Ok(stored)
        };
        let cell = match &source.value {
            Some(Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. }) => match v {
                FormulaValue::Number(v) => Cell::NumberCell { v: *v, s },
                FormulaValue::Boolean(v) => Cell::BooleanCell { v: *v, s },
                FormulaValue::Text(v) => text(self, v)?,
                FormulaValue::Error { ei, .. } => Cell::ErrorCell { ei: ei.clone(), s },
                FormulaValue::Unevaluated => {
                    return Err("A fórmula copiada ainda não foi calculada.".into());
                }
            },
            Some(Cell::SpillCell { v, .. }) => match v {
                SpillValue::Number(v) => Cell::NumberCell { v: *v, s },
                SpillValue::Boolean(v) => Cell::BooleanCell { v: *v, s },
                SpillValue::Text(v) => text(self, v)?,
                SpillValue::Error(ei) => Cell::ErrorCell { ei: ei.clone(), s },
            },
            Some(cell) => {
                let mut cell = cell.clone();
                cell.set_style(s);
                cell
            }
            None => Cell::EmptyCell { s },
        };
        let worksheet = &mut self.model.workbook.worksheets[sheet as usize];
        worksheet.sheet_data.set_cell(row, column, cell);
        if let Some(link) = &source.link
            && formatting.copies_source()
        {
            worksheet.links.insert((row, column), link.clone());
        } else {
            worksheet.links.remove(&(row, column));
        }
        Ok(())
    }

    pub fn paste_text(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        text: &str,
    ) -> Result<(BlockEdit, GridRange)> {
        self.paste_text_filtered(sheet, origin, text, |_, _| true)
    }

    fn paste_text_filtered(
        &mut self,
        sheet: u32,
        origin: (i32, i32),
        text: &str,
        includes: impl Fn(i32, i32) -> bool + Copy,
    ) -> Result<(BlockEdit, GridRange)> {
        let grid = parse_tsv(text)?;
        let width = grid.iter().map(Vec::len).max().unwrap_or(1);
        let range = GridRange::for_block(origin, grid.len(), width)?;
        let has_value = |overlap: GridRange| {
            (overlap.top..=overlap.bottom).any(|row| {
                let cells = &grid[(row - origin.0) as usize];
                (overlap.left..=overlap.right).any(|column| {
                    cells
                        .get((column - origin.1) as usize)
                        .is_some_and(|text| !text.is_empty())
                })
            })
        };
        let mut appends = self.table_appends(sheet, range, has_value)?;
        let mut widths = self.table_widths(sheet, range, has_value, |column| {
            grid[0]
                .get((column - origin.1) as usize)
                .map(|value| value.strip_prefix('\'').unwrap_or(value))
        })?;
        let complete = |added: GridRange| {
            range
                .intersection(added)
                .is_none_or(|area| area.all(includes))
        };
        appends.retain(|append| complete(append.added_area()));
        widths.retain(|width| complete(width.added_area()));
        let writes = grid
            .into_iter()
            .enumerate()
            .flat_map(|(offset, mut cells)| {
                cells.resize(width, String::new());
                cells
                    .into_iter()
                    .enumerate()
                    .filter_map(move |(column, text)| {
                        let row = origin.0 + offset as i32;
                        let column = origin.1 + column as i32;
                        includes(row, column).then_some((row, column, WriteValue::Input(text)))
                    })
            });
        self.write_block(sheet, writes, &appends, &widths)
            .map(|edit| (edit, range))
    }

    pub fn clear_grid(&mut self, sheet: u32, range: GridRange) -> Result<BlockEdit> {
        range.validate()?;
        if self
            .data_table_at(sheet, (range.top, range.left))
            .is_some_and(|view| view.body == range)
        {
            return self
                .remove_data_table(sheet, (range.top, range.left))
                .map(|(edit, _)| edit);
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let merges: Vec<_> = worksheet
            .merged_cells
            .iter()
            .copied()
            .filter(|merge| {
                merge.intersects(
                    range.top,
                    range.left,
                    range.right - range.left + 1,
                    range.bottom - range.top + 1,
                )
            })
            .collect();
        if merges.iter().any(|merge| {
            !range.contains(merge.row, merge.column)
                || !range.contains(merge.last_row(), merge.last_column())
        }) {
            return Err("Inclua toda a célula mesclada para limpar seu conteúdo.".into());
        }
        self.clear_stored_cells(sheet, range, true, |row, column| {
            !merges.iter().any(|merge| {
                merge.contains(row, column) && (merge.row, merge.column) != (row, column)
            })
        })
    }

    pub fn clear_cell_areas(&mut self, sheet: u32, areas: &super::CellAreas) -> Result<BlockEdit> {
        self.clear_stored_cells(sheet, areas.bounds(), true, |row, column| {
            areas.contains(row, column)
        })
    }

    fn clear_stored_cells(
        &mut self,
        sheet: u32,
        range: GridRange,
        skip_hidden: bool,
        includes: impl Fn(i32, i32) -> bool,
    ) -> Result<BlockEdit> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let hidden: HashSet<_> = worksheet
            .rows
            .iter()
            .filter(|row| skip_hidden && row.hidden && (range.top..=range.bottom).contains(&row.r))
            .map(|row| row.r)
            .collect();
        let data = &worksheet.sheet_data;
        let eligible = |row, column| {
            !hidden.contains(&row)
                && (!skip_hidden || !worksheet.outline.rows.hides(row))
                && includes(row, column)
        };
        let mut targets: Vec<_> = data
            .cells_in_rectangle(range.top, range.left, range.bottom, range.right)
            .filter_map(|(row, column, cell)| {
                (!hidden.contains(&row)
                    && !matches!(&*cell, Cell::EmptyCell { .. })
                    && includes(row, column))
                .then_some((row, column))
            })
            .collect();
        if !worksheet.links.is_empty() {
            targets.extend(
                worksheet
                    .links
                    .keys()
                    .copied()
                    .filter(|&(row, column)| range.contains(row, column) && eligible(row, column)),
            );
            targets.sort_unstable();
            targets.dedup();
        }
        let writes = targets
            .into_iter()
            .map(|(row, column)| (row, column, WriteValue::Input(String::new())));
        self.write_block(sheet, writes, &[], &[])
    }

    fn write_block<'a>(
        &mut self,
        sheet: u32,
        writes: impl Iterator<Item = (i32, i32, WriteValue<'a>)>,
        appends: &[TableAppend],
        widths: &[TableWidth],
    ) -> Result<BlockEdit> {
        let values_were_current = self.formula_values_current;
        let edit = self.write_cells(sheet, writes, appends, widths)?;
        if !edit.is_empty() {
            edit.recalculate(self, values_were_current);
        }
        Ok(edit)
    }

    pub(super) fn write_replacements(
        &mut self,
        sheet: u32,
        changes: Vec<(i32, i32, String)>,
    ) -> Result<BlockEdit> {
        self.write_cells(
            sheet,
            changes
                .into_iter()
                .map(|(row, column, value)| (row, column, WriteValue::Replacement(value))),
            &[],
            &[],
        )
    }

    pub(super) fn write_formula_changes(
        &mut self,
        sheet: u32,
        changes: Vec<(i32, i32, Node)>,
    ) -> Result<BlockEdit> {
        self.write_cells(
            sheet,
            changes
                .into_iter()
                .map(|(row, column, node)| (row, column, WriteValue::Formula(node))),
            &[],
            &[],
        )
    }

    pub(super) fn write_table_headings(
        &mut self,
        sheet: u32,
        row: i32,
        start: i32,
        headings: Vec<String>,
    ) -> Result<BlockEdit> {
        self.write_cells(
            sheet,
            headings.into_iter().enumerate().map(|(offset, heading)| {
                (
                    row,
                    start + offset as i32,
                    WriteValue::TableHeading(heading),
                )
            }),
            &[],
            &[],
        )
    }

    fn write_table_heading(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        heading: &str,
    ) -> Result<()> {
        let mut style = self.model.get_style_for_cell(sheet, row, column)?;
        style.quote_prefix = false;
        self.model
            .update_cell_with_text(sheet, row, column, heading)?;
        self.model.set_cell_style(sheet, row, column, &style)
    }

    fn write_cells<'a>(
        &mut self,
        sheet: u32,
        writes: impl Iterator<Item = (i32, i32, WriteValue<'a>)>,
        appends: &[TableAppend],
        widths: &[TableWidth],
    ) -> Result<BlockEdit> {
        let mut edit = BlockEdit {
            sheet,
            cells: Vec::new(),
            tables: self
                .table_parts
                .iter()
                .map(|(name, table)| (name.clone(), table.empty))
                .collect(),
            extents: Vec::new(),
            widths: Vec::new(),
            changed_table_records: false,
            validations: None,
            shift: None,
        };
        let sheet_name = self.workbook.worksheet(sheet)?.name.clone();
        let language = get_language(&self.get_language())?;
        let locale = get_locale(&self.get_locale())?;
        for append in appends {
            edit.extents.push(append.extend(self));
            if let Some(updated) = self
                .data_validations
                .get(&sheet)
                .and_then(|rules| rules.followed_table(append.added_area()))
            {
                self.replace_block_rules(&mut edit, updated);
            }
        }
        if !widths.is_empty() {
            for width in widths {
                edit.widths.push(width.extend(self));
            }
            self.rebuild_table_parser();
        }
        let mut copied_styles = HashMap::new();
        let mut unquoted_formats = HashMap::new();
        let mut series_styles = HashMap::new();
        for (row, column, value) in writes {
            let result = (|| -> Result<()> {
                let worksheet = self.workbook.worksheet(sheet)?;
                let original = worksheet.cell(row, column).map(|cell| cell.into_owned());
                if worksheet.is_covered_cell(row, column) {
                    return Err("A seleção inclui o interior de uma célula mesclada.".into());
                }
                if matches!(
                    original,
                    Some(Cell::ArrayFormula { .. } | Cell::SpillCell { .. })
                ) {
                    return Err(
                        "A seleção inclui uma fórmula matricial ou seu intervalo de resultados."
                            .into(),
                    );
                }
                let location = (row, column);
                let original_link = worksheet.links.get(&location).cloned();
                let formatting = match &value {
                    WriteValue::Copied(_, formatting) | WriteValue::CopiedValue(_, formatting) => {
                        Some(*formatting)
                    }
                    WriteValue::Arithmetic(update) => Some(update.formatting),
                    _ => None,
                };
                let component = match formatting {
                    Some(CopyStyle::Destination {
                        number_format_source,
                        ..
                    }) => number_format_source.map(StyleComponent::NumberFormat),
                    Some(CopyStyle::SourceExceptBorders { inherited }) => {
                        Some(StyleComponent::Border(
                            original.as_ref().map_or(inherited, Cell::get_style),
                        ))
                    }
                    _ => None,
                };
                edit.cells.push(HistoryCell {
                    row,
                    column,
                    previous: CellState {
                        cell: original,
                        link: original_link,
                    },
                });
                let appended = appends
                    .iter()
                    .find_map(|append| append.column_at(row, column));
                if let Some(heading) = widths
                    .iter()
                    .find_map(|width| width.heading_at(row, column))
                {
                    if let WriteValue::Copied(copied, formatting)
                    | WriteValue::CopiedValue(copied, formatting) = &value
                        && formatting.copies_source()
                        && (copied.value.is_some() || *formatting != CopyStyle::Source)
                    {
                        self.model.workbook.worksheets[sheet as usize]
                            .sheet_data
                            .set_cell(row, column, Cell::EmptyCell { s: copied.style });
                    }
                    self.write_table_heading(sheet, row, column, heading)?;
                    return self.apply_copied_style(sheet, location, component, &mut copied_styles);
                }
                match value {
                    WriteValue::Input(input) => {
                        if let Some(appended) = appended {
                            appended.prepare_input(self, sheet, row, column)?;
                        }
                        self.write_input(sheet, row, column, input)?;
                    }
                    WriteValue::TableHeading(heading) => {
                        self.write_table_heading(sheet, row, column, &heading)?;
                    }
                    WriteValue::LinkedFormula(formula) => {
                        let table = self.table_destination(sheet, row, column, true)?;
                        if let Some(appended) = appended {
                            appended.prepare_input(self, sheet, row, column)?;
                        }
                        self.model
                            .update_cell_with_formula(sheet, row, column, formula)?;
                        self.model.workbook.worksheets[sheet as usize]
                            .links
                            .remove(&location);
                        self.mark_table_data(table);
                    }
                    WriteValue::Calculated(value) => {
                        let table = self.table_destination(sheet, row, column, true)?;
                        match value {
                            FormulaValue::Number(value) => self
                                .model
                                .update_cell_with_number(sheet, row, column, value)?,
                            FormulaValue::Text(value) => self
                                .model
                                .update_cell_with_text(sheet, row, column, &value)?,
                            FormulaValue::Boolean(value) => self
                                .model
                                .update_cell_with_bool(sheet, row, column, value)?,
                            FormulaValue::Error { ei, .. } => {
                                let s = self.model.get_cell_style_index(sheet, row, column)?;
                                self.model.workbook.worksheets[sheet as usize]
                                    .sheet_data
                                    .set_cell(row, column, Cell::ErrorCell { ei, s });
                            }
                            FormulaValue::Unevaluated => {
                                return Err("A consolidação não produziu um valor.".into());
                            }
                        }
                        self.model.workbook.worksheets[sheet as usize]
                            .links
                            .remove(&location);
                        self.mark_table_data(table);
                    }
                    WriteValue::Replacement(input) => {
                        let table =
                            self.table_destination(sheet, row, column, !input.is_empty())?;
                        let style_index = edit
                            .cells
                            .last()
                            .and_then(|entry| entry.previous.cell.as_ref())
                            .map_or(0, Cell::get_style);
                        let formatted = self
                            .workbook
                            .styles
                            .cell_xfs
                            .get(style_index as usize)
                            .is_some_and(|style| style.num_fmt_id != 0);
                        let format = if formatted {
                            Some(self.model.get_style_for_cell(sheet, row, column)?.num_fmt)
                        } else {
                            None
                        };
                        self.model.set_user_input(sheet, row, column, input)?;
                        if let Some(num_fmt) = format {
                            let mut style = self.model.get_style_for_cell(sheet, row, column)?;
                            if style.num_fmt != num_fmt {
                                style.num_fmt = num_fmt;
                                self.model.set_cell_style(sheet, row, column, &style)?;
                            }
                        }
                        if self.workbook.worksheets[sheet as usize]
                            .cell(row, column)
                            .and_then(|cell| cell.get_formula())
                            .and_then(|index| {
                                self.parsed_formulas[sheet as usize].get(index as usize)
                            })
                            .is_some_and(|(node, _)| {
                                matches!(node.as_ref(), Node::ParseErrorKind { .. })
                            })
                        {
                            return Err("A substituição produziria uma fórmula inválida.".into());
                        }
                        self.mark_table_data(table);
                    }
                    WriteValue::Formula(node) => {
                        let table = self.table_destination(sheet, row, column, true)?;
                        let style = self.model.get_cell_style_index(sheet, row, column)?;
                        let index = self.model.register_shared_formula(sheet, node)?;
                        self.model
                            .workbook
                            .worksheet_mut(sheet)?
                            .set_cell_with_formula(row, column, index, style)?;
                        self.mark_table_data(table);
                    }
                    WriteValue::Copied(source, formatting) => {
                        let table =
                            self.table_destination(sheet, row, column, source.has_value())?;
                        let s = match formatting {
                            CopyStyle::Source => source.value.as_ref().map_or(0, Cell::get_style),
                            CopyStyle::SourceExceptBorders { .. } => source.style,
                            CopyStyle::Destination { inherited, .. } => {
                                if let Some(appended) = appended {
                                    appended.prepare_input(self, sheet, row, column)?;
                                }
                                self.workbook
                                    .worksheet(sheet)?
                                    .cell(row, column)
                                    .map_or(inherited, |cell| cell.get_style())
                            }
                        };
                        match (&source.value, &source.formula) {
                            (_, Some(formula)) => {
                                let target = CellReferenceRC {
                                    sheet: sheet_name.clone(),
                                    row,
                                    column,
                                };
                                let body = to_localized_string(formula, &target, locale, language);
                                self.model.update_cell_with_formula(
                                    sheet,
                                    row,
                                    column,
                                    format!("={body}"),
                                )?;
                                let worksheet = &mut self.model.workbook.worksheets[sheet as usize];
                                let index = worksheet
                                    .cell(row, column)
                                    .and_then(|written| written.get_formula())
                                    .ok_or("Fórmula da célula colada ausente.")?;
                                worksheet.set_cell_with_formula(row, column, index, s)?;
                            }
                            (Some(cell), None) => {
                                let mut cell = cell.clone();
                                cell.set_style(s);
                                self.model.workbook.worksheets[sheet as usize]
                                    .sheet_data
                                    .set_cell(row, column, cell);
                            }
                            (None, None) if formatting == CopyStyle::Source => {
                                self.model.workbook.worksheets[sheet as usize]
                                    .sheet_data
                                    .remove_cell(row, column);
                            }
                            (None, None) => {
                                self.model.workbook.worksheets[sheet as usize]
                                    .sheet_data
                                    .set_cell(row, column, Cell::EmptyCell { s });
                            }
                        }
                        let links = &mut self.model.workbook.worksheets[sheet as usize].links;
                        if let Some(link) = &source.link
                            && formatting.copies_source()
                        {
                            links.insert(location, link.clone());
                        } else {
                            links.remove(&location);
                        }
                        self.mark_table_data(table);
                        if formatting.copies_source()
                            && let Some(appended) = appended
                        {
                            appended.format_paste(self, sheet, row, column)?;
                        }
                    }
                    WriteValue::CopiedValue(source, formatting) => {
                        let table =
                            self.table_destination(sheet, row, column, source.has_value())?;
                        if let Some(appended) = appended {
                            appended.prepare_input(self, sheet, row, column)?;
                        }
                        self.write_copied_value(sheet, row, column, source, formatting)?;
                        self.mark_table_data(table);
                    }
                    WriteValue::Arithmetic(update) => {
                        let table = self.table_destination(sheet, row, column, true)?;
                        let target = edit
                            .cells
                            .last()
                            .and_then(|entry| entry.previous.cell.as_ref());
                        self.write_arithmetic(
                            sheet,
                            location,
                            target,
                            update,
                            language,
                            locale,
                            &mut unquoted_formats,
                        )?;
                        self.mark_table_data(table);
                    }
                    WriteValue::Series(value) => {
                        let table = self.table_destination(sheet, row, column, true)?;
                        match value {
                            SeriesValue::Number(number, format) => {
                                self.model
                                    .update_cell_with_number(sheet, row, column, number)?;
                                if let Some(format) = format {
                                    let style =
                                        self.model.get_cell_style_index(sheet, row, column)?;
                                    let key = (style, format);
                                    if let Some(&cached) = series_styles.get(&key) {
                                        self.model.workbook.worksheets[sheet as usize]
                                            .set_cell_style(row, column, cached)?;
                                    } else {
                                        let mut format_style =
                                            self.model.get_style_for_cell(sheet, row, column)?;
                                        format_style.num_fmt = format.into();
                                        self.model.set_cell_style(
                                            sheet,
                                            row,
                                            column,
                                            &format_style,
                                        )?;
                                        let cached =
                                            self.model.get_cell_style_index(sheet, row, column)?;
                                        series_styles.insert(key, cached);
                                    }
                                }
                            }
                            SeriesValue::Text(text) => {
                                self.model
                                    .update_cell_with_text(sheet, row, column, &text)?;
                            }
                        }
                        self.model.workbook.worksheets[sheet as usize]
                            .links
                            .remove(&location);
                        self.mark_table_data(table);
                    }
                }
                if matches!(
                    self.workbook.worksheets[sheet as usize]
                        .cell(row, column)
                        .as_deref(),
                    Some(Cell::ArrayFormula { .. })
                ) {
                    return Err("A edição em bloco exige fórmulas escalares.".into());
                }
                self.apply_copied_style(sheet, location, component, &mut copied_styles)
            })();
            if let Err(error) = result {
                edit.swap_states(self);
                return Err(error);
            }
        }
        for append in appends {
            if let Err(error) = append.fill(self, &mut edit) {
                edit.swap_states(self);
                return Err(error);
            }
        }
        for width in widths {
            if let Err(error) = width.fill(self, &mut edit) {
                edit.swap_states(self);
                return Err(error);
            }
        }
        edit.changed_table_records = edit
            .tables
            .iter()
            .any(|(name, was_empty)| self.table_parts[name].empty != *was_empty);
        Ok(edit)
    }

    fn replace_block_rules(&mut self, edit: &mut BlockEdit, updated: DataValidations) {
        let previous = self.data_validations.remove(&edit.sheet);
        if edit.validations.is_none() {
            edit.validations = Some(previous);
        }
        if !updated.is_empty() {
            self.data_validations.insert(edit.sheet, updated);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_constant_edits_and_history_recalculate_only_dependent_formulas() {
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "2\t=A1*3\t=B1+1\t=5+7").unwrap();
        let (row, column) = (1, 4);
        let worksheet = &mut book.model.workbook.worksheets[0];
        let mut imported = worksheet.cell(row, column).unwrap().into_owned();
        let Cell::CellFormula { v, .. } = &mut imported else {
            panic!("expected a formula with a cached result");
        };
        // Like an imported XLSX cache, this result is current and independent
        // of the input being changed. A workbook-wide calculation replaces it.
        *v = FormulaValue::Number(99.);
        worksheet.sheet_data.set_cell(row, column, imported);
        let (mut pasted, _) = book.paste_text(0, (1, 1), "9").unwrap();
        let value = |book: &Book, column| book.get_cell_value_by_index(0, 1, column).unwrap();
        let number = ironcalc::base::cell::CellValue::Number;
        assert_eq!(value(&book, 3), number(28.));
        assert_eq!(value(&book, 4), number(99.));
        pasted.swap(&mut book);
        assert_eq!(value(&book, 3), number(7.));
        assert_eq!(value(&book, 4), number(99.));
        pasted.swap(&mut book);
        assert_eq!(value(&book, 3), number(28.));
        let mut cleared = book
            .clear_grid(0, GridRange::between((1, 1), (1, 1)))
            .unwrap();
        assert_eq!(value(&book, 3), number(1.));
        cleared.swap(&mut book);
        assert_eq!(value(&book, 3), number(28.));
        assert_eq!(value(&book, 4), number(99.));

        let result = book
            .prepare_calculated_value_entry(0, 1, 1, "4".into())
            .unwrap();
        assert!(matches!(result, ValueEntry::Applied(Some(_))));
        assert_eq!(value(&book, 3), number(13.));
        assert_eq!(value(&book, 4), number(99.));
    }

    #[test]
    fn medium_value_paste_and_undo_keep_independent_cached_formulas_intact() {
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "2\t=A1*3\t=5+7").unwrap();
        let worksheet = &mut book.model.workbook.worksheets[0];
        let mut cached = worksheet.cell(1, 3).unwrap().into_owned();
        let Cell::CellFormula { v, .. } = &mut cached else {
            panic!("expected formula")
        };
        *v = FormulaValue::Number(99.);
        worksheet.sheet_data.set_cell(1, 3, cached);
        book.model.prepare_scalar_formula_positions();

        let row = ["7"; 10].join("\t");
        let text = vec![row.as_str(); 100].join("\n");
        let (mut edit, _) = book.paste_text(0, (100, 1), &text).unwrap();
        let number = ironcalc::base::cell::CellValue::Number;
        assert_eq!(
            book.get_cell_value_by_index(0, 199, 10).unwrap(),
            number(7.)
        );
        assert_eq!(book.get_cell_value_by_index(0, 1, 3).unwrap(), number(99.));
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 199, 10).unwrap(),
            ironcalc::base::cell::CellValue::None
        );
        assert_eq!(book.get_cell_value_by_index(0, 1, 3).unwrap(), number(99.));
    }

    #[test]
    fn formula_positions_follow_replaced_formulas_across_sheet_chunks() {
        let mut book = super::super::blank();
        book.add_sheet("Destino").unwrap();
        book.paste_text(0, (1, 1), "3\t10").unwrap();
        book.update_cell_with_formula(1, 1023, 3, "=Planilha1!A1*2".into())
            .unwrap();
        book.update_cell_with_formula(1, 1024, 3, "=Planilha1!A1*2".into())
            .unwrap();
        book.evaluate();
        book.model.prepare_scalar_formula_positions();
        book.update_cell_with_formula(1, 1024, 3, "=Planilha1!B1*2".into())
            .unwrap();
        book.evaluate();
        book.paste_text(0, (1, 1), "7").unwrap();
        let number = ironcalc::base::cell::CellValue::Number;
        assert_eq!(
            book.get_cell_value_by_index(1, 1023, 3).unwrap(),
            number(14.)
        );
        assert_eq!(
            book.get_cell_value_by_index(1, 1024, 3).unwrap(),
            number(20.)
        );
        book.paste_text(0, (1, 2), "11").unwrap();
        assert_eq!(
            book.get_cell_value_by_index(1, 1024, 3).unwrap(),
            number(22.)
        );
    }

    #[test]
    fn reused_sumifs_criteria_use_the_current_constant_on_edit_and_undo() {
        let mut book = super::super::blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        book.paste_text(0, (5000, 1), "Sim\t3").unwrap();
        book.paste_text(0, (1, 1), "Sim\t10").unwrap();
        book.update_cell_with_formula(0, 1, 3, "=SUMIFS(B1:B5000,A1:A5000,\"Sim\")".into())
            .unwrap();
        book.evaluate();
        let sum = |book: &Book| book.get_cell_value_by_index(0, 1, 3).unwrap();
        let number = ironcalc::base::cell::CellValue::Number;
        assert_eq!(sum(&book), number(13.));
        let (mut edit, _) = book.paste_text(0, (1, 1), "Não").unwrap();
        assert_eq!(sum(&book), number(3.));
        edit.swap(&mut book);
        assert_eq!(sum(&book), number(13.));
    }

    #[test]
    fn reopening_with_no_outline_recovery_keeps_the_formula_cache_current() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cache.xlsx");
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "2\t=A1*3").unwrap();
        super::super::save(&book, &path).unwrap();
        let (reopened, limits) = super::super::open(&path).unwrap();
        assert!(limits.is_empty());
        assert!(reopened.formula_values_current);
    }

    #[test]
    fn tsv_preserves_quoted_fields_and_blank_records() {
        let values = parse_tsv("\"a\tb\"\t\"said \"\"oi\"\"\"\r\n\r\nc\t\"x\r\ny\"\t\r\n").unwrap();
        assert_eq!(
            values,
            vec![
                vec!["a\tb", "said \"oi\""],
                vec![""],
                vec!["c", "x\r\ny", ""]
            ]
        );
        assert!(parse_tsv("\"sem fechamento").is_err());
    }

    #[test]
    fn formula_paste_rebases_between_sheets_and_preserves_format_after_reopen() {
        let mut book = crate::book::blank();
        book.add_sheet("Destino").unwrap();
        book.update_cell_with_number(0, 1, 1, 3.).unwrap();
        book.set_user_input(0, 2, 1, "=A1+$A$1".into()).unwrap();
        book.update_cell_with_number(1, 1, 1, 5.).unwrap();
        book.update_cell_with_number(1, 2, 2, 11.).unwrap();
        book.update_cell_with_number(1, 3, 2, 42.).unwrap();
        let mut style = book.get_style_for_cell(1, 3, 2).unwrap();
        style.num_fmt = "0.0%".into();
        book.set_cell_style(1, 3, 2, &style).unwrap();
        book.evaluate();
        let source = book
            .copy_grid(0, GridRange::between((2, 1), (2, 1)))
            .unwrap();
        let (mut edit, target) = book.paste_formulas(1, (3, 2), &source).unwrap();
        assert_eq!(target, GridRange::between((3, 2), (3, 2)));
        use ironcalc::base::cell::CellValue;
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(1, 3, 2).unwrap(),
            CellValue::Number(42.)
        );
        edit.swap(&mut book);

        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("formulas-coladas.xlsx");
        crate::book::save(&book, &file).unwrap();
        let (saved, limitations) = crate::book::open(&file).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(
            saved.get_cell_formula(1, 3, 2).unwrap().as_deref(),
            Some("=B2+$A$1")
        );
        assert_eq!(
            saved.get_cell_value_by_index(1, 3, 2).unwrap(),
            CellValue::Number(16.)
        );
        assert_eq!(saved.get_style_for_cell(1, 3, 2).unwrap().num_fmt, "0.0%");
        assert_eq!(
            saved.get_cell_formula(0, 2, 1).unwrap().as_deref(),
            Some("=A1+$A$1")
        );
    }

    #[test]
    fn format_paste_preserves_literal_text_and_formulas_across_sheets() {
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.add_sheet("Destino").unwrap();
        book.update_cell_with_number(0, 1, 1, 0.5).unwrap();
        let mut source = book.get_style_for_cell(0, 1, 1).unwrap();
        source.num_fmt = "0.0%".into();
        source.font.b = true;
        book.set_cell_style(0, 1, 1, &source).unwrap();
        let inherited = book.get_cell_style_index(0, 1, 1).unwrap();
        book.workbook
            .worksheet_mut(0)
            .unwrap()
            .set_column_style(1, inherited)
            .unwrap();
        book.set_user_input(1, 3, 2, "=1/4".into()).unwrap();
        book.set_user_input(1, 4, 2, "'0012".into()).unwrap();
        book.evaluate();
        let before = [3, 4].map(|row| book.get_style_for_cell(1, row, 2).unwrap());
        let block = book
            .copy_grid(0, GridRange::between((1, 1), (2, 1)))
            .unwrap();
        let (mut edit, target) = book.paste_formats(1, (3, 2), &block).unwrap();
        assert_eq!(target, GridRange::between((3, 2), (4, 2)));
        assert_eq!(edit.len(), 2);
        edit.swap(&mut book);
        assert_eq!(
            [3, 4].map(|row| book.get_style_for_cell(1, row, 2).unwrap()),
            before
        );
        edit.swap(&mut book);

        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("formatos-colados.xlsx");
        crate::book::save(&book, &file).unwrap();
        let (saved, limitations) = crate::book::open(&file).unwrap();
        assert!(limitations.is_empty());
        let formatted = [3, 4].map(|row| saved.get_style_for_cell(1, row, 2).unwrap());
        assert!(
            formatted
                .iter()
                .all(|style| style.font.b && style.num_fmt == "0.0%")
        );
        assert_eq!(formatted.map(|style| style.quote_prefix), [false, true]);
        assert_eq!(
            saved.get_cell_formula(1, 3, 2).unwrap().as_deref(),
            Some("=1/4")
        );
        assert_eq!(
            saved.get_cell_value_by_index(1, 3, 2).unwrap(),
            CellValue::Number(0.25)
        );
        assert_eq!(
            saved.get_cell_value_by_index(1, 4, 2).unwrap(),
            CellValue::String("0012".into())
        );
    }

    #[test]
    fn validation_paste_repeats_one_rule_and_preserves_cells_after_reopening() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.add_sheet("Destino").unwrap();
        book.add_sheet("Opções").unwrap();
        book.update_cell_with_text(2, 1, 1, "Pendente").unwrap();
        book.update_cell_with_text(2, 2, 1, "Concluído").unwrap();
        let source = GridRange::between((2, 2), (2, 2));
        let target = GridRange::between((5, 3), (6, 4));
        let surrounding = GridRange::between((4, 3), (7, 4));
        let rule = ListSettings {
            origin: ListOrigin::Reference("Opções!$A$1:$A$2".into()),
            allow_blank: false,
            show_dropdown: true,
            alert: ListAlert::Warning,
        };
        let old = ListSettings {
            origin: ListOrigin::Values(vec!["Anterior".into()]),
            ..rule.clone()
        };
        book.edit_validation_list(0, source, Some(rule)).unwrap();
        book.edit_validation_list(1, surrounding, Some(old))
            .unwrap();
        book.set_user_input(1, 5, 3, "=1/4".into()).unwrap();
        book.update_cell_with_text(1, 6, 4, "Já preenchido")
            .unwrap();
        let mut style = book.get_style_for_cell(1, 5, 3).unwrap();
        style.num_fmt = "0.0%".into();
        book.set_cell_style(1, 5, 3, &style).unwrap();
        book.evaluate();

        let clipboard = book.copy_grid(0, source).unwrap();
        let (edit, affected) = book.paste_validation(1, target, &clipboard).unwrap();
        let mut edit = edit.unwrap();
        assert_eq!(affected, target);
        let options = |book: &Book, row, column| -> Vec<String> {
            book.list_choices(1, row, column)
                .unwrap()
                .items
                .into_iter()
                .map(|(label, _)| label)
                .collect()
        };
        assert_eq!(options(&book, 5, 3), ["Pendente", "Concluído"]);
        assert_eq!(options(&book, 4, 3), ["Anterior"]);
        edit.swap(&mut book);
        assert_eq!(options(&book, 5, 3), ["Anterior"]);
        edit.swap(&mut book);
        assert_eq!(options(&book, 5, 3), ["Pendente", "Concluído"]);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("validacao-colada.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert!(reopened.list_settings(1, target) == book.list_settings(1, target));
        for (row, column) in [(5, 3), (5, 4), (6, 3), (6, 4)] {
            assert_eq!(options(&reopened, row, column), ["Pendente", "Concluído"]);
        }
        assert_eq!(options(&reopened, 7, 4), ["Anterior"]);
        assert_eq!(
            reopened.get_cell_formula(1, 5, 3).unwrap().as_deref(),
            Some("=1/4")
        );
        assert_eq!(
            reopened.get_style_for_cell(1, 5, 3).unwrap().num_fmt,
            "0.0%"
        );
        assert_eq!(
            reopened.get_cell_value_by_index(1, 6, 4).unwrap(),
            CellValue::String("Já preenchido".into())
        );
    }

    #[test]
    fn validation_paste_maps_rules_and_clears_only_unruled_positions() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};

        let mut book = crate::book::blank();
        let list = |label: &str| ListSettings {
            origin: ListOrigin::Values(vec![label.into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        };
        for (row, label) in [(1, "Primeiro"), (3, "Último")] {
            book.edit_validation_list(0, GridRange::between((row, 1), (row, 1)), Some(list(label)))
                .unwrap();
        }
        book.edit_validation_list(
            0,
            GridRange::between((5, 4), (8, 4)),
            Some(list("Anterior")),
        )
        .unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 1), (3, 1)))
            .unwrap();
        let (edit, affected) = book
            .paste_validation(0, GridRange::between((5, 4), (5, 4)), &copy)
            .unwrap();
        let mut edit = edit.unwrap();
        assert_eq!(affected, GridRange::between((5, 4), (7, 4)));
        assert_eq!(book.list_choices(0, 5, 4).unwrap().items[0].0, "Primeiro");
        assert!(!book.has_list_choices(0, 6, 4));
        assert_eq!(book.list_choices(0, 7, 4).unwrap().items[0].0, "Último");
        assert_eq!(book.list_choices(0, 8, 4).unwrap().items[0].0, "Anterior");
        edit.swap(&mut book);
        assert_eq!(book.list_choices(0, 6, 4).unwrap().items[0].0, "Anterior");

        let beyond_sheet = GridRange::between((MAX_ROW - 1, MAX_COLUMN), (MAX_ROW - 1, MAX_COLUMN));
        assert!(book.paste_validation(0, beyond_sheet, &copy).is_err());
        assert_eq!(book.list_choices(0, 5, 4).unwrap().items[0].0, "Anterior");
    }

    #[test]
    fn paste_link_tracks_visible_sources_across_renames_and_xlsx_round_trips() {
        use crate::book::TabAction;
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.add_sheet("Resumo").unwrap();
        book.update_cell_with_number(0, 1, 1, 0.25).unwrap();
        book.update_cell_with_number(0, 2, 1, 123.).unwrap();
        book.update_cell_with_text(0, 3, 1, "Visível").unwrap();
        book.set_user_input(0, 1, 3, "=A1*2".into()).unwrap();
        book.set_row_hidden(0, 2, true).unwrap();
        book.set_column_hidden(0, 2, true).unwrap();
        book.evaluate();
        let block = book
            .copy_visible_grid(0, GridRange::between((1, 1), (3, 3)))
            .unwrap();
        book.edit_tab(TabAction::Rename {
            sheet: 0,
            name: "Dados d'origem".into(),
        })
        .unwrap();

        book.update_cell_with_number(1, 5, 4, 10.).unwrap();
        let mut style = book.get_style_for_cell(1, 5, 4).unwrap();
        style.num_fmt = "0.0%".into();
        book.set_cell_style(1, 5, 4, &style).unwrap();
        let (mut edit, target) = book.paste_link(1, (5, 4), &block).unwrap();
        assert_eq!(target, GridRange::between((5, 4), (6, 5)));
        assert_eq!(edit.len(), 4);
        let value =
            |book: &Book, row, column| book.get_cell_value_by_index(1, row, column).unwrap();
        assert_eq!(value(&book, 5, 4), CellValue::Number(0.25));
        assert_eq!(value(&book, 5, 5), CellValue::Number(0.5));
        assert_eq!(value(&book, 6, 4), CellValue::String("Visível".into()));
        assert_eq!(value(&book, 6, 5), CellValue::Number(0.));
        assert_eq!(
            book.get_cell_formula(1, 6, 5).unwrap().as_deref(),
            Some("='Dados d''origem'!$C$3"),
        );

        edit.swap(&mut book);
        assert_eq!(value(&book, 5, 4), CellValue::Number(10.));
        assert!(book.get_cell_formula(1, 5, 4).unwrap().is_none());
        edit.swap(&mut book);
        book.update_cell_with_number(0, 1, 1, 0.75).unwrap();
        book.evaluate();
        assert_eq!(value(&book, 5, 4), CellValue::Number(0.75));
        assert_eq!(value(&book, 5, 5), CellValue::Number(1.5));

        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("vinculos-colados.xlsx");
        crate::book::save(&book, &file).unwrap();
        let (mut reopened, limits) = crate::book::open(&file).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(
            reopened.get_style_for_cell(1, 5, 4).unwrap().num_fmt,
            "0.0%"
        );
        assert_eq!(
            reopened.get_cell_formula(1, 5, 4).unwrap().as_deref(),
            Some("='Dados d''origem'!$A$1"),
        );
        reopened.update_cell_with_number(0, 1, 1, 1.).unwrap();
        reopened.evaluate();
        assert_eq!(value(&reopened, 5, 5), CellValue::Number(2.));
    }

    #[test]
    fn paste_link_rejects_overlap_and_rolls_back_on_an_array_destination() {
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 2, 1, 3.).unwrap();
        book.update_cell_with_number(0, 5, 4, 40.).unwrap();
        book.set_user_array_formula(0, 6, 4, 1, 2, "=A1:A2")
            .unwrap();
        book.evaluate();
        let block = book
            .copy_grid(0, GridRange::between((1, 1), (2, 1)))
            .unwrap();
        assert!(
            book.paste_link(0, (2, 1), &block)
                .err()
                .unwrap()
                .contains("sobrepõe")
        );
        assert!(
            book.paste_link(0, (5, 4), &block)
                .err()
                .unwrap()
                .contains("matricial")
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 1).unwrap(),
            CellValue::Number(3.)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 4).unwrap(),
            CellValue::Number(40.)
        );
        assert!(book.get_cell_formula(0, 5, 4).unwrap().is_none());

        book.paste_link(0, (5, 5), &block).unwrap();
        assert_eq!(
            book.get_cell_formula(0, 5, 5).unwrap().as_deref(),
            Some("=$A$1")
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 6, 5).unwrap(),
            CellValue::Number(3.)
        );
    }

    #[test]
    fn values_paste_keeps_typed_results_and_destination_format_after_reopen() {
        let mut book = crate::book::blank();
        for (row, formula) in ["=1/8", "=1=1", "=\"0012\"", "=\"=1+2\"", "=1/0", ""]
            .into_iter()
            .enumerate()
        {
            book.set_user_input(0, row as i32 + 1, 1, formula.into())
                .unwrap();
        }
        book.set_user_input(0, 1, 3, "=4+5".into()).unwrap();
        book.update_cell_with_number(0, 6, 3, 43.).unwrap();
        let mut style = book.get_style_for_cell(0, 1, 3).unwrap();
        style.num_fmt = "0.0%".into();
        book.set_cell_style(0, 1, 3, &style).unwrap();
        book.evaluate();
        let block = book
            .copy_grid(0, GridRange::between((1, 1), (6, 1)))
            .unwrap();
        let (mut edit, range) = book.paste_values(0, (1, 3), &block).unwrap();
        assert_eq!(range, GridRange::between((1, 3), (6, 3)));
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_formula(0, 1, 3).unwrap().as_deref(),
            Some("=4+5")
        );
        edit.swap(&mut book);
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("valores.xlsx");
        crate::book::save(&book, &file).unwrap();
        let (reopened, limitations) = crate::book::open(&file).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(
            reopened.get_style_for_cell(0, 1, 3).unwrap().num_fmt,
            "0.0%"
        );
        let value = |row| reopened.get_cell_value_by_index(0, row, 3).unwrap();
        use ironcalc::base::cell::CellValue;
        assert_eq!(value(1), CellValue::Number(0.125));
        assert_eq!(value(2), CellValue::Boolean(true));
        assert_eq!(value(3), CellValue::String("0012".into()));
        assert_eq!(value(4), CellValue::String("=1+2".into()));
        let sheet = reopened.workbook.worksheet(0).unwrap();
        assert!(matches!(
            sheet.cell(5, 3).as_deref(),
            Some(Cell::ErrorCell { .. })
        ));
        assert_eq!(value(6), CellValue::None);
        assert!((1..=6).all(|row| {
            sheet
                .cell(row, 3)
                .is_none_or(|cell| cell.get_formula().is_none())
        }));
    }

    #[test]
    fn values_and_number_formats_preserve_date_serials_and_target_styles() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.add_sheet("Destino").unwrap();
        book.update_cell_with_number(0, 1, 1, 45_662.).unwrap();
        book.set_user_input(0, 2, 1, "=1/8".into()).unwrap();
        let formats = ["dd/mm/yyyy", "0.0%", "#,##0.00"];
        for (row, code) in [(1, formats[0]), (2, formats[1]), (4, formats[2])] {
            let mut style = book.get_style_for_cell(0, row, 1).unwrap();
            style.num_fmt = code.into();
            style.font.i = true;
            book.set_cell_style(0, row, 1, &style).unwrap();
        }
        let column_style = book.get_cell_style_index(0, 4, 1).unwrap();
        book.workbook
            .worksheet_mut(0)
            .unwrap()
            .set_column_style(1, column_style)
            .unwrap();

        let target = GridRange::between((5, 3), (7, 3));
        book.edit_validation_list(
            1,
            target,
            Some(ListSettings {
                origin: ListOrigin::Values(vec!["Em revisão".into()]),
                allow_blank: true,
                show_dropdown: true,
                alert: ListAlert::Warning,
            }),
        )
        .unwrap();
        for row in 5..=7 {
            book.update_cell_with_number(1, row, 3, 99.).unwrap();
            let mut style = book.get_style_for_cell(1, row, 3).unwrap();
            style.font.b = true;
            style.num_fmt = "0.000".into();
            book.set_cell_style(1, row, 3, &style).unwrap();
        }
        book.evaluate();
        let data = book
            .copy_grid(0, GridRange::between((1, 1), (3, 1)))
            .unwrap();
        let (mut edit, area) = book
            .paste_values_and_number_formats(1, (5, 3), &data)
            .unwrap();
        assert_eq!(area, target);
        let check = |book: &Book| {
            for (row, code) in (5..=7).zip(formats) {
                let style = book.get_style_for_cell(1, row, 3).unwrap();
                assert_eq!(style.num_fmt, code);
                assert!(style.font.b && !style.font.i);
                assert!(book.get_cell_formula(1, row, 3).unwrap().is_none());
            }
            let cells = [5, 6, 7].map(|row| book.get_cell_value_by_index(1, row, 3).unwrap());
            assert_eq!(
                cells,
                [
                    CellValue::Number(45_662.),
                    CellValue::Number(0.125),
                    CellValue::None
                ]
            );
            assert_eq!(book.list_choices(1, 6, 3).unwrap().items[0].0, "Em revisão");
        };
        check(&book);
        edit.swap(&mut book);
        assert_eq!(book.get_style_for_cell(1, 6, 3).unwrap().num_fmt, "0.000");
        assert_eq!(
            book.get_cell_value_by_index(1, 6, 3).unwrap(),
            CellValue::Number(99.)
        );
        edit.swap(&mut book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("valores-formatados.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        check(&saved);
    }

    #[test]
    fn formulas_and_number_formats_rebase_references_and_preserve_destination_xf() {
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 4, 3, 3.).unwrap();
        book.set_user_input(0, 2, 2, "=A1+$A$1".into()).unwrap();
        let mut source_style = book.get_style_for_cell(0, 2, 2).unwrap();
        source_style.num_fmt = "\"R$\" #,##0.00".into();
        source_style.font.i = true;
        book.set_cell_style(0, 2, 2, &source_style).unwrap();
        book.set_user_input(0, 5, 4, "=3*3".into()).unwrap();
        let mut before = book.get_style_for_cell(0, 5, 4).unwrap();
        before.font.b = true;
        book.set_cell_style(0, 5, 4, &before).unwrap();
        let original = book.get_cell_style_index(0, 5, 4).unwrap() as usize;
        book.model.workbook.styles.cell_xfs[original].apply_protection = true;
        book.evaluate();

        let copy = book
            .copy_grid(0, GridRange::between((2, 2), (2, 2)))
            .unwrap();
        let (mut edit, _) = book
            .paste_formulas_and_number_formats(0, (5, 4), &copy)
            .unwrap();
        assert_eq!(
            book.get_cell_formula(0, 5, 4).unwrap().as_deref(),
            Some("=C4+$A$1")
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 4).unwrap(),
            CellValue::Number(5.)
        );
        let actual = book.get_cell_style_index(0, 5, 4).unwrap() as usize;
        let styles = &book.workbook.styles.cell_xfs;
        let mut expected = styles[original].clone();
        expected.num_fmt_id = styles[actual].num_fmt_id;
        expected.apply_number_format = true;
        assert_eq!(styles[actual], expected);
        assert_eq!(
            book.get_style_for_cell(0, 5, 4).unwrap().num_fmt,
            source_style.num_fmt
        );

        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_formula(0, 5, 4).unwrap().as_deref(),
            Some("=3*3")
        );
        assert_eq!(book.get_style_for_cell(0, 5, 4).unwrap(), before);
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_formula(0, 5, 4).unwrap().as_deref(),
            Some("=C4+$A$1")
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 4).unwrap(),
            CellValue::Number(5.)
        );
    }

    #[test]
    fn skip_blanks_pastes_zero_and_formulas_but_keeps_existing_cells_and_rules() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 0.).unwrap();
        book.set_user_input(0, 1, 3, "=\"\"".into()).unwrap();
        book.update_cell_with_text(0, 2, 2, "Substituído").unwrap();
        let mut blank_style = book.get_style_for_cell(0, 1, 2).unwrap();
        blank_style.font.i = true;
        book.set_cell_style(0, 1, 2, &blank_style).unwrap();
        let list = |label: &str| ListSettings {
            origin: ListOrigin::Values(vec![label.into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        };
        let source = GridRange::between((1, 1), (2, 3));
        let target = GridRange::between((5, 4), (6, 6));
        book.edit_validation_list(0, source, Some(list("Origem")))
            .unwrap();
        book.edit_validation_list(0, target, Some(list("Destino")))
            .unwrap();
        for row in 5..=6 {
            for col in 4..=6 {
                book.update_cell_with_number(0, row, col, 42.).unwrap();
            }
        }
        book.set_user_input(0, 5, 5, "=2+3".into()).unwrap();
        let mut target_style = book.get_style_for_cell(0, 5, 5).unwrap();
        target_style.font.b = true;
        book.set_cell_style(0, 5, 5, &target_style).unwrap();
        book.evaluate();
        let data = book.copy_grid(0, source).unwrap();
        let mut edit = book
            .paste_cell_contents(0, (5, 4), &data, PasteContent::All, true)
            .unwrap()
            .0;
        assert_eq!(edit.len(), 3);
        let check = |book: &Book| {
            assert_eq!(
                book.get_cell_value_by_index(0, 5, 4).unwrap(),
                CellValue::Number(0.)
            );
            assert_eq!(
                book.get_cell_formula(0, 5, 6).unwrap().as_deref(),
                Some("=\"\"")
            );
            assert_eq!(
                book.get_cell_formula(0, 5, 5).unwrap().as_deref(),
                Some("=2+3")
            );
            assert!(book.get_style_for_cell(0, 5, 5).unwrap().font.b);
            assert_eq!(
                book.get_formatted_cell_value(0, 6, 5).unwrap(),
                "Substituído"
            );
            for (row, col, label) in [
                (5, 4, "Origem"),
                (5, 5, "Destino"),
                (5, 6, "Origem"),
                (6, 4, "Destino"),
                (6, 5, "Origem"),
                (6, 6, "Destino"),
            ] {
                assert_eq!(book.list_choices(0, row, col).unwrap().items[0].0, label);
            }
        };
        check(&book);
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 4).unwrap(),
            CellValue::Number(42.)
        );
        assert_eq!(book.list_choices(0, 5, 4).unwrap().items[0].0, "Destino");
        edit.swap(&mut book);
        check(&book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ignora-vazias.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        check(&saved);
    }

    #[test]
    fn skip_blanks_combines_with_format_and_validation_only() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 2, 12.).unwrap();
        let mut style = book.get_style_for_cell(0, 1, 2).unwrap();
        style.font.b = true;
        book.set_cell_style(0, 1, 1, &style).unwrap();
        book.set_cell_style(0, 1, 2, &style).unwrap();
        let copied = GridRange::between((1, 1), (1, 2));
        let target = GridRange::between((3, 3), (3, 4));
        let list = |label: &str| ListSettings {
            origin: ListOrigin::Values(vec![label.into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        };
        book.edit_validation_list(0, copied, Some(list("Nova")))
            .unwrap();
        book.edit_validation_list(0, target, Some(list("Anterior")))
            .unwrap();
        book.update_cell_with_text(0, 3, 4, "Original").unwrap();
        let data = book.copy_grid(0, copied).unwrap();
        let (edit, _) = book.paste_formats_with(0, (3, 3), &data, true).unwrap();
        assert_eq!(edit.len(), 1);
        assert!(!book.get_style_for_cell(0, 3, 3).unwrap().font.b);
        assert!(book.get_style_for_cell(0, 3, 4).unwrap().font.b);
        let (edit, _) = book.paste_validation_with(0, target, &data, true).unwrap();
        assert!(edit.is_some());
        assert_eq!(book.list_choices(0, 3, 3).unwrap().items[0].0, "Anterior");
        assert_eq!(book.list_choices(0, 3, 4).unwrap().items[0].0, "Nova");
        assert_eq!(book.get_formatted_cell_value(0, 3, 4).unwrap(), "Original");
        let empty = book
            .copy_grid(0, GridRange::between((1, 1), (1, 1)))
            .unwrap();
        assert!(
            book.paste_validation_with(0, target, &empty, true)
                .unwrap()
                .0
                .is_none()
        );
    }

    #[test]
    fn skip_blanks_does_not_expand_a_table_across_cells_to_preserve() {
        let mut book = crate::book::blank();
        book.paste_text(0, (1, 1), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        book.update_cell_with_text(0, 1, 3, "Cabeçalho externo")
            .unwrap();
        book.set_user_input(0, 3, 3, "=3*4".into()).unwrap();
        book.update_cell_with_number(0, 2, 5, 77.).unwrap();
        book.evaluate();
        let data = book
            .copy_grid(0, GridRange::between((1, 5), (3, 5)))
            .unwrap();
        let (edit, _) = book
            .paste_cell_contents(0, (1, 3), &data, PasteContent::Values, true)
            .unwrap();
        assert_eq!(edit.len(), 1);
        assert_eq!(book.workbook.tables["Registros"].reference, "A1:B3");
        assert_eq!(
            book.get_formatted_cell_value(0, 1, 3).unwrap(),
            "Cabeçalho externo"
        );
        assert_eq!(book.get_formatted_cell_value(0, 2, 3).unwrap(), "77");
        assert_eq!(
            book.get_cell_formula(0, 3, 3).unwrap().as_deref(),
            Some("=3*4")
        );
    }

    #[test]
    fn transpose_pastes_rectangles_with_formulas_styles_and_sparse_validation() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 4.).unwrap();
        book.set_user_input(0, 1, 2, "=A1+$A$1".into()).unwrap();
        book.update_cell_with_text(0, 1, 3, "Fechado").unwrap();
        book.update_cell_with_number(0, 2, 2, 0.125).unwrap();
        book.set_user_input(0, 2, 3, "'0012".into()).unwrap();
        book.update_cell_with_number(0, 6, 6, 3.).unwrap();
        book.update_cell_with_text(0, 5, 8, "Preservado").unwrap();
        let mut style = book.get_style_for_cell(0, 1, 2).unwrap();
        style.font.b = true;
        style.num_fmt = "0.0%".into();
        book.set_cell_style(0, 1, 2, &style).unwrap();
        let rule = |label: &str| ListSettings {
            origin: ListOrigin::Values(vec![label.into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Warning,
        };
        book.edit_validation_list(0, GridRange::between((1, 2), (2, 2)), Some(rule("Nova")))
            .unwrap();
        book.edit_validation_list(
            0,
            GridRange::between((5, 8), (5, 8)),
            Some(rule("Anterior")),
        )
        .unwrap();
        book.evaluate();
        let source = GridRange::between((1, 1), (2, 3));
        let copy = book.copy_grid(0, source).unwrap();
        let options = PasteOptions {
            transpose: true,
            skip_blanks: true,
        };
        assert!(
            book.paste_cell_contents(0, (2, 2), &copy, PasteContent::All, options)
                .is_err()
        );
        let (mut edit, range) = book
            .paste_cell_contents(0, (5, 7), &copy, PasteContent::All, options)
            .unwrap();
        assert_eq!(range, GridRange::between((5, 7), (7, 8)));
        assert_eq!(edit.len(), 5);
        let check = |book: &Book| {
            assert_eq!(
                book.get_cell_formula(0, 6, 7).unwrap().as_deref(),
                Some("=F6+$A$1")
            );
            assert_eq!(
                book.get_cell_value_by_index(0, 6, 7).unwrap(),
                CellValue::Number(7.)
            );
            let style = book.get_style_for_cell(0, 6, 7).unwrap();
            assert!(style.font.b);
            assert_eq!(style.num_fmt, "0.0%");
            assert_eq!(
                book.get_formatted_cell_value(0, 5, 8).unwrap(),
                "Preservado"
            );
            assert_eq!(
                book.get_cell_value_by_index(0, 7, 8).unwrap(),
                CellValue::String("0012".into())
            );
            assert_eq!(book.list_choices(0, 5, 8).unwrap().items[0].0, "Anterior");
            for col in [7, 8] {
                assert_eq!(book.list_choices(0, 6, col).unwrap().items[0].0, "Nova");
            }
        };
        check(&book);
        edit.swap(&mut book);
        assert!(book.is_empty_cell(0, 6, 7).unwrap());
        assert!(!book.has_list_choices(0, 6, 7));
        edit.swap(&mut book);
        check(&book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transposto.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        check(&saved);
    }

    #[test]
    fn transpose_maps_format_only_and_validation_only_to_the_new_axes() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 3, 2, 34.).unwrap();
        let mut style = book.get_style_for_cell(0, 3, 2).unwrap();
        style.font.b = true;
        book.set_cell_style(0, 3, 2, &style).unwrap();
        book.edit_validation_list(
            0,
            GridRange::between((2, 2), (3, 2)),
            Some(ListSettings {
                origin: ListOrigin::Values(vec!["Opção".into()]),
                show_dropdown: true,
                allow_blank: true,
                alert: ListAlert::Stop,
            }),
        )
        .unwrap();
        book.update_cell_with_text(0, 7, 6, "Intacto").unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 1), (3, 2)))
            .unwrap();
        let options = PasteOptions {
            transpose: true,
            ..Default::default()
        };
        let target = GridRange::between((6, 4), (7, 6));
        assert_eq!(
            book.paste_formats_with(0, (6, 4), &copy, options)
                .unwrap()
                .1,
            target
        );
        assert!(book.get_style_for_cell(0, 7, 6).unwrap().font.b);
        assert_eq!(
            book.paste_validation_with(0, GridRange::between((6, 4), (6, 4)), &copy, options)
                .unwrap()
                .1,
            target
        );
        assert!(book.has_list_choices(0, 7, 5));
        assert!(book.has_list_choices(0, 7, 6));
        assert!(!book.has_list_choices(0, 6, 6));
        assert_eq!(book.get_formatted_cell_value(0, 7, 6).unwrap(), "Intacto");
    }

    #[test]
    fn transpose_materializes_typed_matrix_results_and_checks_the_swapped_bounds() {
        use ironcalc::base::cell::CellValue;

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 0.25).unwrap();
        book.update_cell_with_number(0, 2, 1, 0.5).unwrap();
        book.set_user_array_formula(0, 1, 2, 1, 2, "=A1:A2")
            .unwrap();
        book.evaluate();
        let mut style = book.get_style_for_cell(0, 2, 2).unwrap();
        style.num_fmt = "0.0%".into();
        style.font.i = true;
        book.set_cell_style(0, 2, 2, &style).unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 2), (2, 2)))
            .unwrap();
        let options = PasteOptions {
            transpose: true,
            ..Default::default()
        };
        assert!(
            book.paste_cell_contents(0, (5, MAX_COLUMN), &copy, PasteContent::All, options)
                .is_err()
        );
        assert!(book.is_empty_cell(0, 5, MAX_COLUMN).unwrap());
        let (_, range) = book
            .paste_cell_contents(0, (5, 4), &copy, PasteContent::All, options)
            .unwrap();
        assert_eq!(range, GridRange::between((5, 4), (5, 5)));
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 4).unwrap(),
            CellValue::Number(0.25)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 5).unwrap(),
            CellValue::Number(0.5)
        );
        assert!(book.get_cell_formula(0, 5, 4).unwrap().is_none());
        let pasted = book.get_style_for_cell(0, 5, 5).unwrap();
        assert_eq!(pasted.num_fmt, "0.0%");
        assert!(pasted.font.i);
    }

    #[test]
    fn transpose_uses_the_source_first_column_for_new_table_headings() {
        let mut book = crate::book::blank();
        book.paste_text(0, (1, 1), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        book.update_cell_with_text(0, 1, 6, "Plano \"A\"").unwrap();
        book.update_cell_with_text(0, 2, 6, "Previsto").unwrap();
        book.update_cell_with_number(0, 1, 7, 35.).unwrap();
        book.update_cell_with_number(0, 2, 7, 47.).unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 6), (2, 7)))
            .unwrap();
        let options = PasteOptions {
            transpose: true,
            ..Default::default()
        };
        let (mut edit, _) = book
            .paste_cell_contents(0, (1, 3), &copy, PasteContent::All, options)
            .unwrap();
        let check = |book: &Book| {
            let table = &book.workbook.tables["Registros"];
            assert_eq!(table.reference, "A1:D3");
            assert_eq!(table.columns[2].name, "Plano \"A\"");
            assert_eq!(table.columns[3].name, "Previsto");
            assert_eq!(book.get_formatted_cell_value(0, 2, 3).unwrap(), "35");
            assert_eq!(book.get_formatted_cell_value(0, 2, 4).unwrap(), "47");
        };
        check(&book);
        edit.swap(&mut book);
        assert_eq!(book.workbook.tables["Registros"].reference, "A1:B3");
        edit.swap(&mut book);
        check(&book);
    }

    #[test]
    fn all_except_borders_preserves_explicit_and_inherited_edges_after_reopen() {
        use crate::book::{ListAlert, ListOrigin, ListSettings};
        use ironcalc::base::{
            cell::CellValue,
            types::{Border, BorderItem, BorderStyle, Color},
        };

        let mut book = crate::book::blank();
        book.add_sheet("Destino").unwrap();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.set_user_input(0, 2, 1, "=A1*2".into()).unwrap();
        let mut source = book.get_style_for_cell(0, 1, 1).unwrap();
        source.border.top = Some(BorderItem {
            style: BorderStyle::Double,
            color: Color::None,
        });
        source.font.b = true;
        source.fill.color = Color::from_rgb("#E2F0D9").unwrap();
        source.num_fmt = "0.000".into();
        for row in 1..=2 {
            book.set_cell_style(0, row, 1, &source).unwrap();
        }
        let source_area = GridRange::between((1, 1), (2, 1));
        book.edit_validation_list(
            0,
            source_area,
            Some(ListSettings {
                origin: ListOrigin::Values(vec!["Ativo".into()]),
                allow_blank: true,
                show_dropdown: true,
                alert: ListAlert::Warning,
            }),
        )
        .unwrap();

        let bottom = BorderItem {
            style: BorderStyle::Thin,
            color: Color::from_rgb("#0033CC").unwrap(),
        };
        let diagonal = BorderItem {
            style: BorderStyle::Dotted,
            color: Color::None,
        };
        book.update_cell_with_number(1, 5, 3, 99.).unwrap();
        let mut explicit = book.get_style_for_cell(1, 5, 3).unwrap();
        explicit.border.bottom = Some(bottom.clone());
        book.set_cell_style(1, 5, 3, &explicit).unwrap();
        let mut inherited = book.get_style_for_cell(1, 3, 7).unwrap();
        inherited.border.diagonal = Some(diagonal.clone());
        inherited.border.diagonal_down = true;
        book.set_cell_style(1, 3, 7, &inherited).unwrap();
        let style_index = book.get_cell_style_index(1, 3, 7).unwrap();
        book.workbook
            .worksheet_mut(1)
            .unwrap()
            .set_column_style(3, style_index)
            .unwrap();
        book.evaluate();
        let copy = book.copy_grid(0, source_area).unwrap();
        let (mut edit, target) = book
            .paste_cell_contents(1, (5, 3), &copy, PasteContent::AllExceptBorders, false)
            .unwrap();
        assert_eq!(target, GridRange::between((5, 3), (6, 3)));
        let check = |book: &Book| {
            let expected = [
                Border {
                    bottom: Some(bottom.clone()),
                    ..Default::default()
                },
                Border {
                    diagonal: Some(diagonal.clone()),
                    diagonal_down: true,
                    ..Default::default()
                },
            ];
            for (row, border) in (5..=6).zip(expected) {
                let style = book.get_style_for_cell(1, row, 3).unwrap();
                assert_eq!(style.border, border);
                assert!(style.font.b);
                assert_eq!(style.fill, source.fill);
                assert_eq!(style.num_fmt, "0.000");
                assert_eq!(book.list_choices(1, row, 3).unwrap().items[0].0, "Ativo");
            }
            assert_eq!(
                book.get_cell_formula(1, 6, 3).unwrap().as_deref(),
                Some("=C5*2")
            );
            assert_eq!(
                book.get_cell_value_by_index(1, 6, 3).unwrap(),
                CellValue::Number(4.)
            );
        };
        check(&book);
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(1, 5, 3).unwrap(),
            CellValue::Number(99.)
        );
        assert!(!book.has_list_choices(1, 5, 3));
        assert!(book.is_empty_cell(1, 6, 3).unwrap());
        edit.swap(&mut book);
        check(&book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("exceto-bordas.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        check(&saved);
    }

    #[test]
    fn all_except_borders_respects_blank_cells_and_their_destination_edges() {
        use ironcalc::base::types::{BorderItem, BorderStyle, Color};

        let mut book = crate::book::blank();
        let mut formatting = book.get_style_for_cell(0, 1, 2).unwrap();
        formatting.font.i = true;
        formatting.border.top = Some(BorderItem {
            style: BorderStyle::Thin,
            color: Color::None,
        });
        book.set_cell_style(0, 1, 2, &formatting).unwrap();
        let mut original = book.get_style_for_cell(0, 3, 4).unwrap();
        original.border.left = Some(BorderItem {
            style: BorderStyle::Thick,
            color: Color::None,
        });
        book.update_cell_with_text(0, 3, 4, "Existente").unwrap();
        book.set_cell_style(0, 3, 4, &original).unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 2), (1, 2)))
            .unwrap();
        assert!(
            book.paste_cell_contents(0, (3, 4), &copy, PasteContent::AllExceptBorders, true)
                .unwrap()
                .0
                .is_empty()
        );
        assert_eq!(book.get_formatted_cell_value(0, 3, 4).unwrap(), "Existente");
        book.paste_cell_contents(0, (3, 4), &copy, PasteContent::AllExceptBorders, false)
            .unwrap();
        assert!(book.is_empty_cell(0, 3, 4).unwrap());
        let style = book.get_style_for_cell(0, 3, 4).unwrap();
        assert!(style.font.i);
        assert_eq!(style.border, original.border);
    }

    #[test]
    fn all_except_borders_combines_arithmetic_and_transposition() {
        use ironcalc::base::{
            cell::CellValue,
            types::{BorderItem, BorderStyle, Color},
        };

        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.update_cell_with_number(0, 2, 1, 3.).unwrap();
        let mut style = book.get_style_for_cell(0, 1, 1).unwrap();
        style.font.b = true;
        style.border.left = Some(BorderItem {
            style: BorderStyle::Thin,
            color: Color::None,
        });
        book.set_cell_style(0, 1, 1, &style).unwrap();
        let mut destination = book.get_style_for_cell(0, 5, 7).unwrap();
        destination.border.right = Some(BorderItem {
            style: BorderStyle::Double,
            color: Color::None,
        });
        book.update_cell_with_number(0, 5, 7, 10.).unwrap();
        book.update_cell_with_number(0, 5, 8, 8.).unwrap();
        book.set_cell_style(0, 5, 7, &destination).unwrap();
        let data = book
            .copy_grid(0, GridRange::between((1, 1), (2, 1)))
            .unwrap();
        let options = PasteOptions {
            transpose: true,
            ..Default::default()
        };
        let (_, written) = book
            .paste_arithmetic(
                0,
                GridRange::between((5, 7), (5, 7)),
                &data,
                PasteContent::AllExceptBorders,
                options,
                PasteOperation::Subtract,
            )
            .unwrap();
        assert_eq!(written, GridRange::between((5, 7), (5, 8)));
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 7).unwrap(),
            CellValue::Number(8.)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 8).unwrap(),
            CellValue::Number(5.)
        );
        let pasted = book.get_style_for_cell(0, 5, 7).unwrap();
        assert!(pasted.font.b);
        assert_eq!(pasted.border, destination.border);
    }

    #[test]
    fn values_paste_prefers_cell_then_row_then_column_format() {
        let mut book = crate::book::blank();
        let formats = ["0.0%", "0.0", "0.00"];
        let indices = formats.map(|format| {
            let mut style = book.get_style_for_cell(0, 1, 6).unwrap();
            style.num_fmt = format.into();
            book.set_cell_style(0, 1, 6, &style).unwrap();
            book.get_cell_style_index(0, 1, 6).unwrap()
        });
        let sheet = book.workbook.worksheet_mut(0).unwrap();
        sheet.set_column_style(3, indices[0]).unwrap();
        sheet.set_row_style(2, indices[1]).unwrap();
        sheet.set_row_style(3, indices[1]).unwrap();
        sheet.set_cell_style(3, 3, indices[2]).unwrap();
        book.update_cell_with_number(0, 1, 1, 0.5).unwrap();
        book.update_cell_with_number(0, 2, 1, 8.5).unwrap();
        book.set_user_input(0, 3, 1, "=\"001\"".into()).unwrap();
        book.evaluate();

        let source = book
            .copy_grid(0, GridRange::between((1, 1), (3, 1)))
            .unwrap();
        book.paste_values(0, (1, 3), &source).unwrap();
        assert_eq!(
            [1, 2, 3].map(|row| book.get_cell_style_index(0, row, 3).unwrap()),
            indices
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 3).unwrap(),
            ironcalc::base::cell::CellValue::String("001".into())
        );
    }

    #[test]
    fn values_paste_reads_array_results_and_rolls_back_on_an_array_destination() {
        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 8.25).unwrap();
        book.update_cell_with_number(0, 2, 1, 6.5).unwrap();
        book.set_user_array_formula(0, 1, 2, 1, 2, "=A1:A2")
            .unwrap();
        book.set_user_array_formula(0, 2, 6, 1, 2, "=A1:A2")
            .unwrap();
        book.update_cell_with_number(0, 1, 6, 31.).unwrap();
        book.evaluate();
        let mut spill_style = book.get_style_for_cell(0, 2, 2).unwrap();
        spill_style.num_fmt = "0.000".into();
        book.set_cell_style(0, 2, 2, &spill_style).unwrap();

        let source = book
            .copy_grid(0, GridRange::between((1, 2), (2, 2)))
            .unwrap();
        assert!(source.contains_arrays);
        assert!(book.paste_formulas(0, (3, 3), &source).is_err());
        assert!(
            book.paste_formulas_and_number_formats(0, (3, 3), &source)
                .is_err()
        );
        assert!(book.workbook.worksheet(0).unwrap().cell(3, 3).is_none());
        book.paste_values(0, (3, 3), &source).unwrap();
        book.paste_values_and_number_formats(0, (3, 4), &source)
            .unwrap();
        assert_eq!(book.get_style_for_cell(0, 4, 4).unwrap().num_fmt, "0.000");
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 4).unwrap(),
            ironcalc::base::cell::CellValue::Number(6.5)
        );
        let sheet = book.workbook.worksheet(0).unwrap();
        for (row, expected) in [(3, 8.25), (4, 6.5)] {
            assert!(
                matches!(sheet.cell(row, 3).as_deref(), Some(Cell::NumberCell { v, .. }) if *v == expected)
            );
        }

        let error = book
            .paste_values(0, (1, 6), &source)
            .err()
            .expect("array target must reject a partial paste");
        assert!(error.contains("fórmula matricial"));
        let sheet = book.workbook.worksheet(0).unwrap();
        assert!(
            matches!(sheet.cell(1, 6).as_deref(), Some(Cell::NumberCell { v, .. }) if *v == 31.)
        );
        assert!(matches!(
            sheet.cell(2, 6).as_deref(),
            Some(Cell::ArrayFormula { .. })
        ));
    }

    #[test]
    fn paste_and_undo_rebase_formulas_and_copy_values() {
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "10\t=A1+$A$1\r\n20\t=A2+$A$1")
            .unwrap();
        let copied = book
            .copy_grid(0, GridRange::between((1, 1), (2, 2)))
            .unwrap();
        assert_eq!(copied.text, "10\t20\r\n20\t30\r\n");
        book.paste_text(0, (4, 1), "7\t9").unwrap();
        let (mut edit, _) = book.paste_grid(0, (4, 1), &copied).unwrap();
        assert_eq!(
            book.get_cell_formula(0, 4, 2).unwrap().as_deref(),
            Some("=A4+$A$1")
        );
        assert_eq!(book.get_formatted_cell_value(0, 5, 2).unwrap(), "30");
        edit.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 4, 1).unwrap(), "7");
        assert_eq!(book.get_formatted_cell_value(0, 4, 2).unwrap(), "9");
        assert!(book.is_empty_cell(0, 5, 2).unwrap());
        edit.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 4, 2).unwrap(), "20");
    }

    #[test]
    fn visible_copy_compresses_filtered_rows_and_hidden_columns_before_pasting() {
        let mut book = super::super::blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tInterno\tDobro\tEstado\n10\ts1\t20\tAberto\n20\ts2\t40\tFechado\n30\ts3\t=$A4*2\tAberto",
        )
        .unwrap();
        book.set_column_hidden(0, 2, true).unwrap();
        let filter = book.filter_target(0, 1, 4).unwrap();
        book.apply_filter_values(filter, vec!["Aberto".into()])
            .unwrap();
        book.format_grid(
            0,
            GridRange::between((4, 3), (4, 3)),
            &super::super::FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let rules = DataValidations::read(
            r#"<worksheet><dataValidations count="2">
                <dataValidation type="list" sqref="B2:B4"><formula1>"s1,s2,s3"</formula1></dataValidation>
                <dataValidation type="list" sqref="D2:D4"><formula1>"Aberto,Fechado"</formula1></dataValidation>
            </dataValidations></worksheet>"#,
        )
        .unwrap()
        .unwrap();
        book.data_validations.insert(0, rules);
        let selected = GridRange::between((1, 1), (4, 4));
        let normal = book.copy_grid(0, selected).unwrap();
        assert!(normal.text.contains("Interno"));
        let block = book.copy_visible_grid(0, selected).unwrap();
        assert_eq!(
            block.text,
            "ID\tDobro\tEstado\r\n10\t20\tAberto\r\n30\t60\tAberto\r\n"
        );
        for range in [
            GridRange::between((1, 2), (4, 2)),
            GridRange::between((3, 1), (3, 4)),
        ] {
            assert_eq!(
                book.copy_visible_grid(0, range).err().as_deref(),
                Some("A seleção não contém células visíveis.")
            );
        }

        book.set_user_input(0, 9, 1, "11".into()).unwrap();
        let (mut edit, pasted) = book.paste_grid(0, (7, 5), &block).unwrap();
        assert_eq!(pasted, GridRange::between((7, 5), (9, 7)));
        assert_eq!(
            book.get_cell_formula(0, 9, 6).unwrap().as_deref(),
            Some("=$A9*2")
        );
        assert_eq!(book.get_formatted_cell_value(0, 9, 6).unwrap(), "22");
        assert!(book.get_style_for_cell(0, 9, 6).unwrap().font.b);
        assert!(book.has_list_choices(0, 8, 7));
        assert!(book.has_list_choices(0, 9, 7));
        assert!(!book.has_list_choices(0, 8, 6));
        assert!(!book.has_list_choices(0, 10, 7));
        edit.swap(&mut book);
        assert!(!book.has_list_choices(0, 9, 7));
        edit.swap(&mut book);
        assert!(book.has_list_choices(0, 9, 7));
    }

    #[test]
    fn copying_again_preserves_an_invalidated_relative_reference() {
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "7\t=A1").unwrap();
        let original = book
            .copy_grid(0, GridRange::between((1, 2), (1, 2)))
            .unwrap();
        book.paste_grid(0, (2, 1), &original).unwrap();
        let invalid = book
            .copy_grid(0, GridRange::between((2, 1), (2, 1)))
            .unwrap();
        book.paste_grid(0, (2, 2), &invalid).unwrap();
        assert_eq!(
            book.get_cell_formula(0, 2, 2).unwrap().as_deref(),
            Some("=#REF!")
        );
    }

    #[test]
    fn failed_paste_restores_previous_values() {
        let mut book = super::super::blank();
        book.update_cell_with_number(0, 1, 1, 42.).unwrap();
        book.set_user_array_formula(0, 1, 2, 2, 1, "=A1").unwrap();
        book.evaluate();
        assert!(book.paste_text(0, (1, 1), "18\t21").is_err());
        assert_eq!(book.get_formatted_cell_value(0, 1, 1).unwrap(), "42");
        assert!(book.get_cell_formula(0, 1, 2).unwrap().is_some());
    }

    #[test]
    fn failed_overlapping_paste_also_restores_table_extent() {
        let mut book = super::super::blank();
        book.paste_text(0, (2, 2), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        book.create_table(0, GridRange::between((2, 2), (4, 3)), "Registros", true)
            .unwrap();
        assert!(book.paste_text(0, (1, 2), "8\n9\n10\n11\n12").is_err());
        assert_eq!(book.workbook.tables["Registros"].reference, "B2:C4");
        assert!(book.is_empty_cell(0, 1, 2).unwrap());
        assert!(book.is_empty_cell(0, 5, 2).unwrap());
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "ID");
    }
}
