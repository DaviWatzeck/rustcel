pub use crate::xlsx_filter::{
    HeaderFooterSections, HeaderFooterSettings, PageMargins, PageOrientation, PagePaper,
    PageSettings, PrintCellErrors, PrintPageOrder, PrintScale, PrintScaleMode, PrintedPageText,
};
use crate::{
    filter::{
        ColorFilterKind, Criterion, DateGroup, DynamicBounds, DynamicFilter, FilterCondition,
        FilterCriteria, FilterDate, FilterSelection, IconFilter, RankFilter, TextCondition,
        uses_calendar_date,
    },
    formula_rows::{
        DeletedRows, FormulaEdits, GridTransform, LAST_COLUMN, LAST_ROW, rewrite_table_templates,
    },
    xlsx_filter::{
        self, DataValidations, IgnoredErrors, PackageMetadata, PageBreakAxisEdit, PrintElements,
        PrintRanges, SavedFilter, SavedPrintLayout, SavedSort, SavedTable, ScenarioSet,
        SheetViewOptions, WatchCells, is_print_name,
    },
};
use chrono::{Local, NaiveDate};
use ironcalc::{
    base::{
        Model,
        cell::CellValue,
        cf_types::CellIcon,
        expressions::{parser::new_parser_english, utils::number_to_column},
        number_format::get_num_fmt,
        sheet_data::{CompactedFormulaSpans, DetachedRows},
        types::{Cell, Color, Dxf, DxfFont, Fill, Link, MergedCell, Row, SheetData, Style, Theme},
    },
    export, import,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Cursor, Read},
    ops::{Deref, DerefMut},
    path::Path,
    time::SystemTime,
};

mod advanced_filter;
mod autosum;
mod calculation;
mod clipboard;
mod conditional;
mod dimensions;
mod duplicates;
pub(crate) mod export_file;
mod format;
mod formula_audit;
mod formula_errors;
mod names;
mod navigation;
mod open_cache;
mod outline;
mod page_breaks;
mod print_preview;
mod search;
mod sheet_columns;
mod sheet_rows;
mod sort;
mod subtotals;
mod table;
mod tabs;
mod text_export;
mod text_import;
mod totals;
mod validation;
mod watches;
pub use crate::xlsx_filter::PageBreak;
pub use crate::xlsx_filter::SheetPosition;
pub use crate::xlsx_filter::{Scenario, ScenarioInput, ScenarioValue};
pub use advanced_filter::{AdvancedFilterOptions, AdvancedFilterPlan};
pub use calculation::{CalculationMode, CalculationOptions};
pub use clipboard::{
    BlockEdit, ClipboardBlock, FillDirection, GridRange, PasteContent, PasteOperation, PasteOptions,
};
pub use clipboard::{
    ConsolidationFunction, ConsolidationOptions, ConsolidationPlan, ConsolidationSource,
};
pub use clipboard::{DataTableOptions, DataTablePlan, DataTableView};
pub use clipboard::{DateUnit, SeriesKind, SeriesLayout, SeriesOptions};
pub use clipboard::{GoalEstimate, GoalSeekPlan, GoalSeekRequest};
pub use clipboard::{MergeAction, MergeEdit, MergeOutcome};
pub use clipboard::{ScenarioEdit, parse_scenario_cells, parse_scenario_results};
pub use clipboard::{SplitColumnFormat, SplitDateOrder, TextColumnsPlan, TextSplit};
pub use conditional::{ConditionalEdit, HighlightCondition, HighlightRule, ValueRule};
pub use dimensions::{Dimension, DimensionEdit};
pub use duplicates::DuplicateRemoval;
pub use format::{
    CellBorders, DecimalPlaces, FormatPatch, NumberFormat, NumberPreset, StyleEdit, TextOrientation,
};
pub use formula_audit::{AuditArea, AuditDirection, AuditEdge, AuditStep, FormulaAudit};
pub use formula_errors::{FormulaErrorEdit, evaluated_formula_error};
pub use names::{
    DefinedNameEdit, NameChange, NameEdges, NamesFromSelection, absolute_name_reference,
    is_name_identifier, is_user_defined_name,
};
pub use navigation::{
    CellAreas, CellKinds, CellScope, DifferenceAxis, SpecialCriteria, SpecialSelection,
};
pub use outline::{OutlineAction, OutlineAxis, OutlineEdit};
pub use page_breaks::{PageBreakAction, PageBreakDirection, PageBreakEdit};
pub use print_preview::{
    DocumentPage, GridPageEdge, GridPrintPage, PreviewPage, PrintDocument, PrintPreview,
    PrintScope, PrintedLine,
};
pub use search::{SearchAddress, SearchEdit, SearchIn, SearchOrder, SearchQuery, SearchScope};
pub use sheet_columns::{ColumnEdit, column_edit};
pub use sheet_rows::{insertion, selected_row_deletion};
pub use sort::{
    SortAppearance, SortDirection, SortEdit, SortKey, SortLevel, SortOrder, SortOrientation,
    SortTarget, sort_rows,
};
pub use subtotals::{SubtotalEdit, SubtotalFunction, SubtotalOptions};
pub use table::{CreateTableEdit, TableOutline};
pub use tabs::{TabAction, TabEdit};
pub use text_export::{
    TextExportArea, TextExportOptions, TextExportReport, TextExportValues, export_text,
};
pub use text_import::{
    DelimitedSource, Delimiter, ImportedTextEdit, TextColumn, TextEncoding, TextImportOptions,
    TextLocale, TextPreview,
};
pub(crate) use totals::TotalSetting;
pub use totals::{TotalFunction, TotalsEdit, TotalsInfo};
pub use validation::{
    CriteriaSettings, CustomValidationSettings, DropdownList, ListAlert, ListChoices, ListOrigin,
    ListSettings, ListValidationEdit, ValidationConfirmation, ValidationKind, ValidationMessages,
    ValidationOperator, ValidationSettings, ValueEntry,
};
pub(crate) use validation::{ValidationCriteria, ValidationLimit};
pub use watches::WatchEdit;

pub type Result<T> = std::result::Result<T, String>;
pub const MIN_ZOOM: u16 = 10;
pub const MAX_ZOOM: u16 = 400;
pub const DEFAULT_ZOOM: u16 = 100;
pub const DEFAULT_TAB_STRIP_RATIO: u16 = 600;
const FILTER_TEXT_CACHE_LIMIT: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabStripView {
    pub ratio: u16,
    pub first_sheet_id: Option<u32>,
}

impl Default for TabStripView {
    fn default() -> Self {
        Self {
            ratio: DEFAULT_TAB_STRIP_RATIO,
            first_sheet_id: None,
        }
    }
}

pub struct Book {
    model: Model<'static>,
    formula_values_current: bool,
    calculate_on_save: bool,
    saved_filters: HashMap<u32, SavedFilter>,
    saved_sorts: HashMap<u32, SavedSort>,
    print_layouts: HashMap<u32, SavedPrintLayout>,
    data_validations: HashMap<u32, DataValidations>,
    scenarios: HashMap<u32, ScenarioSet>,
    watched_cells: HashMap<u32, WatchCells>,
    ignored_errors: HashMap<u32, IgnoredErrors>,
    table_parts: HashMap<String, SavedTable>,
    zoom_scales: HashMap<u32, u16>,
    sheet_positions: HashMap<u32, SheetPosition>,
    view_options: HashMap<u32, SheetViewOptions>,
    package_metadata: PackageMetadata,
    active_tab: u32,
    tab_strip_view: TabStripView,
}

pub struct PrintRangesEdit {
    sheet: u32,
    other: PrintRanges,
}

pub type PrintAreaEdit = PrintRangesEdit;

impl PrintRangesEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        book.workbook.worksheet(self.sheet)?;
        let layout = book.print_layouts.entry(self.sheet).or_default();
        std::mem::swap(&mut layout.ranges, &mut self.other);
        if layout.is_empty() {
            book.print_layouts.remove(&self.sheet);
        }
        Ok(())
    }
}

pub struct PageSettingsEdit {
    sheet: u32,
    other: PrintElements,
}

impl PageSettingsEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        book.workbook.worksheet(self.sheet)?;
        let layout = book.print_layouts.entry(self.sheet).or_default();
        std::mem::swap(&mut layout.elements, &mut self.other);
        if layout.is_empty() {
            book.print_layouts.remove(&self.sheet);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct FilterTarget {
    pub sheet: u32,
    pub column: i32,
    top: i32,
    bottom: i32,
    left: i32,
    right: i32,
    table: Option<String>,
}

pub struct FilterArea<'a> {
    pub table: Option<&'a str>,
    pub range: GridRange,
    pub active_column: i32,
}

pub struct FilterValue {
    pub label: String,
    pub count: usize,
    pub date: Option<FilterDate>,
}

#[derive(Default)]
pub struct FilterColors {
    pub fills: Vec<Option<u32>>,
    pub fonts: Vec<Option<u32>>,
    pub active: Option<(ColorFilterKind, Option<u32>)>,
    pub icons: Vec<IconFilter>,
    pub active_icon: Option<IconFilter>,
}

pub type FilterUpdate = (Option<(Filter, Vec<i32>)>, Option<FilterEdit>);

pub struct FilterEdit {
    sheet: u32,
    sheet_filter: Option<SavedFilter>,
    table_filters: Vec<(String, Option<SavedFilter>)>,
    visibility: RowVisibilityEdit,
}

pub struct RowVisibilityEdit {
    sheet: u32,
    existing_rows: usize,
    hidden: Vec<u64>,
    added_rows: Vec<i32>,
    applied: bool,
}

impl RowVisibilityEdit {
    fn capture(sheet: u32, rows: &[Row]) -> Self {
        let mut hidden = vec![0u64; rows.len().div_ceil(64)];
        for (index, row) in rows.iter().enumerate() {
            if row.hidden {
                hidden[index / 64] |= 1 << (index % 64);
            }
        }
        Self {
            sheet,
            existing_rows: rows.len(),
            hidden,
            added_rows: Vec::new(),
            applied: true,
        }
    }

    fn capture_added(&mut self, rows: &[Row]) {
        self.added_rows = rows[self.existing_rows..].iter().map(|row| row.r).collect();
    }

    fn changed(&self, rows: &[Row]) -> bool {
        !self.added_rows.is_empty()
            || rows[..self.existing_rows]
                .iter()
                .enumerate()
                .any(|(index, row)| {
                    (self.hidden[index / 64] & (1 << (index % 64)) != 0) != row.hidden
                })
    }

    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    pub fn swap(&mut self, book: &mut Book) {
        let rows = &mut book.model.workbook.worksheets[self.sheet as usize].rows;
        // Visibility edits flip flags on existing records and append default hidden rows.
        for (index, row) in rows[..self.existing_rows].iter_mut().enumerate() {
            let mask = 1 << (index % 64);
            let word = &mut self.hidden[index / 64];
            if (mask & *word != 0) != row.hidden {
                *word ^= mask;
                row.hidden = !row.hidden;
            }
        }
        if self.applied {
            rows.truncate(self.existing_rows);
        } else {
            rows.extend(self.added_rows.iter().map(|&row| hidden_row(row)));
        }
        self.applied = !self.applied;
        book.recalculate_filter_dependents(self.sheet);
    }
}

impl FilterEdit {
    pub fn swap(&mut self, book: &mut Book) {
        let current = book.saved_filters.remove(&self.sheet);
        if let Some(previous) = std::mem::replace(&mut self.sheet_filter, current) {
            book.saved_filters.insert(self.sheet, previous);
        }
        for (name, previous) in &mut self.table_filters {
            std::mem::swap(
                &mut book.table_parts.get_mut(name).unwrap().filter,
                previous,
            );
        }
        self.visibility.swap(book);
    }
}

enum CompiledCriterion {
    Values {
        allowed: HashSet<String>,
        dates: HashSet<DateGroup>,
        common_strings: Vec<Option<bool>>,
        matched_strings: HashMap<i32, bool>,
    },
    Comparison(FilterCondition),
    Text(TextCondition),
    Icon(IconFilter),
    Dynamic(DynamicFilter, Option<DynamicBounds>),
    Color {
        kind: ColorFilterKind,
        rgb: Option<u32>,
    },
    Rank {
        top: bool,
        cutoff: Option<f64>,
    },
}

impl Deref for Book {
    type Target = Model<'static>;
    fn deref(&self) -> &Self::Target {
        &self.model
    }
}

impl DerefMut for Book {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.formula_values_current = false;
        &mut self.model
    }
}

#[derive(Default)]
struct CellRangeEdit {
    print: Option<PrintRanges>,
    breaks: Option<PageBreakAxisEdit>,
    validations: Vec<(u32, DataValidations)>,
    links: Option<HashMap<(i32, i32), Link>>,
    merges: Option<Vec<MergedCell>>,
    outline: Option<ironcalc::base::outline::WorksheetOutline>,
    scenarios: Option<ScenarioSet>,
    watches: Option<WatchCells>,
    ignored_errors: Option<IgnoredErrors>,
}

impl Book {
    pub fn evaluate(&mut self) {
        self.sync_worksheet_filters();
        self.model.evaluate();
        self.formula_values_current = !self.model.calculation_pending();
    }

    pub fn sheet_zoom(&self, sheet: u32) -> u16 {
        self.zoom_scales
            .get(&sheet)
            .copied()
            .unwrap_or(DEFAULT_ZOOM)
    }

    pub fn sheet_position(&self, sheet: u32) -> Option<SheetPosition> {
        self.sheet_positions.get(&sheet).copied()
    }

    pub fn sheet_headings(&self, sheet: u32) -> bool {
        !self
            .view_options
            .get(&sheet)
            .is_some_and(|view| view.hide_headings)
    }

    pub fn set_sheet_headings(&mut self, sheet: u32, visible: bool) -> Result<bool> {
        self.modify_view_options(sheet, |view| {
            !std::mem::replace(&mut view.hide_headings, !visible)
        })
    }

    pub fn sheet_shows_formulas(&self, sheet: u32) -> bool {
        self.view_options
            .get(&sheet)
            .is_some_and(|view| view.show_formulas)
    }

    pub fn set_sheet_show_formulas(&mut self, sheet: u32, show: bool) -> Result<bool> {
        self.modify_view_options(sheet, |view| {
            std::mem::replace(&mut view.show_formulas, show)
        })
    }

    pub fn sheet_in_page_break_preview(&self, sheet: u32) -> bool {
        self.view_options
            .get(&sheet)
            .is_some_and(|view| view.page_break_preview)
    }

    pub fn set_sheet_page_break_preview(&mut self, sheet: u32, enabled: bool) -> Result<bool> {
        self.modify_view_options(sheet, |view| {
            std::mem::replace(&mut view.page_break_preview, enabled)
        })
    }

    fn modify_view_options(
        &mut self,
        sheet: u32,
        apply: impl FnOnce(&mut SheetViewOptions) -> bool,
    ) -> Result<bool> {
        self.workbook.worksheet(sheet)?;
        let mut options = self.view_options.get(&sheet).copied().unwrap_or_default();
        let previous = apply(&mut options);
        if options == SheetViewOptions::default() {
            self.view_options.remove(&sheet);
        } else {
            self.view_options.insert(sheet, options);
        }
        Ok(previous)
    }

    /// The text for a formula shown in the worksheet grid. Constants and spill followers
    /// still use their ordinary formatted values.
    pub fn shown_formula(&self, sheet: u32, row: i32, column: i32) -> Option<String> {
        if !self.sheet_shows_formulas(sheet) {
            return None;
        }
        let cell = self.workbook.worksheet(sheet).ok()?.cell(row, column)?;
        if !cell.has_formula() {
            return None;
        }
        if matches!(&*cell, Cell::ArrayFormula { .. })
            && let Some(label) = self.data_table_formula_label(sheet, (row, column))
        {
            return Some(label);
        }
        self.get_localized_cell_content(sheet, row, column).ok()
    }

    pub fn set_sheet_position(&mut self, sheet: u32, position: SheetPosition) -> Result<()> {
        self.workbook.worksheet(sheet)?;
        let bounds = GridRange::between((1, 1), (1_048_576, 16_384));
        let GridRange {
            top,
            left,
            bottom,
            right,
        } = position.range;
        if !bounds.contains(position.top_left.0, position.top_left.1)
            || !bounds.contains(top, left)
            || !bounds.contains(bottom, right)
            || !position
                .range
                .contains(position.active.0, position.active.1)
        {
            return Err("A posição ultrapassa os limites da planilha.".into());
        }
        self.sheet_positions.insert(sheet, position);
        Ok(())
    }

    pub fn set_sheet_zoom(&mut self, sheet: u32, zoom: u16) -> Result<()> {
        self.workbook.worksheet(sheet)?;
        if !(MIN_ZOOM..=MAX_ZOOM).contains(&zoom) {
            return Err("O zoom deve ficar entre 10% e 400%.".into());
        }
        if zoom == DEFAULT_ZOOM {
            self.zoom_scales.remove(&sheet);
        } else {
            self.zoom_scales.insert(sheet, zoom);
        }
        Ok(())
    }

    pub(crate) fn has_conditional_rules(&self) -> bool {
        self.workbook
            .worksheets
            .iter()
            .any(|sheet| !sheet.conditional_formatting.is_empty())
    }

    pub fn print_settings(&self, sheet: u32) -> Option<(bool, bool)> {
        self.print_layouts.get(&sheet).map(|layout| {
            (
                layout.ranges.has("_xlnm.Print_Area"),
                layout.ranges.has("_xlnm.Print_Titles"),
            )
        })
    }

    pub fn page_settings(&self, sheet: u32) -> PageSettings {
        self.print_layouts
            .get(&sheet)
            .map_or_else(PageSettings::default, |layout| layout.elements.settings())
    }

    pub fn print_fits_to_pages(&self, sheet: u32) -> bool {
        self.print_layouts
            .get(&sheet)
            .is_some_and(|layout| layout.elements.fits_to_pages())
    }

    pub fn edit_page_settings(
        &mut self,
        sheet: u32,
        settings: PageSettings,
    ) -> Result<Option<PageSettingsEdit>> {
        self.edit_print_configuration(sheet, settings, None)
    }

    pub fn print_header_footer(&self, sheet: u32) -> Result<HeaderFooterSettings> {
        self.workbook.worksheet(sheet)?;
        self.print_layouts.get(&sheet).map_or_else(
            || Ok(HeaderFooterSettings::default()),
            |layout| layout.elements.header_footer_settings(),
        )
    }

    pub fn edit_print_configuration(
        &mut self,
        sheet: u32,
        settings: PageSettings,
        header_footer: Option<&HeaderFooterSettings>,
    ) -> Result<Option<PageSettingsEdit>> {
        self.workbook.worksheet(sheet)?;
        let empty = PrintElements::default();
        let original = self
            .print_layouts
            .get(&sheet)
            .map_or(&empty, |layout| &layout.elements);
        let Some(other) = original.with_settings(settings, header_footer)? else {
            return Ok(None);
        };
        let mut edit = PageSettingsEdit { sheet, other };
        edit.swap(self)?;
        Ok(Some(edit))
    }

    pub fn print_area_reference(&self, sheet: u32) -> Option<String> {
        self.print_layouts.get(&sheet)?.ranges.area_reference()
    }

    pub fn print_title_references(&self, sheet: u32) -> Option<[String; 2]> {
        self.print_layouts.get(&sheet).map_or_else(
            || Some(Default::default()),
            |layout| layout.ranges.title_references(),
        )
    }

    pub fn edit_print_area(
        &mut self,
        sheet: u32,
        selection: Option<GridRange>,
    ) -> Result<Option<PrintAreaEdit>> {
        if selection.is_some_and(|range| {
            range.top < 1
                || range.bottom < range.top
                || range.bottom > LAST_ROW
                || range.left < 1
                || range.right < range.left
                || range.right > LAST_COLUMN
        }) {
            return Err("A área de impressão está fora da planilha.".into());
        }
        self.edit_print_ranges(sheet, |ranges| Ok(ranges.replace_area(selection)))
    }

    pub fn edit_print_titles(
        &mut self,
        sheet: u32,
        rows: &str,
        columns: &str,
    ) -> Result<Option<PrintRangesEdit>> {
        self.edit_print_ranges(sheet, |ranges| ranges.replace_titles(rows, columns))
    }

    fn edit_print_ranges(
        &mut self,
        sheet: u32,
        update: impl FnOnce(&mut PrintRanges) -> Result<bool>,
    ) -> Result<Option<PrintRangesEdit>> {
        self.workbook.worksheet(sheet)?;
        let mut ranges = self
            .print_layouts
            .get(&sheet)
            .map(|layout| layout.ranges.clone())
            .unwrap_or_default();
        if !update(&mut ranges)? {
            return Ok(None);
        }
        let mut edit = PrintRangesEdit {
            sheet,
            other: ranges,
        };
        edit.swap(self)?;
        Ok(Some(edit))
    }

    fn remapped_cell_ranges(
        &self,
        sheet: u32,
        transform: &GridTransform<'_>,
    ) -> Result<CellRangeEdit> {
        let worksheet = &self.workbook.worksheets[sheet as usize];
        self.validate_moved_data_tables(sheet, transform)?;
        let mut merges = Vec::with_capacity(worksheet.merged_cells.len());
        for &merged in &worksheet.merged_cells {
            merges.extend(transform.map_merged_cell(merged)?);
        }
        let merges = (merges != worksheet.merged_cells).then_some(merges);
        let print = self
            .print_layouts
            .get(&sheet)
            .and_then(|layout| layout.ranges.remap(transform));
        let mut parser = self
            .data_validations
            .values()
            .any(DataValidations::has_formulas)
            .then(|| {
                new_parser_english(
                    self.workbook.get_worksheet_names(),
                    self.workbook.get_defined_names_with_scope(),
                    self.workbook.tables.clone(),
                )
            });
        let mut validations = Vec::new();
        for (&index, list) in &self.data_validations {
            let owner = &self.workbook.worksheets[index as usize].name;
            if let Some(updated) =
                list.remap(owner, index, &worksheet.name, transform, parser.as_mut())?
            {
                validations.push((index, updated));
            }
        }
        let links = &worksheet.links;
        let links = links
            .keys()
            .any(|&(row, col)| transform.map_cell(sheet, row, col) != Some((row, col)))
            .then(|| {
                // The anchor moves with the cell. The link target is a literal address or name.
                links
                    .iter()
                    .filter_map(|(&(row, col), link)| {
                        Some((transform.map_cell(sheet, row, col)?, link.clone()))
                    })
                    .collect()
            });
        Ok(CellRangeEdit {
            print,
            breaks: self
                .print_layouts
                .get(&sheet)
                .and_then(|layout| layout.breaks.remap(transform)),
            validations,
            links,
            merges,
            outline: outline::remap_outline(&worksheet.outline, transform),
            scenarios: self
                .scenarios
                .get(&sheet)
                .and_then(|set| set.remap(sheet, transform)),
            watches: self.watched_cells.get(&sheet).and_then(|cells| {
                let updated: WatchCells = cells
                    .iter()
                    .filter_map(|&(row, column)| transform.map_cell(sheet, row, column))
                    .collect();
                (updated != *cells).then_some(updated)
            }),
            ignored_errors: self
                .ignored_errors
                .get(&sheet)
                .and_then(|rules| rules.remap(transform)),
        })
    }

    fn swap_cell_ranges(&mut self, sheet: u32, edit: &mut CellRangeEdit) {
        if let Some(breaks) = &mut edit.breaks {
            self.swap_page_break_axis(sheet, breaks);
        }
        if let Some(ranges) = &mut edit.print {
            std::mem::swap(
                &mut self
                    .print_layouts
                    .get_mut(&sheet)
                    .expect("sheet print layout")
                    .ranges,
                ranges,
            );
        }
        for (index, rules) in &mut edit.validations {
            std::mem::swap(
                self.data_validations
                    .get_mut(index)
                    .expect("sheet validations"),
                rules,
            );
        }
        if let Some(links) = &mut edit.links {
            std::mem::swap(&mut self.workbook.worksheets[sheet as usize].links, links);
        }
        if let Some(merges) = &mut edit.merges {
            std::mem::swap(
                &mut self.workbook.worksheets[sheet as usize].merged_cells,
                merges,
            );
        }
        if let Some(outline) = &mut edit.outline {
            std::mem::swap(
                &mut self.workbook.worksheets[sheet as usize].outline,
                outline,
            );
        }
        if let Some(scenarios) = &mut edit.scenarios {
            std::mem::swap(self.scenarios.entry(sheet).or_default(), scenarios);
        }
        if let Some(cells) = &mut edit.watches {
            self.swap_watches(sheet, cells);
        }
        if let Some(rules) = &mut edit.ignored_errors {
            self.swap_ignored_errors(sheet, rules);
        }
    }

    pub fn filter_target(&self, sheet: u32, row: i32, column: i32) -> Result<FilterTarget> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let (table, top, bottom, left, right) =
            if let Some(table) = table_limits(self, sheet, row, column) {
                let part = self
                    .table_parts
                    .get(&table.name)
                    .ok_or("Metadados da tabela ausentes.")?;
                if part.empty {
                    return Err("Adicione registros à tabela antes de filtrar.".into());
                }
                (
                    Some(table.name),
                    table.area.top,
                    table.body_bottom,
                    table.area.left,
                    table.area.right,
                )
            } else if let Some(filter) = self.saved_filters.get(&sheet) {
                (None, filter.top, filter.bottom, filter.left, filter.right)
            } else {
                if self
                    .workbook
                    .tables
                    .values()
                    .any(|table| table.sheet_name == worksheet.name)
                {
                    return Err("Selecione uma célula dentro da tabela que deseja filtrar.".into());
                }
                let extent = worksheet.dimension();
                (
                    None,
                    extent.min_row,
                    extent.max_row,
                    extent.min_column,
                    extent.max_column,
                )
            };
        if !(left..=right).contains(&column) {
            return Err("Selecione uma coluna dentro do intervalo de dados.".into());
        }
        if bottom <= top {
            return Err("Adicione dados abaixo do cabeçalho antes de filtrar.".into());
        }
        Ok(FilterTarget {
            sheet,
            column,
            top,
            bottom,
            left,
            right,
            table,
        })
    }

    fn filter_label(&self, sheet: u32, row: i32, column: i32) -> String {
        self.get_formatted_cell_value(sheet, row, column)
            .unwrap_or_default()
    }

    fn shared_filter_label(&self, sheet: u32, row: i32, column: i32) -> Option<(i32, &str)> {
        let worksheet = self.workbook.worksheet(sheet).ok()?;
        let cell = worksheet.cell(row, column)?;
        let Cell::SharedString { si, s } = *cell else {
            return None;
        };
        // The display path requires a valid style even when nothing is formatted.
        self.workbook.styles.cell_xfs.get(s as usize)?;
        Some((si, self.workbook.shared_strings.get(si as usize)?))
    }

    fn filter_criteria(&self, target: &FilterTarget) -> Result<Option<&FilterCriteria>> {
        let state = match &target.table {
            Some(table) => self
                .table_parts
                .get(table)
                .and_then(|part| part.filter.as_ref()),
            None => self.saved_filters.get(&target.sheet),
        };
        let active = state.filter(|state| state.column.is_some());
        if active.is_some_and(|state| state.criteria.is_none()) {
            return Err(
                "Limpe o filtro avançado do Excel antes de aplicar novos critérios.".into(),
            );
        }
        let criteria = active.and_then(|state| state.criteria.as_ref());
        if criteria.into_iter().flat_map(|rules| rules.values()).any(|rule| {
            matches!(rule, Criterion::Color(kind, id) if self.dxf_filter_color(*kind, *id).is_none())
        }) {
            return Err("O filtro por cor aponta para um estilo ausente no arquivo.".into());
        }
        Ok(criteria)
    }

    pub fn has_filter_criterion(&self, target: &FilterTarget) -> Result<bool> {
        Ok(self
            .filter_criteria(target)?
            .is_some_and(|criteria| criteria.contains_key(&target.column)))
    }

    pub fn text_filter(&self, target: &FilterTarget) -> Result<Option<&TextCondition>> {
        let criterion = self
            .filter_criteria(target)?
            .and_then(|criteria| criteria.get(&target.column));
        Ok(match criterion {
            Some(Criterion::Text(condition)) => Some(condition),
            _ => None,
        })
    }

    pub fn dynamic_filter(&self, target: &FilterTarget) -> Result<Option<DynamicFilter>> {
        Ok(
            match self
                .filter_criteria(target)?
                .and_then(|rules| rules.get(&target.column))
            {
                Some(Criterion::Dynamic(preset, _)) => Some(*preset),
                _ => None,
            },
        )
    }

    pub fn rank_filter(&self, target: &FilterTarget) -> Result<Option<RankFilter>> {
        Ok(
            match self
                .filter_criteria(target)?
                .and_then(|rules| rules.get(&target.column))
            {
                Some(Criterion::Rank(rank, _)) => Some(*rank),
                _ => None,
            },
        )
    }

    fn dxf_filter_color(&self, kind: ColorFilterKind, id: u32) -> Option<Option<u32>> {
        let dxf = self.workbook.styles.dxfs.get(id as usize)?;
        let color = match kind {
            ColorFilterKind::Fill => dxf.fill.as_ref().map(|fill| &fill.color),
            ColorFilterKind::Font => dxf.font.as_ref().map(|font| &font.color),
        };
        Some(color.and_then(|color| filter_rgb(color, &self.workbook.theme)))
    }

    fn filter_cell_colors(&self, sheet: u32, row: i32, column: i32) -> (Option<u32>, Option<u32>) {
        let theme = &self.workbook.theme;
        let colors = |style: &Style| {
            (
                filter_rgb(&style.fill.color, theme),
                filter_rgb(&style.font.color, theme),
            )
        };
        if let Ok(Some(conditional)) = self.get_conditional_style_for_cell(sheet, row, column) {
            return colors(&conditional.style);
        }
        let styles = &self.workbook.styles;
        let Some(style) = self
            .get_cell_style_index(sheet, row, column)
            .ok()
            .and_then(|index| styles.cell_xfs.get(index as usize))
        else {
            return (None, None);
        };
        (
            styles
                .fills
                .get(style.fill_id as usize)
                .and_then(|fill| filter_rgb(&fill.color, theme)),
            styles
                .fonts
                .get(style.font_id as usize)
                .and_then(|font| filter_rgb(&font.color, theme)),
        )
    }

    pub fn list_filter_colors(&self, target: &FilterTarget) -> Result<FilterColors> {
        let criteria = self.filter_criteria(target)?;
        let mut rules = criteria.map_or_else(Vec::new, |rules| {
            self.compile_criteria(rules, Some(target.column))
        });
        let styles = self.date_styles_for(&rules);
        let mut fills = std::collections::BTreeSet::new();
        let mut fonts = std::collections::BTreeSet::new();
        let mut displayed_icons = std::collections::BTreeSet::new();
        let mut has_cells_without_icons = false;
        let check_icons = !self.workbook.worksheets[target.sheet as usize]
            .conditional_formatting
            .is_empty();
        for row in target.top + 1..=target.bottom {
            if self.matches_criteria(target.sheet, row, &mut rules, &styles) {
                let (fill, font) = self.filter_cell_colors(target.sheet, row, target.column);
                fills.insert(fill);
                fonts.insert(font);
                if check_icons {
                    match self.get_cell_icon(target.sheet, row, target.column) {
                        CellIcon::Absent => has_cells_without_icons = true,
                        CellIcon::Excel(icon) => {
                            displayed_icons.insert(icon);
                        }
                        CellIcon::Other => {}
                    }
                }
            }
        }
        let active = match criteria.and_then(|rules| rules.get(&target.column)) {
            Some(Criterion::Color(kind, dxf)) => {
                self.dxf_filter_color(*kind, *dxf).map(|rgb| (*kind, rgb))
            }
            _ => None,
        };
        if let Some((kind, rgb)) = active {
            match kind {
                ColorFilterKind::Fill => fills.insert(rgb),
                ColorFilterKind::Font => fonts.insert(rgb),
            };
        }
        let active_icon = match criteria.and_then(|rules| rules.get(&target.column)) {
            Some(Criterion::Icon(icon)) => Some(*icon),
            _ => None,
        };
        let mut icons: Vec<_> = displayed_icons
            .into_iter()
            .map(|icon| IconFilter {
                set: icon.set,
                index: Some(icon.index),
            })
            .collect();
        if let Some(icon) = active_icon.filter(|icon| !icons.contains(icon)) {
            icons.push(icon);
        }
        if has_cells_without_icons
            && !icons.iter().any(|icon| icon.index.is_none())
            && let Some(icon) = icons.first()
        {
            icons.push(IconFilter {
                set: icon.set,
                index: None,
            });
        }
        Ok(FilterColors {
            fills: fills.into_iter().collect(),
            fonts: fonts.into_iter().collect(),
            active,
            icons,
            active_icon,
        })
    }

    fn compile_criteria(
        &self,
        criteria: &FilterCriteria,
        except: Option<i32>,
    ) -> Vec<(i32, CompiledCriterion)> {
        criteria
            .iter()
            .filter(|&(&column, _)| Some(column) != except)
            .map(|(&column, criterion)| {
                let rule = match criterion {
                    Criterion::Values(selection) => CompiledCriterion::Values {
                        allowed: selection
                            .values
                            .iter()
                            .map(|value| value.to_lowercase())
                            .collect(),
                        dates: selection.dates.iter().copied().collect(),
                        common_strings: Vec::new(),
                        matched_strings: HashMap::new(),
                    },
                    Criterion::Comparison(condition) => CompiledCriterion::Comparison(*condition),
                    Criterion::Text(condition) => CompiledCriterion::Text(condition.clone()),
                    Criterion::Icon(icon) => CompiledCriterion::Icon(*icon),
                    Criterion::Dynamic(preset, bounds) => {
                        CompiledCriterion::Dynamic(*preset, *bounds)
                    }
                    Criterion::Color(kind, dxf) => CompiledCriterion::Color {
                        kind: *kind,
                        rgb: self.dxf_filter_color(*kind, *dxf).flatten(),
                    },
                    Criterion::Rank(rank, cutoff) => CompiledCriterion::Rank {
                        top: rank.top,
                        cutoff: *cutoff,
                    },
                };
                (column, rule)
            })
            .collect()
    }

    fn rank_cutoff(
        &self,
        sheet: u32,
        rows: std::ops::RangeInclusive<i32>,
        column: i32,
        rank: RankFilter,
    ) -> Option<f64> {
        let mut values: Vec<_> = rows
            .filter_map(
                |row| match self.get_cell_value_by_index(sheet, row, column) {
                    Ok(CellValue::Number(value)) if value.is_finite() => Some(value),
                    _ => None,
                },
            )
            .collect();
        rank.cutoff(&mut values)
    }

    fn date_styles(&self) -> Vec<bool> {
        let styles = &self.workbook.styles;
        styles
            .cell_xfs
            .iter()
            .map(|style| uses_calendar_date(&get_num_fmt(style.num_fmt_id, &styles.num_fmts)))
            .collect()
    }

    fn date_styles_for(&self, rules: &[(i32, CompiledCriterion)]) -> Vec<bool> {
        if rules.iter().any(|(_, rule)| match rule {
            CompiledCriterion::Values { dates, .. } => !dates.is_empty(),
            CompiledCriterion::Dynamic(preset, _) => !preset.is_average(),
            _ => false,
        }) {
            self.date_styles()
        } else {
            Vec::new()
        }
    }

    fn filter_date(
        &self,
        sheet: u32,
        row: i32,
        column: i32,
        styles: &[bool],
    ) -> Option<FilterDate> {
        let Ok(CellValue::Number(value)) = self.get_cell_value_by_index(sheet, row, column) else {
            return None;
        };
        self.has_date_format(sheet, row, column, styles)
            .then(|| FilterDate::from_serial(value))
            .flatten()
    }

    fn has_date_format(&self, sheet: u32, row: i32, column: i32, styles: &[bool]) -> bool {
        self.get_cell_style_index(sheet, row, column)
            .ok()
            .and_then(|index| styles.get(index as usize))
            .copied()
            .unwrap_or(false)
    }

    fn matches_criteria(
        &self,
        sheet: u32,
        row: i32,
        rules: &mut [(i32, CompiledCriterion)],
        styles: &[bool],
    ) -> bool {
        rules.iter_mut().all(|(column, criterion)| match criterion {
            CompiledCriterion::Values { allowed, dates, common_strings, matched_strings } => {
                if let Some((id, label)) = self.shared_filter_label(sheet, row, *column) {
                    if allowed.is_empty() {
                        return false;
                    }
                    let index = id as usize;
                    if index < FILTER_TEXT_CACHE_LIMIT {
                        if index >= common_strings.len() {
                            common_strings.resize((index + 1).next_power_of_two(), None);
                        }
                        return *common_strings[index]
                            .get_or_insert_with(|| allowed.contains(&label.to_lowercase()));
                    }
                    if let Some(&matched) = matched_strings.get(&id) {
                        return matched;
                    }
                    let matched = allowed.contains(&label.to_lowercase());
                    if matched_strings.len() < FILTER_TEXT_CACHE_LIMIT {
                        matched_strings.insert(id, matched);
                    }
                    matched
                } else if !dates.is_empty()
                    && let Some(date) = self.filter_date(sheet, row, *column, styles)
                {
                    DateGroup::includes(dates, date)
                } else {
                    !allowed.is_empty()
                        && allowed.contains(&self.filter_label(sheet, row, *column).to_lowercase())
                }
            }
            CompiledCriterion::Comparison(condition) => {
                matches!(self.get_cell_value_by_index(sheet, row, *column),
                    Ok(CellValue::Number(value)) if condition.matches(value))
            }
            CompiledCriterion::Rank { top, cutoff } => cutoff.is_some_and(|cutoff| {
                matches!(self.get_cell_value_by_index(sheet, row, *column), Ok(CellValue::Number(value))
                    if value.is_finite() && if *top { value >= cutoff } else { value <= cutoff })
            }),
            CompiledCriterion::Icon(icon) => icon.matches(self.get_cell_icon(sheet, row, *column)),
            CompiledCriterion::Color { kind, rgb } => {
                let (fill, font) = self.filter_cell_colors(sheet, row, *column);
                let actual = match kind {
                    ColorFilterKind::Fill => fill,
                    ColorFilterKind::Font => font,
                };
                actual == *rgb
            }
            CompiledCriterion::Dynamic(preset, bounds) => {
                (preset.is_average() || self.has_date_format(sheet, row, *column, styles))
                    && matches!(
                        self.get_cell_value_by_index(sheet, row, *column),
                        Ok(CellValue::Number(value)) if preset.matches(value, *bounds)
                    )
            }
            CompiledCriterion::Text(condition) => {
                let Ok(value) = self.get_cell_value_by_index(sheet, row, *column) else {
                    return false;
                };
                let formatted = (condition.needs_formatted()
                    && matches!(value, CellValue::Number(_) | CellValue::Boolean(_)))
                .then(|| self.filter_label(sheet, row, *column));
                condition.matches(&value, formatted.as_deref())
            }
        })
    }

    pub fn list_filter_values(
        &self,
        target: &FilterTarget,
    ) -> Result<(Vec<FilterValue>, Option<FilterSelection>)> {
        self.list_filter_options(target, false)
    }

    pub fn list_filter_choices(
        &self,
        target: &FilterTarget,
    ) -> Result<(Vec<FilterValue>, Option<FilterSelection>)> {
        self.list_filter_options(target, true)
    }

    fn list_filter_options(
        &self,
        target: &FilterTarget,
        group_dates: bool,
    ) -> Result<(Vec<FilterValue>, Option<FilterSelection>)> {
        let active = self.filter_criteria(target)?;
        let choices = match active.and_then(|rules| rules.get(&target.column)) {
            Some(Criterion::Values(choices)) => Some(choices.clone()),
            _ => None,
        };
        let mut rules = active.map_or_else(Vec::new, |rules| {
            self.compile_criteria(rules, Some(target.column))
        });
        let styles = if group_dates {
            self.date_styles()
        } else {
            self.date_styles_for(&rules)
        };
        let mut by_label = HashMap::<String, FilterValue>::new();
        let mut repeated_text = HashMap::<i32, (String, usize)>::new();
        let mut by_date = BTreeMap::<FilterDate, usize>::new();
        for row in target.top + 1..=target.bottom {
            if !self.matches_criteria(target.sheet, row, &mut rules, &styles) {
                continue;
            }
            if let Some((id, label)) = self.shared_filter_label(target.sheet, row, target.column) {
                if let Some((_, repeats)) = repeated_text.get_mut(&id) {
                    *repeats += 1;
                    continue;
                }
                let folded = label.to_lowercase();
                if repeated_text.len() < FILTER_TEXT_CACHE_LIMIT {
                    repeated_text.insert(id, (folded.clone(), 0));
                }
                by_label
                    .entry(folded)
                    .or_insert_with(|| FilterValue {
                        label: label.to_owned(),
                        count: 0,
                        date: None,
                    })
                    .count += 1;
                continue;
            }
            if group_dates
                && let Some(date) = self.filter_date(target.sheet, row, target.column, &styles)
            {
                *by_date.entry(date).or_default() += 1;
                continue;
            }
            let label = self.filter_label(target.sheet, row, target.column);
            let entry = by_label.entry(label.to_lowercase()).or_insert(FilterValue {
                label,
                count: 0,
                date: None,
            });
            entry.count += 1;
        }
        // The first occurrence entered by_label in row order, including when
        // another shared string ID has the same case-insensitive label.
        for (folded, repeats) in repeated_text.into_values() {
            by_label
                .get_mut(&folded)
                .expect("label already counted")
                .count += repeats;
        }
        if let Some(choices) = &choices {
            for label in &choices.values {
                by_label
                    .entry(label.to_lowercase())
                    .or_insert_with(|| FilterValue {
                        label: label.clone(),
                        count: 0,
                        date: None,
                    });
            }
            if group_dates {
                for group in &choices.dates {
                    if let DateGroup::Day(date) = group {
                        by_date.entry(*date).or_default();
                    }
                }
            }
        }
        let mut entries = by_label.into_iter().collect::<Vec<_>>();
        entries.sort_unstable_by(|(a, _), (b, _)| {
            a.is_empty().cmp(&b.is_empty()).then_with(|| a.cmp(b))
        });
        Ok((
            by_date
                .into_iter()
                .map(|(date, count)| FilterValue {
                    label: date.label(),
                    count,
                    date: Some(date),
                })
                .chain(entries.into_iter().map(|(_, value)| value))
                .collect(),
            choices,
        ))
    }

    pub fn apply_filter_values(
        &mut self,
        target: FilterTarget,
        choices: Vec<String>,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        self.apply_filter_selection(
            target,
            FilterSelection {
                values: choices,
                dates: Vec::new(),
            },
        )
    }

    pub fn apply_filter_selection(
        &mut self,
        target: FilterTarget,
        mut choices: FilterSelection,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        let mut unique = HashSet::new();
        choices
            .values
            .retain(|label| unique.insert(label.to_lowercase()));
        choices.dates.sort_unstable();
        choices.dates.dedup();
        let criterion = (!choices.is_empty()).then_some(Criterion::Values(choices));
        self.apply_filter_criterion(target, criterion)
    }

    pub fn apply_filter_condition(
        &mut self,
        target: FilterTarget,
        condition: FilterCondition,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        self.apply_filter_criterion(target, Some(Criterion::Comparison(condition)))
    }

    pub fn apply_text_filter(
        &mut self,
        target: FilterTarget,
        condition: TextCondition,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        self.apply_filter_criterion(target, Some(Criterion::Text(condition)))
    }

    fn apply_filter_criterion(
        &mut self,
        target: FilterTarget,
        criterion: Option<Criterion>,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        self.apply_filter_criterion_at(target, criterion, Local::now().date_naive())
    }

    fn apply_filter_criterion_at(
        &mut self,
        target: FilterTarget,
        criterion: Option<Criterion>,
        today: NaiveDate,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        let mut criteria = self.filter_criteria(&target)?.cloned().unwrap_or_default();
        match criterion {
            Some(criterion) => {
                criteria.insert(target.column, criterion);
            }
            None => {
                criteria.remove(&target.column);
            }
        }
        self.apply_filter_criteria(target, criteria, today)
    }

    fn apply_filter_criteria(
        &mut self,
        target: FilterTarget,
        mut criteria: FilterCriteria,
        today: NaiveDate,
    ) -> Result<Option<(Filter, Vec<i32>)>> {
        complete_dynamic_bounds(
            &self.model,
            target.sheet,
            target.top + 1..=target.bottom,
            &mut criteria,
            today,
        );
        for (&column, criterion) in &mut criteria {
            if let Criterion::Rank(rank, cutoff @ None) = criterion {
                *cutoff =
                    self.rank_cutoff(target.sheet, target.top + 1..=target.bottom, column, *rank);
            }
        }
        let rules = self.compile_criteria(&criteria, None);
        let styles = self.date_styles_for(&rules);
        let state = SavedFilter::for_criteria(
            target.top,
            target.bottom,
            target.left,
            target.right,
            criteria,
        )?;
        let filter = Filter {
            sheet: target.sheet,
            column: target.column,
            first: target.top + 1,
            last: target.bottom,
            value: String::new(),
        };
        if let Some(name) = target.table {
            self.table_parts
                .get_mut(&name)
                .expect("filter target from the workbook")
                .filter = Some(state);
        } else {
            self.saved_filters.insert(target.sheet, state);
        }
        Ok(self.refresh_filter_rows(filter, rules, &styles))
    }

    fn refresh_filter_rows(
        &mut self,
        filter: Filter,
        mut rules: Vec<(i32, CompiledCriterion)>,
        styles: &[bool],
    ) -> Option<(Filter, Vec<i32>)> {
        let Filter {
            sheet, first, last, ..
        } = filter;
        let mut hidden = vec![false; (last - first + 1).max(0) as usize];
        let mut visible = Vec::new();
        if !rules.is_empty() {
            for (offset, is_hidden) in hidden.iter_mut().enumerate() {
                let row = first + offset as i32;
                if self.matches_criteria(sheet, row, &mut rules, styles) {
                    visible.push(row);
                } else {
                    *is_hidden = true;
                }
            }
        }
        set_hidden_rows(
            &mut self.model.workbook.worksheets[sheet as usize].rows,
            first,
            hidden,
        );
        self.recalculate_filter_dependents(sheet);
        let outline = &self.workbook.worksheets[sheet as usize].outline.rows;
        if !outline.hidden_spans().is_empty() {
            visible.retain(|&row| !outline.hides(row));
        }
        (!rules.is_empty()).then_some((filter, visible))
    }

    fn write_input(&mut self, sheet: u32, row: i32, column: i32, value: String) -> Result<()> {
        self.formula_values_current = false;
        let empty_table = self.table_destination(sheet, row, column, !value.is_empty())?;
        if !value.is_empty() && !value.starts_with('\'') {
            let mut style = self.model.get_style_for_cell(sheet, row, column)?;
            if style.num_fmt == "@" {
                style.quote_prefix = false;
                self.model
                    .set_user_input(sheet, row, column, format!("'{value}"))?;
                self.model.set_cell_style(sheet, row, column, &style)?;
                self.mark_table_data(empty_table);
                return Ok(());
            }
        }
        self.model.set_user_input(sheet, row, column, value)?;
        self.mark_table_data(empty_table);
        Ok(())
    }

    fn table_destination(
        &self,
        sheet: u32,
        row: i32,
        column: i32,
        has_value: bool,
    ) -> Result<Option<String>> {
        let target_sheet = &self.workbook.worksheets[sheet as usize].name;
        let mut empty_table = None;
        for table in self
            .workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == *target_sheet)
        {
            let Some((first, last)) = table.reference.split_once(':') else {
                continue;
            };
            let Some(((top, left), (bottom, right))) = address(first).zip(address(last)) else {
                continue;
            };
            if !(left..=right).contains(&column) {
                continue;
            }
            if row == top && table.header_row_count != 0 {
                return Err("Renomear colunas de uma tabela ainda não está disponível.".into());
            }
            if has_value
                && (top + 1..=bottom - table.totals_row_count as i32).contains(&row)
                && self
                    .table_parts
                    .get(&table.name)
                    .is_some_and(|part| part.empty)
            {
                empty_table = Some(table.name.clone());
            }
        }
        Ok(empty_table)
    }

    fn mark_table_data(&mut self, empty_table: Option<String>) {
        if let Some(name) = empty_table {
            self.table_parts.get_mut(&name).unwrap().empty = false;
        }
    }

    fn active_filters(&self, sheet: u32) -> impl Iterator<Item = (Option<&str>, &SavedFilter)> {
        let name = self
            .workbook
            .worksheets
            .get(sheet as usize)
            .map(|tab| &tab.name);
        let sheet_filter = self.saved_filters.get(&sheet).map(|filter| (None, filter));
        let table_filters = self
            .workbook
            .tables
            .values()
            .filter(move |table| Some(&table.sheet_name) == name)
            .filter_map(|table| {
                let filter = self.table_parts.get(&table.name)?.filter.as_ref()?;
                Some((Some(table.name.as_str()), filter))
            });
        sheet_filter
            .into_iter()
            .chain(table_filters)
            .filter(|(_, filter)| filter.column.is_some())
    }

    fn default_filter(&self, sheet: u32) -> Option<(Option<&str>, &SavedFilter)> {
        self.active_filters(sheet).min_by_key(|(table, _)| *table)
    }

    pub fn has_active_filters(&self, sheet: u32) -> bool {
        self.active_filters(sheet).next().is_some()
    }

    pub fn active_filter_areas(&self, sheet: u32) -> Vec<FilterArea<'_>> {
        let mut areas: Vec<_> = self
            .active_filters(sheet)
            .map(|(table, filter)| FilterArea {
                table,
                range: GridRange::between((filter.top, filter.left), (filter.bottom, filter.right)),
                active_column: filter.column.expect("active filter"),
            })
            .collect();
        areas.sort_unstable_by_key(|area| (area.range.top, area.range.left, area.table));
        areas
    }

    fn active_filter_at(
        &self,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Option<(Option<&str>, &SavedFilter)> {
        if let Some(filter) = self.saved_filters.get(&sheet).filter(|filter| {
            filter.advanced.is_some()
                && filter.column.is_some()
                && (filter.top..=filter.bottom).contains(&row)
                && (filter.left..=filter.right).contains(&column)
        }) {
            return Some((None, filter));
        }
        if let Some(table) = table_limits(self, sheet, row, column) {
            return self
                .active_filters(sheet)
                .find(|(name, _)| *name == Some(table.name.as_str()));
        }
        if let Some(filter) = self.saved_filters.get(&sheet).filter(|filter| {
            (filter.top..=filter.bottom).contains(&row)
                && (filter.left..=filter.right).contains(&column)
        }) {
            return filter.column.map(|_| (None, filter));
        }
        let mut filters = self.active_filters(sheet);
        let first = filters.next()?;
        filters.next().is_none().then_some(first)
    }

    pub fn saved_view_is_table(&self, sheet: u32) -> bool {
        self.default_filter(sheet)
            .is_some_and(|(table, _)| table.is_some())
    }

    pub fn filter_is_table(&self, filter: &Filter) -> bool {
        self.active_filters(filter.sheet)
            .any(|(table, saved)| table.is_some() && filter.matches_saved(saved))
    }

    fn active_saved_filter(&self, sheet: u32) -> Option<&SavedFilter> {
        self.default_filter(sheet).map(|(_, filter)| filter)
    }

    fn describe_filter(&self, sheet: u32, table: Option<&str>, saved: &SavedFilter) -> Filter {
        let empty_table = table.is_some_and(|name| self.table_parts[name].empty);
        Filter {
            sheet,
            column: saved.column.expect("active filter"),
            value: String::new(),
            first: saved.top + 1,
            last: if empty_table { saved.top } else { saved.bottom },
        }
    }

    pub fn filter_at(&self, sheet: u32, row: i32, column: i32) -> Option<Filter> {
        let (table, saved) = self.active_filter_at(sheet, row, column)?;
        Some(self.describe_filter(sheet, table, saved))
    }

    pub fn visible_filter_rows_in_areas(
        &self,
        filter: &Filter,
        visible: &[i32],
        areas: &CellAreas,
    ) -> Vec<i32> {
        let Some((_, saved)) = self
            .active_filters(filter.sheet)
            .find(|(_, saved)| filter.matches_saved(saved))
        else {
            return Vec::new();
        };
        let bounds = areas.bounds();
        let start = visible.partition_point(|&row| row < bounds.top);
        visible[start..]
            .iter()
            .copied()
            .take_while(|&row| row <= bounds.bottom)
            .filter(|&row| areas.intersects_row(row, saved.left, saved.right))
            .collect()
    }

    pub fn visible_filter_rows(&self, filter: &Filter) -> Vec<i32> {
        if filter.first > filter.last {
            return Vec::new();
        }
        let mut hidden = vec![false; (filter.last - filter.first + 1) as usize];
        let sheet = &self.workbook.worksheets[filter.sheet as usize];
        sheet.outline.rows.mark_hidden(filter.first, &mut hidden);
        for row in &sheet.rows {
            if row.hidden
                && let Some(flag) = hidden.get_mut((row.r - filter.first) as usize)
            {
                *flag = true;
            }
        }
        (filter.first..=filter.last)
            .zip(hidden)
            .filter_map(|(row, hidden)| (!hidden).then_some(row))
            .collect()
    }

    pub fn saved_view(&self, sheet: u32) -> Option<(Filter, Vec<i32>)> {
        let (table, saved) = self.default_filter(sheet)?;
        let filter = self.describe_filter(sheet, table, saved);
        let visible = self.visible_filter_rows(&filter);
        Some((filter, visible))
    }

    pub fn saved_view_at(&self, sheet: u32, row: i32, column: i32) -> Option<(Filter, Vec<i32>)> {
        let filter = self.filter_at(sheet, row, column)?;
        let visible = self.visible_filter_rows(&filter);
        Some((filter, visible))
    }

    pub fn clear_saved_view(&mut self, sheet: u32) -> bool {
        let Some((table, _)) = self.default_filter(sheet) else {
            return false;
        };
        self.clear_filter_area(sheet, table.map(str::to_owned).as_deref())
    }

    pub fn range_auto_filter(&self, sheet: u32) -> Option<GridRange> {
        self.saved_filters
            .get(&sheet)
            .filter(|filter| filter.advanced.is_none())
            .map(|filter| {
                GridRange::between((filter.top, filter.left), (filter.bottom, filter.right))
            })
    }

    pub fn range_filter_contains_rows(&self, sheet: u32, first: i32, last: i32) -> bool {
        self.saved_filters.get(&sheet).is_some_and(|filter| {
            filter.column.is_some() && first > filter.top && last <= filter.bottom
        })
    }

    fn table_filter_enabled(&self, name: &str) -> bool {
        self.table_parts.get(name).map_or_else(
            || {
                self.workbook
                    .tables
                    .get(name)
                    .is_some_and(|table| table.has_filters)
            },
            |part| part.filter.is_some(),
        )
    }

    pub fn auto_filter_enabled_at(&self, sheet: u32, row: i32, column: i32) -> bool {
        if let Some(table) = table_limits(self, sheet, row, column) {
            self.table_filter_enabled(&table.name)
        } else {
            self.range_auto_filter(sheet).is_some_and(|area| {
                (area.top..=area.bottom).contains(&row)
                    && (area.left..=area.right).contains(&column)
            })
        }
    }

    pub fn has_filter_arrow(&self, sheet: u32, row: i32, column: i32) -> bool {
        self.range_auto_filter(sheet)
            .is_some_and(|area| area.top == row && (area.left..=area.right).contains(&column))
            || table_limits(self, sheet, row, column).is_some_and(|table| {
                table.area.top == row && self.table_filter_enabled(&table.name)
            })
    }

    pub fn edit_toggle_auto_filter(
        &mut self,
        sheet: u32,
        selected: GridRange,
    ) -> Result<(bool, FilterEdit)> {
        let Some(table) = table_limits(self, sheet, selected.top, selected.left) else {
            return self.edit_toggle_range_auto_filter(sheet, selected);
        };
        if !(selected.top..=table.area.bottom).contains(&selected.bottom)
            || !(selected.left..=table.area.right).contains(&selected.right)
        {
            return Err(
                "Selecione células dentro de uma única tabela para alternar seu AutoFiltro.".into(),
            );
        }
        let part = self
            .table_parts
            .get(&table.name)
            .ok_or("Metadados da tabela ausentes.")?;
        let state = if part.filter.is_some() {
            None
        } else {
            Some(SavedFilter::for_criteria(
                table.area.top,
                table.body_bottom,
                table.area.left,
                table.area.right,
                FilterCriteria::new(),
            )?)
        };
        let enabled = state.is_some();
        let (_, edit) = self.track_filter_change(sheet, |book| {
            if !enabled {
                book.clear_filter_area(sheet, Some(&table.name));
            }
            book.table_parts.get_mut(&table.name).unwrap().filter = state;
            Ok(None)
        })?;
        Ok((
            enabled,
            edit.expect("the table filter was added or removed"),
        ))
    }

    pub fn edit_toggle_range_auto_filter(
        &mut self,
        sheet: u32,
        selected: GridRange,
    ) -> Result<(bool, FilterEdit)> {
        let worksheet = self.workbook.worksheet(sheet)?;
        if !(1..=selected.bottom).contains(&selected.top)
            || selected.bottom > LAST_ROW
            || !(1..=selected.right).contains(&selected.left)
            || selected.right > 16_384
        {
            return Err("A seleção ultrapassa os limites da planilha.".into());
        }
        let intersects = |area: GridRange, other: GridRange| {
            area.top <= other.bottom
                && other.top <= area.bottom
                && area.left <= other.right
                && other.left <= area.right
        };
        if self
            .table_outlines(sheet)
            .iter()
            .any(|table| intersects(selected, table.area))
        {
            return Err("Use as setas do cabeçalho para filtrar uma tabela.".into());
        }

        let state = if let Some(current) = self.range_auto_filter(sheet) {
            if !intersects(selected, current) {
                return Err(
                    "Selecione uma célula do intervalo com AutoFiltro para desativá-lo.".into(),
                );
            }
            None
        } else {
            let area = self.table_selection(sheet, selected)?;
            if area.bottom <= area.top
                || !worksheet
                    .sheet_data
                    .cells_in_row_between(area.top, area.left, area.right)
                    .any(|(_, cell)| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
            {
                return Err("Selecione um intervalo com cabeçalho e dados para filtrar.".into());
            }
            if self
                .table_outlines(sheet)
                .iter()
                .any(|table| intersects(area, table.area))
            {
                return Err("Selecione um intervalo fora das tabelas existentes.".into());
            }
            Some(SavedFilter::for_criteria(
                area.top,
                area.bottom,
                area.left,
                area.right,
                FilterCriteria::new(),
            )?)
        };
        let enabled = state.is_some();
        let (_, edit) = self.track_filter_change(sheet, |book| {
            if let Some(state) = state {
                if book
                    .saved_filters
                    .get(&sheet)
                    .is_some_and(|filter| filter.advanced.is_some())
                {
                    book.clear_filter_area(sheet, None);
                }
                book.saved_filters.insert(sheet, state);
            } else {
                book.clear_filter_area(sheet, None);
                book.saved_filters.remove(&sheet);
            }
            Ok(None)
        })?;
        Ok((
            enabled,
            edit.expect("the range filter was added or removed"),
        ))
    }

    fn value_filter_target(&self, sheet: u32, row: i32, column: i32) -> Result<FilterTarget> {
        let target = self.filter_target(sheet, row, column)?;
        if !(target.top + 1..=target.bottom).contains(&row) {
            return Err("Selecione uma célula de dados dentro da área a filtrar.".into());
        }
        self.filter_criteria(&target)?;
        Ok(target)
    }

    pub fn can_filter_by_cell(&self, sheet: u32, row: i32, column: i32) -> bool {
        self.value_filter_target(sheet, row, column).is_ok()
    }

    pub fn edit_filter_by_cell(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<FilterUpdate> {
        let target = self.value_filter_target(sheet, row, column)?;
        let choices = match self.filter_date(sheet, row, column, &self.date_styles()) {
            Some(date) => FilterSelection {
                dates: vec![DateGroup::Day(date)],
                values: Vec::new(),
            },
            None => FilterSelection {
                dates: Vec::new(),
                values: vec![self.filter_label(sheet, row, column)],
            },
        };
        self.edit_filter_selection(target, choices)
    }

    pub fn edit_reapply_filter(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<FilterUpdate> {
        self.edit_reapply_filter_at(sheet, row, column, Local::now().date_naive())
    }

    pub fn edit_reapply_filter_at(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
        today: NaiveDate,
    ) -> Result<FilterUpdate> {
        let (table, saved) = self
            .active_filter_at(sheet, row, column)
            .ok_or("Selecione uma área com filtro ativo.")?;
        if let Some(advanced) = saved.advanced {
            let options = AdvancedFilterOptions {
                source: GridRange::between((saved.top, saved.left), (saved.bottom, saved.right)),
                criteria: advanced.criteria,
                unique: advanced.unique,
            };
            let plan = self.plan_advanced_filter(sheet, options)?;
            return self.apply_advanced_filter(plan);
        }
        let target = FilterTarget {
            sheet,
            column: saved.column.unwrap_or(column),
            top: saved.top,
            bottom: saved.bottom,
            left: saved.left,
            right: saved.right,
            table: table.map(str::to_owned),
        };
        let criteria = self
            .filter_criteria(&target)?
            .ok_or("Este tipo de filtro importado ainda não pode ser reaplicado.")?;
        if criteria
            .values()
            .any(|value| matches!(value, Criterion::Rank(..) | Criterion::Dynamic(..)))
        {
            let mut criteria = criteria.clone();
            for criterion in criteria.values_mut() {
                match criterion {
                    Criterion::Rank(_, cutoff) => *cutoff = None,
                    Criterion::Dynamic(_, bounds) => *bounds = None,
                    _ => {}
                }
            }
            return self.track_filter_change(sheet, |book| {
                book.apply_filter_criteria(target, criteria, today)
            });
        }
        let rules = self.compile_criteria(criteria, None);
        let styles = self.date_styles_for(&rules);
        let filter = self.describe_filter(sheet, table, saved);
        self.track_filter_change(sheet, |book| {
            Ok(book.refresh_filter_rows(filter, rules, &styles))
        })
    }

    pub fn edit_filter_values(
        &mut self,
        target: FilterTarget,
        values: Vec<String>,
    ) -> Result<FilterUpdate> {
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_values(target, values)
        })
    }

    pub fn edit_filter_selection(
        &mut self,
        target: FilterTarget,
        choices: FilterSelection,
    ) -> Result<FilterUpdate> {
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_selection(target, choices)
        })
    }

    pub fn edit_filter_condition(
        &mut self,
        target: FilterTarget,
        condition: FilterCondition,
    ) -> Result<FilterUpdate> {
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_condition(target, condition)
        })
    }

    pub fn edit_text_filter(
        &mut self,
        target: FilterTarget,
        condition: TextCondition,
    ) -> Result<FilterUpdate> {
        self.track_filter_change(target.sheet, |book| {
            book.apply_text_filter(target, condition)
        })
    }

    pub fn edit_dynamic_filter(
        &mut self,
        target: FilterTarget,
        preset: DynamicFilter,
    ) -> Result<FilterUpdate> {
        self.edit_dynamic_filter_at(target, preset, Local::now().date_naive())
    }

    pub fn edit_dynamic_filter_at(
        &mut self,
        target: FilterTarget,
        preset: DynamicFilter,
        today: NaiveDate,
    ) -> Result<FilterUpdate> {
        if preset.xml_name().is_none() {
            return Err("Condição dinâmica inválida.".into());
        }
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_criterion_at(target, Some(Criterion::Dynamic(preset, None)), today)
        })
    }

    pub fn edit_rank_filter(
        &mut self,
        target: FilterTarget,
        rank: RankFilter,
    ) -> Result<FilterUpdate> {
        let rank = rank.validate()?;
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_criterion(target, Some(Criterion::Rank(rank, None)))
        })
    }

    pub fn edit_icon_filter(
        &mut self,
        target: FilterTarget,
        icon: IconFilter,
    ) -> Result<FilterUpdate> {
        if IconFilter::new(icon.set, icon.index).is_none() {
            return Err("O ícone está fora do conjunto especificado.".into());
        }
        self.track_filter_change(target.sheet, |book| {
            book.apply_filter_criterion(target, Some(Criterion::Icon(icon)))
        })
    }

    pub fn edit_color_filter(
        &mut self,
        target: FilterTarget,
        kind: ColorFilterKind,
        rgb: Option<u32>,
    ) -> Result<FilterUpdate> {
        self.filter_criteria(&target)?;
        let initial_count = self.workbook.styles.dxfs.len();
        let id = self.register_color_format(kind, rgb)?;
        let result = self.track_filter_change(target.sheet, |book| {
            book.apply_filter_criterion(target, Some(Criterion::Color(kind, id)))
        });
        if result.is_err() {
            self.workbook.styles.dxfs.truncate(initial_count);
        }
        result
    }

    fn register_color_format(&mut self, kind: ColorFilterKind, rgb: Option<u32>) -> Result<u32> {
        let color = match rgb {
            Some(rgb) if rgb <= 0xFF_FF_FF => Color::Rgb(format!("#{rgb:06X}")),
            Some(_) => return Err("Cor RGB inválida.".into()),
            None => Color::None,
        };
        let differential = match kind {
            ColorFilterKind::Fill => Dxf {
                fill: Some(Fill { color }),
                ..Dxf::default()
            },
            ColorFilterKind::Font => Dxf {
                font: Some(DxfFont {
                    color,
                    ..DxfFont::default()
                }),
                ..Dxf::default()
            },
        };
        let formats = &mut self.workbook.styles.dxfs;
        let initial_count = formats.len();
        let index = formats
            .iter()
            .position(|format| format == &differential)
            .unwrap_or(initial_count);
        let id = u32::try_from(index).map_err(|_| "Muitos estilos no arquivo.")?;
        if index == initial_count {
            formats.push(differential);
        }
        Ok(id)
    }

    pub fn edit_clear_filter(&mut self, sheet: u32) -> Result<FilterUpdate> {
        self.track_filter_change(sheet, |book| {
            book.clear_saved_view(sheet);
            Ok(None)
        })
    }

    pub fn edit_clear_filter_at(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<FilterUpdate> {
        let Some((table, _)) = self.active_filter_at(sheet, row, column) else {
            return Ok((None, None));
        };
        let table = table.map(str::to_owned);
        self.track_filter_change(sheet, |book| {
            book.clear_filter_area(sheet, table.as_deref());
            Ok(None)
        })
    }

    pub fn edit_clear_sheet_filters(&mut self, sheet: u32) -> Result<Option<FilterEdit>> {
        let areas: Vec<_> = self
            .active_filters(sheet)
            .map(|(table, _)| table.map(str::to_owned))
            .collect();
        if areas.is_empty() {
            return Ok(None);
        }
        let (_, edit) = self.track_filter_change(sheet, |book| {
            book.clear_filters_in_areas(sheet, areas.iter().map(Option::as_deref));
            Ok(None)
        })?;
        Ok(edit)
    }

    fn track_filter_change(
        &mut self,
        sheet: u32,
        apply: impl FnOnce(&mut Self) -> Result<Option<(Filter, Vec<i32>)>>,
    ) -> Result<FilterUpdate> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut edit = FilterEdit {
            sheet,
            sheet_filter: self.saved_filters.get(&sheet).cloned(),
            table_filters: self
                .workbook
                .tables
                .values()
                .filter(|table| table.sheet_name == worksheet.name)
                .filter_map(|table| {
                    self.table_parts
                        .get(&table.name)
                        .map(|part| (table.name.clone(), part.filter.clone()))
                })
                .collect(),
            visibility: RowVisibilityEdit::capture(sheet, &worksheet.rows),
        };
        let result = apply(self)?;
        let rows = &self.workbook.worksheets[sheet as usize].rows;
        edit.visibility.capture_added(rows);
        let changed = self.saved_filters.get(&sheet) != edit.sheet_filter.as_ref()
            || edit
                .table_filters
                .iter()
                .any(|(name, filter)| &self.table_parts[name].filter != filter)
            || edit.visibility.changed(rows);
        Ok((result, changed.then_some(edit)))
    }

    fn sync_worksheet_filters(&mut self) {
        self.model
            .set_worksheet_filter_intervals(worksheet_filter_intervals(&self.saved_filters));
    }

    fn recalculate_filter_dependents(&mut self, sheet: u32) {
        self.sync_worksheet_filters();
        let worksheet = &self.model.workbook.worksheets[sheet as usize];
        for table in self
            .model
            .workbook
            .tables
            .values_mut()
            .filter(|table| table.sheet_name == worksheet.name)
        {
            if let Some(part) = self.table_parts.get(&table.name) {
                table.has_filters = part
                    .filter
                    .as_ref()
                    .is_some_and(|filter| filter.column.is_some());
            }
        }
        if self
            .workbook
            .worksheets
            .iter()
            .any(|sheet| !sheet.shared_formulas.is_empty())
        {
            if self.formula_values_current {
                self.model.evaluate_after_row_visibility_change(sheet);
            } else {
                if std::env::var_os("RUSTCEL_TRACE_CALC").is_some() {
                    eprintln!("cached calculation: results invalidated before filter");
                }
                self.evaluate();
            }
        }
    }

    fn clear_filter_area(&mut self, sheet: u32, table: Option<&str>) -> bool {
        self.clear_filters_in_areas(sheet, std::iter::once(table))
    }

    fn clear_filters_in_areas<'a>(
        &mut self,
        sheet: u32,
        areas: impl IntoIterator<Item = Option<&'a str>>,
    ) -> bool {
        let mut affected = Vec::new();
        for table in areas {
            let filter = match table {
                Some(name) => self
                    .table_parts
                    .get_mut(name)
                    .and_then(|part| part.filter.as_mut()),
                None => self.saved_filters.get_mut(&sheet),
            };
            if let Some(filter) = filter.filter(|filter| filter.column.is_some()) {
                affected.push((filter.top + 1, filter.bottom));
                filter.reset(0);
            }
        }
        if affected.is_empty() {
            return false;
        }

        // Prefix maxima cover overlaps and nested intervals with one scan of the row metadata.
        affected.sort_unstable();
        let mut last_row = 0;
        for (_, end) in &mut affected {
            last_row = (*end).max(last_row);
            *end = last_row;
        }
        for row in &mut self.model.workbook.worksheets[sheet as usize].rows {
            let after = affected.partition_point(|(start, _)| *start <= row.r);
            if after != 0 && row.r <= affected[after - 1].1 {
                row.hidden = false;
            }
        }
        self.recalculate_filter_dependents(sheet);
        true
    }
}

fn set_hidden_rows(rows: &mut Vec<Row>, first: i32, mut hidden: Vec<bool>) {
    for row in rows.iter_mut() {
        if let Some(flag) = hidden.get_mut((row.r - first) as usize) {
            row.hidden = std::mem::take(flag);
        }
    }
    rows.extend(
        hidden
            .into_iter()
            .enumerate()
            .filter_map(|(offset, hidden)| hidden.then(|| hidden_row(first + offset as i32))),
    );
}

fn hidden_row(row: i32) -> Row {
    Row {
        r: row,
        height: 16.0, // IronCalc's default row height in points.
        custom_format: false,
        custom_height: false,
        s: 0,
        hidden: true,
    }
}

fn locale() -> &'static str {
    ["pt-BR", "pt_BR", "pt", "en"]
        .into_iter()
        .find(|id| ironcalc::base::locale::get_locale(id).is_ok())
        .unwrap()
}

fn worksheet_filter_intervals(
    filters: &HashMap<u32, SavedFilter>,
) -> impl Iterator<Item = (u32, (i32, i32))> + '_ {
    filters.iter().filter_map(|(&sheet, filter)| {
        filter
            .column
            .map(|_| (sheet, (filter.top + 1, filter.bottom)))
    })
}

fn language() -> &'static str {
    ["pt", "pt-BR", "en"]
        .into_iter()
        .find(|id| ironcalc::base::language::get_language(id).is_ok())
        .unwrap()
}
pub fn blank() -> Book {
    let mut model = Model::new_empty(
        "Pasta de trabalho",
        locale(),
        "America/Sao_Paulo",
        language(),
    )
    .unwrap_or_else(|_| Model::new_empty("Pasta de trabalho", "en", "UTC", "en").unwrap());
    let name = model.workbook.worksheets[0].name.clone();
    model.rename_sheet(&name, "Planilha1").unwrap();
    Book {
        model,
        formula_values_current: true,
        calculate_on_save: true,
        saved_filters: HashMap::new(),
        saved_sorts: HashMap::new(),
        print_layouts: HashMap::new(),
        data_validations: HashMap::new(),
        scenarios: HashMap::new(),
        watched_cells: HashMap::new(),
        ignored_errors: HashMap::new(),
        table_parts: HashMap::new(),
        zoom_scales: HashMap::new(),
        sheet_positions: HashMap::new(),
        view_options: HashMap::new(),
        package_metadata: PackageMetadata::default(),
        active_tab: 0,
        tab_strip_view: TabStripView::default(),
    }
}

pub fn demo() -> Result<Book> {
    let mut model = blank();
    for (column, title) in ["ID", "Nome", "Data", "Valor", "Status"]
        .into_iter()
        .enumerate()
    {
        model.update_cell_with_text(0, 1, column as i32 + 1, title)?;
    }
    for id in 1..=240 {
        let row = id + 1;
        let person =
            ["Ana Costa", "Bruno Lima", "Clara Rocha", "Daniel Alves"][(id - 1) as usize % 4];
        model.update_cell_with_number(0, row, 1, id as f64)?;
        model.update_cell_with_text(0, row, 2, person)?;
        model.set_user_input(0, row, 3, format!("{:02}/11/2026", (id - 1) % 28 + 1))?;
        model.update_cell_with_number(0, row, 4, (id * 13 % 389) as f64 + 0.5)?;
        model.update_cell_with_text(0, row, 5, if id % 2 == 0 { "Manter" } else { "Excluir" })?;
    }
    Ok(model)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenProgress {
    pub percent: u8,
    pub stage: &'static str,
}

pub fn open(path: &Path) -> Result<(Book, Vec<String>)> {
    open_with_progress(path, |_| {})
}

pub fn open_with_progress(
    path: &Path,
    mut on_progress: impl FnMut(OpenProgress),
) -> Result<(Book, Vec<String>)> {
    let mut report = |percent, stage| on_progress(OpenProgress { percent, stage });
    report(0, "Preparando o arquivo");
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
    {
        return Err("Escolha um arquivo .xlsx.".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    report(4, "Lendo a estrutura do XLSX");
    // A shared compressed snapshot lets worksheet readers seek independently.
    // Very large containers keep the streaming path to bound memory use.
    let mut snapshot = None;
    if let Ok(metadata) = file.metadata()
        && (32 * 1024 * 1024..=512 * 1024 * 1024).contains(&metadata.len())
        && std::thread::available_parallelism().is_ok_and(|workers| workers.get() > 1)
    {
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        (&file).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        snapshot = Some(bytes);
    }
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or("Caminho inválido")?
        .to_owned();
    let mut last = 4;
    let read_progress = |read: u64, total: u64| {
        let percent = 5 + (read.saturating_mul(85) / total.max(1)).min(85) as u8;
        if percent > last {
            last = percent;
            report(percent, "Lendo os dados das planilhas");
        }
    };
    let time_zone = "America/Sao_Paulo";
    let ((mut workbook, _, cache_complete), mut parts) = if let Some(snapshot) = &snapshot {
        let cache = open_cache::OpenCache::for_snapshot(snapshot);
        let cached = cache.as_ref().and_then(open_cache::OpenCache::load);
        let needs_cache = cached.is_none();
        let imported = if let Some(mut imported) = cached {
            report(90, "Restaurando a cópia local");
            imported.0.name = name;
            imported
        } else {
            import::load_workbook_snapshot_with_sheet_progress(
                snapshot,
                name,
                locale(),
                time_zone,
                read_progress,
            )
            .map_err(|e| e.to_string())?
        };
        report(91, "Restaurando estrutura e filtros");
        let mut archive = zip::ZipArchive::new(Cursor::new(snapshot)).map_err(|e| e.to_string())?;
        let parts = xlsx_filter::inspect(&mut archive, &imported.1)?;
        if needs_cache && let Some(cache) = cache {
            cache.store_in_background(&imported.0, &imported.1, imported.2);
        }
        (imported, parts)
    } else {
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let imported = import::load_workbook_with_sheet_progress(
            &mut archive,
            name,
            locale(),
            time_zone,
            read_progress,
        )
        .map_err(|e| e.to_string())?;
        report(91, "Restaurando estrutura e filtros");
        let parts = xlsx_filter::inspect(&mut archive, &imported.1)?;
        (imported, parts)
    };
    drop(snapshot);
    if workbook.worksheets.is_empty() {
        return Err("Arquivo sem planilhas.".into());
    }
    advanced_filter::restore_advanced_filters(&workbook, &mut parts.sheets)?;
    let worksheets = &workbook.worksheets;
    workbook.defined_names.retain(|definition| {
        let filter_database = definition
            .name
            .eq_ignore_ascii_case("_xlnm._FilterDatabase");
        let advanced_marker = [xlsx_filter::ADVANCED_CRITERIA, xlsx_filter::ADVANCED_UNIQUE]
            .into_iter()
            .any(|name| name.eq_ignore_ascii_case(&definition.name));
        if !filter_database && !advanced_marker && !is_print_name(&definition.name) {
            return true;
        }
        let Some((sheet, _)) = worksheets
            .iter()
            .enumerate()
            .find(|(_, worksheet)| Some(worksheet.sheet_id) == definition.sheet_id)
        else {
            return true;
        };
        if filter_database {
            return !parts.sheets.contains_key(&(sheet as u32));
        }
        if advanced_marker {
            return parts
                .sheets
                .get(&(sheet as u32))
                .is_none_or(|filter| filter.advanced.is_none());
        }
        !parts
            .print_layouts
            .get(&(sheet as u32))
            .is_some_and(|layout| layout.ranges.has(&definition.name))
    });
    report(94, "Preparando o motor de fórmulas");
    let use_formula_cache = cache_complete
        && parts.use_formula_cache
        && workbook
            .metadata
            .application
            .eq_ignore_ascii_case("Microsoft Excel");
    let mut model = Model::from_workbook_preserving_values(workbook, language())?;
    let preserve_manually = parts.calculation_mode == CalculationMode::Manual;
    model.restore_calculation_state(
        parts.calculation_mode,
        parts
            .calculation_pending
            .unwrap_or(!cache_complete && preserve_manually),
    );
    model.set_worksheet_filter_intervals(parts.sheets.iter().filter_map(|(&sheet, filter)| {
        filter
            .column
            .map(|_| (sheet, (filter.top + 1, filter.bottom)))
    }));
    for (&sheet, &(rows, columns)) in &parts.frozen_panes {
        model.set_frozen_rows(sheet, rows)?;
        model.set_frozen_columns(sheet, columns)?;
    }
    for table in model.workbook.tables.values() {
        if !parts.tables.contains_key(&table.name) {
            parts
                .limitations
                .push(format!("Tabela {} sem metadados de gravação", table.name));
        }
    }
    if use_formula_cache || preserve_manually {
        report(97, "Restaurando resultados gravados");
        model.evaluate_conditional_formatting();
    } else {
        report(97, "Calculando as fórmulas");
        model.evaluate();
        if parts.calculation_mode == CalculationMode::Partial
            && parts.calculation_pending == Some(false)
        {
            model.restore_calculation_state(CalculationMode::Partial, false);
        }
    }
    report(99, "Preparando a planilha para edição");
    let today = Local::now().date_naive();
    for (&sheet, filter) in &mut parts.sheets {
        if let Some(criteria) = &mut filter.criteria {
            complete_dynamic_bounds(
                &model,
                sheet,
                filter.top + 1..=filter.bottom,
                criteria,
                today,
            );
        }
    }
    for (name, part) in &mut parts.tables {
        if let Some(filter) = &mut part.filter
            && let Some(criteria) = &mut filter.criteria
            && let Some(table) = model.workbook.tables.get(name)
            && let Some(sheet) = model
                .workbook
                .worksheets
                .iter()
                .position(|sheet| sheet.name == table.sheet_name)
        {
            complete_dynamic_bounds(
                &model,
                sheet as u32,
                filter.top + 1..=filter.bottom,
                criteria,
                today,
            );
        }
    }
    if parts
        .data_validations
        .values()
        .any(DataValidations::has_formulas)
    {
        let mut parser = new_parser_english(
            model.workbook.get_worksheet_names(),
            model.workbook.get_defined_names_with_scope(),
            model.workbook.tables.clone(),
        );
        for (&index, rules) in &mut parts.data_validations {
            let sheet = model.workbook.worksheet(index)?;
            if let Err(error) = rules.compile(&sheet.name, &mut parser) {
                parts.limitations.push(format!("{} ({error})", sheet.name));
            }
        }
    }
    let active_tab = parts
        .active_tab
        .filter(|&sheet| {
            model
                .workbook
                .worksheet(sheet)
                .is_ok_and(|sheet| sheet.state == ironcalc::base::types::SheetState::Visible)
        })
        .unwrap_or_else(|| tabs::first_visible_tab(&model));
    let tab_strip_view = TabStripView {
        ratio: parts.tab_ratio.unwrap_or(DEFAULT_TAB_STRIP_RATIO),
        first_sheet_id: parts.first_sheet.and_then(|index| {
            model.workbook.worksheet(index).ok().and_then(|sheet| {
                (sheet.state == ironcalc::base::types::SheetState::Visible)
                    .then_some(sheet.sheet_id)
            })
        }),
    };
    let mut book = Book {
        formula_values_current: !model.calculation_pending(),
        model,
        calculate_on_save: parts.calculate_on_save.unwrap_or(true),
        saved_filters: parts.sheets,
        saved_sorts: parts.sorts,
        print_layouts: parts.print_layouts,
        data_validations: parts.data_validations,
        scenarios: parts.scenarios,
        watched_cells: parts.watches,
        ignored_errors: parts.ignored_errors,
        table_parts: parts.tables,
        zoom_scales: parts.zoom_scales,
        sheet_positions: parts.sheet_positions,
        view_options: parts.view_options,
        package_metadata: parts.package_metadata,
        active_tab,
        tab_strip_view,
    };
    book.restore_outline_filter_rows();
    book.model.prepare_scalar_formula_positions();
    report(100, "Planilha aberta");
    Ok((book, parts.limitations))
}

fn complete_dynamic_bounds(
    model: &Model,
    sheet: u32,
    rows: std::ops::RangeInclusive<i32>,
    criteria: &mut FilterCriteria,
    today: NaiveDate,
) {
    for (&column, criterion) in criteria {
        let Criterion::Dynamic(preset, bounds @ None) = criterion else {
            continue;
        };
        *bounds = if preset.is_average() {
            column_average(model, sheet, rows.clone(), column).map(DynamicBounds::Average)
        } else {
            preset.date_bounds(today)
        };
    }
}

fn column_average(
    model: &Model,
    sheet: u32,
    rows: std::ops::RangeInclusive<i32>,
    column: i32,
) -> Option<f64> {
    let values = || {
        rows.clone().filter_map(
            |row| match model.get_cell_value_by_index(sheet, row, column) {
                Ok(CellValue::Number(value)) if value.is_finite() => Some(value),
                _ => None,
            },
        )
    };
    let (mut sum, mut scale, mut count) = (0., 0_f64, 0u32);
    for value in values() {
        sum += value;
        scale = scale.max(value.abs());
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let count = f64::from(count);
    let mean = if sum.is_finite() {
        sum / count
    } else {
        (values().map(|value| value / scale).sum::<f64>() / count) * scale
    };
    mean.is_finite().then_some(mean)
}

fn filter_rgb(color: &Color, theme: &Theme) -> Option<u32> {
    let resolved;
    let value = match color {
        Color::None => return None,
        Color::Rgb(value) => value.as_str(),
        Color::Theme(index, tint) => {
            resolved = theme.resolve(*index, *tint);
            resolved.as_str()
        }
    };
    u32::from_str_radix(value.strip_prefix('#')?, 16).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveProgress {
    Preparing,
    Recalculating,
    Writing { completed: usize, total: usize },
    Persisting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRevision {
    length: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

impl FileRevision {
    fn from_metadata(metadata: &fs::Metadata) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "O destino não é um arquivo comum.",
            ));
        }
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
            created: metadata.created().ok(),
        })
    }

    pub fn read(path: &Path) -> io::Result<Self> {
        Self::from_metadata(&fs::symlink_metadata(path)?)
    }

    fn verify(self, path: &Path) -> Result<()> {
        if Self::read(path).ok() == Some(self) {
            Ok(())
        } else {
            Err("O XLSX mudou ou deixou de estar disponível. Use Salvar como (F12) para gravar uma cópia.".into())
        }
    }
}

fn lock_workbook_replacement(path: &Path) -> io::Result<File> {
    let mut key = DefaultHasher::new();
    fs::canonicalize(path)?.hash(&mut key);
    let lock_path = std::env::temp_dir().join(format!("rustcel-save-{:016x}.lock", key.finish()));
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock.lock()?;
    Ok(lock)
}

pub fn save(book: &Book, path: &Path) -> Result<()> {
    save_with_progress(book, path, |_| {})
}

pub fn save_with_progress(
    book: &Book,
    path: &Path,
    on_progress: impl FnMut(SaveProgress),
) -> Result<()> {
    save_with_revision(book, path, None, on_progress).map(|_| ())
}

pub fn save_with_revision(
    book: &Book,
    path: &Path,
    expected: Option<FileRevision>,
    mut on_progress: impl FnMut(SaveProgress),
) -> Result<Option<FileRevision>> {
    on_progress(SaveProgress::Preparing);
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
    {
        return Err("O destino deve terminar em .xlsx.".into());
    }
    if let Some(revision) = expected {
        revision.verify(path)?;
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let active_tab = book.active_tab();
    let first_visible_tab = tabs::first_visible_tab(book);
    let tab_view = book.tab_strip_view();
    let first_sheet = tab_view.first_sheet_id.and_then(|id| {
        book.workbook
            .worksheets
            .iter()
            .position(|sheet| {
                sheet.sheet_id == id && sheet.state == ironcalc::base::types::SheetState::Visible
            })
            .map(|index| index as u32)
            .filter(|&index| index != first_visible_tab || active_tab != first_visible_tab)
    });
    let total = book.workbook.worksheets.len();
    let mut completed = 0;
    on_progress(SaveProgress::Writing { completed, total });
    let sheet_written = || {
        completed += 1;
        on_progress(SaveProgress::Writing { completed, total });
    };
    let file = if book.saved_filters.is_empty()
        && book.saved_sorts.is_empty()
        && book.print_layouts.is_empty()
        && book.data_validations.is_empty()
        && book.scenarios.values().all(|set| set.entries.is_empty())
        && book.watched_cells.is_empty()
        && book.ignored_errors.is_empty()
        && book.zoom_scales.is_empty()
        && book.sheet_positions.is_empty()
        && book.view_options.is_empty()
        && book.package_metadata.is_empty()
        && book.calculation_mode() == CalculationMode::Automatic
        && book.calculate_on_save
        && book.workbook.tables.is_empty()
        && active_tab == first_visible_tab
        && tab_view.ratio == DEFAULT_TAB_STRIP_RATIO
        && first_sheet.is_none()
    {
        export::save_xlsx_with_sheet_progress(
            book,
            temp.reopen().map_err(|e| e.to_string())?,
            sheet_written,
        )
        .map_err(|e| e.to_string())?
    } else {
        xlsx_filter::write_workbook_with_parts(
            book,
            temp.reopen().map_err(|e| e.to_string())?,
            &book.saved_filters,
            &book.saved_sorts,
            &book.print_layouts,
            &book.data_validations,
            (&book.scenarios, &book.watched_cells, &book.ignored_errors),
            (&book.zoom_scales, &book.sheet_positions),
            &book.view_options,
            &book.table_parts,
            &book.workbook.tables,
            &book.workbook.worksheets,
            &book.visible_table_totals()?,
            (first_visible_tab, active_tab),
            (tab_view.ratio, first_sheet),
            (&book.package_metadata, book.calculate_on_save),
            sheet_written,
        )?
    };
    on_progress(SaveProgress::Persisting);
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let _locked = if let Some(revision) = expected {
        // Serialize direct replacements of the same file without holding the
        // destination handle open during the Windows rename.
        let in_use =
            "O XLSX está em uso ou protegido. Use Salvar como (F12) para gravar uma cópia.";
        let lock = lock_workbook_replacement(path).map_err(|_| in_use.to_owned())?;
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|_| in_use.to_owned())?;
        revision.verify(path)?;
        Some(lock)
    } else {
        None
    };
    let saved = temp.persist(path).map_err(|error| {
        if expected.is_some() {
            format!("Não foi possível substituir o XLSX. Use Salvar como (F12) para gravar uma cópia. {error}")
        } else {
            error.to_string()
        }
    })?;
    Ok(saved
        .metadata()
        .ok()
        .and_then(|metadata| FileRevision::from_metadata(&metadata).ok()))
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Sheet,
    Table,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct Filter {
    pub sheet: u32,
    pub column: i32,
    pub value: String,
    pub first: i32,
    pub last: i32,
}

impl Filter {
    fn matches_saved(&self, saved: &SavedFilter) -> bool {
        self.first == saved.top + 1
            && self.last == saved.bottom
            && (saved.left..=saved.right).contains(&self.column)
    }

    pub fn visible(&self, book: &Book) -> Vec<i32> {
        let sheet = &book.workbook.worksheets[self.sheet as usize];
        let hidden = sheet
            .rows
            .iter()
            .filter(|r| r.hidden)
            .map(|r| r.r)
            .collect::<std::collections::HashSet<_>>();
        let value = self.value.to_lowercase();
        (self.first..=self.last)
            .filter(|row| {
                !hidden.contains(row)
                    && book
                        .get_formatted_cell_value(self.sheet, *row, self.column)
                        .is_ok_and(|v| v.to_lowercase() == value)
            })
            .collect()
    }
}

/// Indices of visible rows in an inclusive interval of physical row numbers.
/// The visible row numbers come in ascending order.
pub fn visible_row_span(rows: &[i32], first: i32, last: i32) -> std::ops::Range<usize> {
    rows.partition_point(|&row| row < first)..rows.partition_point(|&row| row <= last)
}

pub struct RowEdit {
    sheet: usize,
    frozen_rows: i32,
    data: RowDataEdit,
    rows: Vec<Row>,
    tables: Vec<TableEdit>,
    saved_filter: Option<Option<SavedFilter>>,
    saved_sort: Option<SavedSort>,
    clear_sheet_sort: bool,
    cell_ranges: CellRangeEdit,
    formulas: FormulaEdits,
    applied: bool,
}

enum RowDataEdit {
    Snapshot(SheetData),
    WholeRows(WholeRowsEdit),
    TableBand(TableBandEdit),
    InsertedRows(sheet_rows::InsertedRowsEdit),
    SummaryRows(subtotals::SummaryRowsEdit),
}

struct WholeRowsEdit {
    removed: Vec<i32>,
    backup: DetachedRows,
    moved: Vec<(i32, i32)>,
    compacted_formulas: Option<CompactedFormulaSpans>,
}

impl WholeRowsEdit {
    fn new(data: &SheetData, removed: &[bool], offsets: &[i32], count: i32) -> Self {
        let mut deleted = Vec::with_capacity(count as usize);
        let mut moved = Vec::new();
        for row in data.row_indices() {
            if removed.get(row as usize).copied().unwrap_or(false) {
                deleted.push(row);
            } else {
                let offset = offsets.get(row as usize).copied().unwrap_or(count);
                if offset != 0 {
                    moved.push((row, row - offset));
                }
            }
        }
        Self {
            removed: deleted,
            backup: DetachedRows::default(),
            moved,
            compacted_formulas: (count >= 4096)
                .then(|| data.compacted_formula_spans(offsets))
                .flatten(),
        }
    }

    fn swap(&mut self, data: &mut SheetData, undo: bool) {
        if undo {
            // Shift rows down from the bottom to keep each source intact until it is moved.
            for &(original, compacted) in self.moved.iter().rev() {
                data.move_row(compacted, original);
            }
            data.restore_rows(&mut self.backup);
        } else {
            data.detach_rows(&self.removed, &mut self.backup);
            // Moving upward in ascending order only writes to vacant rows.
            data.move_rows_up(&self.moved);
            if let Some(spans) = self.compacted_formulas.take() {
                data.restore_compacted_formula_spans(spans);
            }
        }
    }
}

struct TableBandEdit {
    columns: (i32, i32),
    removed: Vec<i32>,
    moved: Vec<(i32, i32)>,
    originally_empty: Vec<i32>,
    backup: DetachedRows,
}

impl TableBandEdit {
    fn new(data: &SheetData, columns: (i32, i32), transform: &GridTransform<'_>) -> Self {
        let mut edit = Self {
            columns,
            removed: Vec::new(),
            moved: Vec::new(),
            originally_empty: Vec::new(),
            backup: DetachedRows::default(),
        };
        for row in data.row_indices_in_band(columns.0, columns.1) {
            match transform.map_index(row) {
                None => edit.removed.push(row),
                Some(target) if target != row => {
                    if data.has_empty_row(target) {
                        edit.originally_empty.push(target);
                    }
                    edit.moved.push((row, target));
                }
                Some(_) => {}
            }
        }
        edit
    }

    fn swap(&mut self, data: &mut SheetData, undo: bool) {
        if undo {
            // Restore lower rows first, so a restored band cannot overwrite a band still to move.
            for &(original, compacted) in self.moved.iter().rev() {
                data.move_row_band(compacted, original, self.columns);
            }
            data.restore_row_bands(&mut self.backup);
            for &row in &self.originally_empty {
                data.set_row(row, []);
            }
        } else {
            data.detach_row_bands(&self.removed, self.columns, &mut self.backup);
            for &(original, compacted) in &self.moved {
                data.move_row_band(original, compacted, self.columns);
            }
        }
    }
}

struct TableEdit {
    name: String,
    reference: String,
    filter: Option<SavedFilter>,
    sort: Option<SavedSort>,
    empty: bool,
    alternate_xml: Option<String>,
}

impl RowEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        self.swap_rows(book, undo);
        book.sync_worksheet_filters();
        if let Err(err) = self.formulas.apply(&mut book.model, undo) {
            self.formulas.restore_after_failed_edit(&mut book.model);
            self.swap_rows(book, !undo);
            book.sync_worksheet_filters();
            book.evaluate();
            return Err(err);
        }
        self.applied = !undo;
        Ok(())
    }

    fn swap_rows(&mut self, book: &mut Book, undo: bool) {
        book.swap_cell_ranges(self.sheet as u32, &mut self.cell_ranges);
        let sheet = &mut book.model.workbook.worksheets[self.sheet];
        std::mem::swap(&mut sheet.frozen_rows, &mut self.frozen_rows);
        match &mut self.data {
            RowDataEdit::Snapshot(data) => std::mem::swap(&mut sheet.sheet_data, data),
            RowDataEdit::WholeRows(edit) => edit.swap(&mut sheet.sheet_data, undo),
            RowDataEdit::TableBand(edit) => edit.swap(&mut sheet.sheet_data, undo),
            RowDataEdit::InsertedRows(edit) => edit.swap(&mut sheet.sheet_data, undo),
            RowDataEdit::SummaryRows(edit) => edit.swap(&mut sheet.sheet_data, undo),
        }
        std::mem::swap(&mut sheet.rows, &mut self.rows);
        for table in &mut self.tables {
            std::mem::swap(
                &mut book.workbook.tables.get_mut(&table.name).unwrap().reference,
                &mut table.reference,
            );
            if let Some(part) = book.table_parts.get_mut(&table.name) {
                std::mem::swap(&mut part.filter, &mut table.filter);
                std::mem::swap(&mut part.sort, &mut table.sort);
                std::mem::swap(&mut part.empty, &mut table.empty);
                if let Some(alternate_xml) = &mut table.alternate_xml {
                    part.swap_column_formulas(alternate_xml);
                }
            }
        }
        if let Some(saved) = &mut self.saved_filter {
            let previous = book.saved_filters.remove(&(self.sheet as u32));
            if let Some(filter) = std::mem::replace(saved, previous) {
                book.saved_filters.insert(self.sheet as u32, filter);
            }
        }
        if self.clear_sheet_sort {
            let previous = book.saved_sorts.remove(&(self.sheet as u32));
            if let Some(sort) = std::mem::replace(&mut self.saved_sort, previous) {
                book.saved_sorts.insert(self.sheet as u32, sort);
            }
        }
    }
}

fn address(s: &str) -> Option<(i32, i32)> {
    let split = s.find(|c: char| c.is_ascii_digit())?;
    let (letters, number) = s.split_at(split);
    let col = letters
        .bytes()
        .filter(|c| *c != b'$')
        .try_fold(0_i32, |acc, c| {
            let c = c.to_ascii_uppercase();
            if c.is_ascii_uppercase() {
                acc.checked_mul(26)?.checked_add(i32::from(c - b'A' + 1))
            } else {
                None
            }
        })?;
    Some((number.parse().ok()?, col))
}

pub struct TableLimits {
    pub(crate) name: String,
    pub(crate) area: GridRange,
    pub(crate) body_bottom: i32,
}

impl TableLimits {
    pub fn data_area(&self) -> GridRange {
        GridRange {
            top: self.area.top + 1,
            bottom: self.body_bottom,
            ..self.area
        }
    }
}

pub fn table_limits(book: &Book, sheet: u32, row: i32, col: i32) -> Option<TableLimits> {
    let sheet = book.workbook.worksheets.get(sheet as usize)?;
    book.workbook.tables.iter().find_map(|(name, t)| {
        if t.sheet_name != sheet.name || t.totals_row_count > 1 || t.header_row_count != 1 {
            return None;
        }
        let (first, last) = t.reference.split_once(':')?;
        let (top, left) = address(first)?;
        let (bottom, right) = address(last)?;
        ((top..=bottom).contains(&row) && (left..=right).contains(&col)).then(|| TableLimits {
            name: name.clone(),
            area: GridRange {
                top,
                bottom,
                left,
                right,
            },
            body_bottom: bottom - t.totals_row_count as i32,
        })
    })
}

pub fn deletion(book: &Book, filter: &Filter, selected: &[i32], scope: Scope) -> Result<RowEdit> {
    deletion_with_filter(book, filter, selected, scope, false)
}

pub struct DeletionImpact {
    pub displaced: Vec<DisplacedFilterArea>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DisplacedFilterArea {
    pub name: String,
    pub before: GridRange,
    pub after: GridRange,
}

impl DisplacedFilterArea {
    fn new(name: impl Into<String>, before: GridRange, shift: i32) -> Self {
        Self {
            name: name.into(),
            before,
            after: GridRange {
                top: before.top - shift,
                bottom: before.bottom - shift,
                ..before
            },
        }
    }
}

impl Book {
    /// Inspects how deleting the sorted, visible selection affects other filter areas.
    pub fn preview_visible_deletion(
        &self,
        filter: &Filter,
        selected: &[i32],
        scope: Scope,
    ) -> Result<DeletionImpact> {
        let first = *selected
            .first()
            .ok_or("Nenhuma linha visível para excluir.")?;
        debug_assert!(selected.windows(2).all(|rows| rows[0] < rows[1]));
        let sheet = self.workbook.worksheet(filter.sheet)?;
        let saved = self.saved_filters.get(&filter.sheet);
        let targets_range = saved.is_some_and(|saved| filter.matches_saved(saved));
        let table = (!targets_range)
            .then(|| table_limits(self, filter.sheet, filter.first - 1, filter.column))
            .flatten();
        let band = if scope == Scope::Table {
            let table = table
                .as_ref()
                .ok_or("A exclusão deve abranger a área filtrada.")?;
            check_shared_filter_rows(self, filter, &table.name)?;
            Some((table.area.left, table.area.right))
        } else {
            None
        };
        let placeholder = table.as_ref().and_then(|table| {
            (selected.len() as i32 == table.body_bottom - table.area.top).then_some(filter.first)
        });
        let offset_at = |row| selected.partition_point(|&deleted| deleted <= row) as i32;
        let mut displaced = Vec::new();
        if let Some(saved) = saved.filter(|_| !targets_range) {
            let shift = neighboring_filter_shift(saved, band, first, placeholder, offset_at)?;
            if shift != 0 {
                displaced.push(DisplacedFilterArea::new(
                    "AutoFiltro",
                    GridRange::between((saved.top, saved.left), (saved.bottom, saved.right)),
                    shift,
                ));
            }
        }
        for (name, part) in &self.table_parts {
            if table.as_ref().is_some_and(|table| &table.name == name) {
                continue;
            }
            let other = &self.workbook.tables[name];
            if other.sheet_name != sheet.name {
                continue;
            }
            let area = table::table_area(other).ok_or("Intervalo de tabela inválido.")?;
            let shift = neighboring_table_shift(name, area, band, part, placeholder, offset_at)?;
            if shift != 0 {
                displaced.push(DisplacedFilterArea::new(name, area, shift));
            }
        }
        displaced.sort_unstable_by_key(|area| (area.after.top, area.after.left));
        Ok(DeletionImpact { displaced })
    }
}

fn check_shared_filter_rows(book: &Book, filter: &Filter, table_name: &str) -> Result<()> {
    if let Some((name, _)) = book.active_filters(filter.sheet).find(|(name, saved)| {
        *name != Some(table_name) && saved.top < filter.last && saved.bottom >= filter.first
    }) {
        let name = name.unwrap_or("AutoFiltro");
        return Err(format!(
            "O filtro de {name} compartilha linhas com esta tabela."
        ));
    }
    Ok(())
}

pub fn deletion_with_filter(
    book: &Book,
    filter: &Filter,
    selected: &[i32],
    scope: Scope,
    keep_filter: bool,
) -> Result<RowEdit> {
    if selected.is_empty() {
        return Err("Nenhuma linha visível para excluir.".into());
    }
    if !(1..=LAST_ROW).contains(&filter.first) || !(filter.first..=LAST_ROW).contains(&filter.last)
    {
        return Err("A seleção ultrapassa os limites da planilha.".into());
    }
    let sheet = book.workbook.worksheet(filter.sheet)?;
    let sheet_filter = book.saved_filters.get(&filter.sheet);
    let targets_sheet_filter = sheet_filter.is_some_and(|saved| filter.matches_saved(saved));
    if !sheet.comments.is_empty() {
        return Err("A exclusão em lote ainda exige linhas sem comentários.".into());
    }
    let table = if targets_sheet_filter {
        None
    } else {
        table_limits(book, filter.sheet, filter.first - 1, filter.column)
    };
    if let Some(t) = &table {
        if filter.first != t.area.top + 1 || filter.last != t.body_bottom {
            return Err("O filtro deve abranger o corpo da tabela.".into());
        }
        if book.table_parts.get(&t.name).is_some_and(|part| part.empty) {
            return Err("A tabela está vazia.".into());
        }
    } else if scope == Scope::Table || (!targets_sheet_filter && sheet_filter.is_some()) {
        return Err("A exclusão deve abranger a área filtrada.".into());
    }
    let table_name = table.as_ref().map(|table| table.name.as_str());
    let active = book
        .active_filters(filter.sheet)
        .find(|(name, saved)| *name == table_name && filter.matches_saved(saved))
        .map(|(_, saved)| saved);
    if active.is_none() && book.active_filters(filter.sheet).next().is_some() {
        return Err("A seleção precisa estar dentro da área filtrada.".into());
    }
    if scope == Scope::Table {
        check_shared_filter_rows(book, filter, table_name.expect("table scope verified"))?;
    }
    let mut removed = vec![false; filter.last as usize + 1];
    let mut first_deleted = filter.last;
    for &row in selected {
        if !(filter.first..=filter.last).contains(&row) {
            return Err("Seleção fora do filtro.".into());
        }
        if keep_filter && sheet.outline.rows.hides(row) {
            return Err("A seleção inclui linhas ocultas.".into());
        }
        removed[row as usize] = true;
        first_deleted = first_deleted.min(row);
    }
    if keep_filter
        && sheet
            .rows
            .iter()
            .any(|row| row.hidden && removed.get(row.r as usize).copied().unwrap_or(false))
    {
        return Err("A seleção inclui linhas ocultas.".into());
    }
    let mut offsets = Vec::with_capacity(removed.len());
    let mut count = 0;
    for &flag in &removed {
        count += i32::from(flag);
        offsets.push(count);
    }
    let clears_table = table
        .as_ref()
        .is_some_and(|table| count == table.body_bottom - table.area.top);
    let table_columns = table
        .as_ref()
        .map(|table| (table.area.left, table.area.right));
    let table_band = table_columns.filter(|_| scope == Scope::Table);
    let deleted = DeletedRows::new(filter.sheet, &removed, &offsets, count);
    let deleted = if clears_table {
        deleted.keep_first_deleted_row(filter.first, table_columns.expect("table to clear"))
    } else {
        deleted
    };
    let transform = GridTransform::delete_rows(&deleted, table_band);
    let cell_ranges = book.remapped_cell_ranges(filter.sheet, &transform)?;
    let placeholder = clears_table.then_some(filter.first);
    let offset_at = |row: i32| offsets.get(row as usize).copied().unwrap_or(count);
    let saved_filter = match sheet_filter {
        Some(saved) if targets_sheet_filter => {
            let mut updated = saved.clone();
            resize_filter(&mut updated, count, keep_filter);
            if let Some(advanced) = updated.advanced.as_mut() {
                if keep_filter {
                    advanced.criteria = advanced
                        .criteria
                        .and_then(|area| transform.map_validation_area(area).into_iter().next());
                }
                if updated.bottom <= updated.top {
                    updated.reset(0);
                }
            }
            Some(updated)
        }
        Some(saved) => {
            let shift =
                neighboring_filter_shift(saved, table_band, first_deleted, placeholder, offset_at)?;
            if scope == Scope::Sheet || shift != 0 {
                let mut updated = saved.clone();
                updated.set_rows(saved.top - shift, saved.bottom - shift);
                Some(updated)
            } else {
                None
            }
        }
        _ => None,
    };
    let mut tables = neighboring_table_edits(
        book,
        filter.sheet,
        table.as_ref(),
        table_band,
        placeholder,
        offset_at,
        &transform,
    )?;
    let has_formulas = book
        .workbook
        .worksheets
        .iter()
        .any(|worksheet| !worksheet.shared_formulas.is_empty());
    let mut formulas = if has_formulas
        || !book.workbook.defined_names.is_empty()
        || book.has_conditional_rules()
    {
        FormulaEdits::prepare(book, &transform)?
    } else {
        FormulaEdits::default()
    };
    if book.formula_values_current
        && book.calculation_mode() == CalculationMode::Automatic
        && matches!(transform, GridTransform::Delete(_))
    {
        formulas.prepare_cached_row_updates(book, &deleted);
    }
    let alternate_xml = if let Some(table) = &table
        && let Some(part) = book.table_parts.get(&table.name)
    {
        // Excel keeps the template anchored at the first body row even when the
        // original contents of that first row are deleted.
        let first_deleted = (!clears_table && removed[filter.first as usize]).then(|| {
            deleted
                .clone()
                .keep_first_deleted_row(filter.first, (table.area.left, table.area.right))
        });
        let template_transform =
            GridTransform::delete_rows(first_deleted.as_ref().unwrap_or(&deleted), table_band);
        rewrite_table_templates(
            book,
            part,
            filter.sheet,
            table,
            &template_transform,
            &transform,
        )?
    } else {
        None
    };
    let whole_rows = !clears_table
        && (scope == Scope::Sheet
            || table_band.is_some_and(|(left, right)| {
                sheet
                    .sheet_data
                    .rows_fit_column_band(first_deleted, left, right)
            }));
    let data = if whole_rows {
        RowDataEdit::WholeRows(WholeRowsEdit::new(
            &sheet.sheet_data,
            &removed,
            &offsets,
            count,
        ))
    } else if !clears_table && let Some(columns) = table_band {
        RowDataEdit::TableBand(TableBandEdit::new(&sheet.sheet_data, columns, &transform))
    } else {
        let mut data = SheetData::new();
        for (row, col, cell) in sheet.sheet_data.cells() {
            if let Some((new_row, new_col)) = transform.map_cell(filter.sheet, row, col) {
                data.set_cell(new_row, new_col, cell.into_owned());
            } else if clears_table && row == filter.first && cell.get_style() != 0 {
                data.set_cell(
                    row,
                    col,
                    Cell::EmptyCell {
                        s: cell.get_style(),
                    },
                );
            }
        }
        RowDataEdit::Snapshot(data)
    };
    let clear_hidden = active
        .filter(|_| !keep_filter)
        .map(|active| active.top + 1..=active.bottom);
    let rows = if scope == Scope::Sheet {
        sheet
            .rows
            .iter()
            .filter_map(|row| {
                let mut adjusted = row.clone();
                adjusted.r = transform.map_index(row.r)?;
                adjusted.hidden &= !clear_hidden
                    .as_ref()
                    .is_some_and(|body| body.contains(&row.r));
                Some(adjusted)
            })
            .collect()
    } else {
        let mut rows = sheet.rows.clone();
        if let Some(active) = active {
            let body = active.top + 1..=active.bottom;
            if !keep_filter {
                for row in rows.iter_mut().filter(|row| body.contains(&row.r)) {
                    row.hidden = false;
                }
            } else {
                let first = *body.start();
                let mut hidden = vec![false; body.clone().count()];
                for row in sheet
                    .rows
                    .iter()
                    .filter(|row| row.hidden && body.contains(&row.r))
                {
                    if let Some(target) = transform.map_index(row.r) {
                        hidden[(target - first) as usize] = true;
                    }
                }
                set_hidden_rows(&mut rows, first, hidden);
            }
        }
        rows
    };
    if let Some(table) = table {
        let TableLimits {
            name,
            area:
                GridRange {
                    top,
                    bottom,
                    left,
                    right,
                },
            ..
        } = table;
        let removed = count - i32::from(clears_table);
        let part = book.table_parts.get(&name);
        let mut table_filter = part.and_then(|part| part.filter.clone());
        if let Some(filter) = &mut table_filter {
            resize_filter(filter, removed, keep_filter);
        }
        tables.push(TableEdit {
            name,
            reference: format!(
                "{}{top}:{}{}",
                number_to_column(left).unwrap(),
                number_to_column(right).unwrap(),
                bottom - removed
            ),
            filter: table_filter,
            sort: remap_sort(
                part.and_then(|part| part.sort.as_ref())
                    .filter(|_| keep_filter),
                &transform,
            )?,
            empty: clears_table,
            alternate_xml,
        });
    }
    let sort = book.saved_sorts.get(&filter.sheet);
    let moves_range_in_band = table_band.filter(|_| saved_filter.is_some());
    let saved_sort = if scope == Scope::Sheet {
        remap_sort(
            sort.filter(|_| keep_filter || (sheet_filter.is_some() && !targets_sheet_filter)),
            &transform,
        )?
    } else if let (Some((left, right)), Some(sort)) = (moves_range_in_band, sort) {
        sort.remap_rows_in_band(
            GridRange::between((first_deleted, left), (LAST_ROW, right)),
            |first, last| transform.map_physical_range(first, last),
        )?
    } else {
        None
    };
    Ok(RowEdit {
        saved_sort,
        frozen_rows: if scope == Scope::Sheet {
            let frozen = sheet.frozen_rows.max(0);
            frozen - offsets.get(frozen as usize).copied().unwrap_or(count)
        } else {
            sheet.frozen_rows
        },
        cell_ranges,
        clear_sheet_sort: scope == Scope::Sheet || moves_range_in_band.is_some(),
        sheet: filter.sheet as usize,
        data,
        rows,
        tables,
        saved_filter: saved_filter.map(Some),
        formulas,
        applied: false,
    })
}

fn remap_sort(
    sort: Option<&SavedSort>,
    transform: &GridTransform<'_>,
) -> Result<Option<SavedSort>> {
    if let Some(sort) = sort {
        sort.remap_rows(|first, last| transform.map_physical_range(first, last))
    } else {
        Ok(None)
    }
}

fn neighboring_filter_shift(
    saved: &SavedFilter,
    band: Option<(i32, i32)>,
    first_deleted: i32,
    placeholder: Option<i32>,
    offset_at: impl Fn(i32) -> i32,
) -> Result<i32> {
    if let Some((left, right)) = band {
        if saved.bottom < first_deleted || saved.left > right || saved.right < left {
            return Ok(0);
        }
        if saved.left < left || saved.right > right {
            return Err(
                "A exclusão deslocaria apenas parte das colunas do outro AutoFiltro.".into(),
            );
        }
        if saved.column.is_some() {
            return Err(
                "Limpe os critérios do outro AutoFiltro antes de deslocá-lo nas colunas da tabela."
                    .into(),
            );
        }
    }
    let before = offset_at(saved.top - 1);
    if before != offset_at(saved.bottom) {
        return Err("A exclusão atingiria parte do intervalo do outro AutoFiltro.".into());
    }
    Ok(before - i32::from(placeholder.is_some_and(|row| row < saved.top)))
}

fn neighboring_table_shift(
    name: &str,
    area: GridRange,
    band: Option<(i32, i32)>,
    part: &SavedTable,
    placeholder: Option<i32>,
    offset_at: impl Fn(i32) -> i32,
) -> Result<i32> {
    if band.is_some_and(|(left, right)| area.left > right || area.right < left) {
        return Ok(0);
    }
    let before = offset_at(area.top - 1);
    if before != offset_at(area.bottom)
        || (before != 0 && band.is_some_and(|(left, right)| area.left < left || area.right > right))
    {
        return Err(format!("A exclusão atingiria parte da tabela {name}."));
    }
    let shift = before - i32::from(placeholder.is_some_and(|row| row < area.top));
    if band.is_some()
        && shift != 0
        && part
            .filter
            .as_ref()
            .is_some_and(|filter| filter.column.is_some())
    {
        return Err(format!(
            "Limpe o filtro da tabela {name} antes de deslocá-la."
        ));
    }
    Ok(shift)
}

fn neighboring_table_edits(
    book: &Book,
    sheet: u32,
    target: Option<&TableLimits>,
    band: Option<(i32, i32)>,
    placeholder: Option<i32>,
    offset_at: impl Fn(i32) -> i32 + Copy,
    transform: &GridTransform<'_>,
) -> Result<Vec<TableEdit>> {
    let mut edits = Vec::new();
    for (name, part) in &book.table_parts {
        if target.is_some_and(|table| table.name == *name) {
            continue;
        }
        let model = &book.workbook.tables[name];
        let owner = book
            .workbook
            .worksheets
            .iter()
            .position(|tab| tab.name == model.sheet_name)
            .ok_or("Aba da tabela ausente.")? as u32;
        let area = table::table_area(model).ok_or("Intervalo de tabela inválido.")?;
        let limits = TableLimits {
            name: name.clone(),
            area,
            body_bottom: area.bottom - model.totals_row_count as i32,
        };
        let shift = if owner == sheet {
            neighboring_table_shift(name, area, band, part, placeholder, offset_at)?
        } else {
            0
        };
        let alternate_xml =
            rewrite_table_templates(book, part, owner, &limits, transform, transform)?;
        if shift == 0 && alternate_xml.is_none() {
            continue;
        }
        let mut filter = part.filter.clone();
        if shift != 0
            && let Some(filter) = &mut filter
        {
            filter.set_rows(filter.top - shift, filter.bottom - shift);
        }
        let sort = if shift == 0 {
            part.sort.clone()
        } else {
            remap_sort(part.sort.as_ref(), transform)?
        };
        let reference = if shift == 0 {
            model.reference.clone()
        } else {
            format!(
                "{}{}:{}{}",
                number_to_column(area.left).unwrap(),
                area.top - shift,
                number_to_column(area.right).unwrap(),
                area.bottom - shift,
            )
        };
        edits.push(TableEdit {
            name: name.clone(),
            reference,
            filter,
            sort,
            empty: part.empty,
            alternate_xml,
        });
    }
    Ok(edits)
}

fn resize_filter(filter: &mut SavedFilter, removed: i32, keep: bool) {
    if keep {
        filter.set_rows(filter.top, filter.bottom - removed);
    } else {
        filter.reset(removed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xlsx_saves_creator_with_xml_special_characters() {
        let mut book = blank();
        let creator = "Pesquisa & Desenvolvimento <Equipe> _x0041_";
        book.workbook.metadata.creator = creator.into();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadados.xlsx");
        save(&book, &path).unwrap();

        let (reopened, _) = open(&path).unwrap();
        assert_eq!(reopened.workbook.metadata.creator, creator);
    }

    #[test]
    fn table_autofilter_can_be_removed_restored_and_saved_without_criteria() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "ID\tEstado\n4\tSim\n8\tNão")
            .unwrap();
        let area = GridRange::between((1, 1), (3, 2));
        let cell = GridRange::between((2, 2), (2, 2));
        book.create_table(0, area, "Principal", true).unwrap();
        book.update_cell_with_formula(0, 5, 1, "=SUBTOTAL(9;A2:A3)".into())
            .unwrap();
        book.edit_filter_by_cell(0, 2, 2).unwrap();
        assert!(book.workbook.tables["Principal"].has_filters);
        assert_eq!(book.saved_view(0).unwrap().1, [2]);
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "4");

        let (enabled, mut history) = book.edit_toggle_auto_filter(0, cell).unwrap();
        assert!(!enabled);
        assert!(!book.table_outlines(0)[0].filter);
        assert!(!book.workbook.tables["Principal"].has_filters);
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "12");
        assert!(
            book.workbook.worksheets[0]
                .rows
                .iter()
                .all(|row| !row.hidden)
        );
        history.swap(&mut book);
        assert!(book.has_filter_arrow(0, 1, 1));
        assert!(book.workbook.tables["Principal"].has_filters);
        assert_eq!(book.saved_view(0).unwrap().1, [2]);
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "4");
        history.swap(&mut book);
        assert!(!book.has_filter_arrow(0, 1, 1));
        assert!(!book.workbook.tables["Principal"].has_filters);
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "12");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tabela.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert!(!reopened.has_filter_arrow(0, 1, 1));
        assert!(reopened.edit_toggle_auto_filter(0, cell).unwrap().0);
        save(&reopened, &path).unwrap();
        let (reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert!(reopened.has_filter_arrow(0, 1, 1));
        assert!(reopened.table_outlines(0)[0].filter);
        assert!(reopened.saved_view(0).is_none());
        assert!(!reopened.workbook.tables["Principal"].has_filters);
        assert_eq!(reopened.get_formatted_cell_value(0, 3, 1).unwrap(), "8");
    }

    #[test]
    fn range_autofilter_survives_save_without_criteria_and_removal_is_undoable() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "ID\tStatus\n1\tSim\n2\tNão\n3\tSim")
            .unwrap();
        book.paste_text(0, (8, 1), "ID\tVizinha\n5\tMostrar\n6\tOcultar")
            .unwrap();
        book.create_table(0, GridRange::between((8, 1), (10, 2)), "Vizinha", true)
            .unwrap();
        book.edit_filter_by_cell(0, 9, 2).unwrap();
        let cell = GridRange::between((2, 2), (2, 2));
        let expected = GridRange::between((1, 1), (4, 2));
        assert!(book.edit_toggle_range_auto_filter(0, cell).unwrap().0);
        assert_eq!(book.range_auto_filter(0), Some(expected));
        assert!(book.has_filter_arrow(0, 1, 2));
        assert!(!book.has_filter_arrow(0, 2, 2));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autofiltro.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(book.range_auto_filter(0), Some(expected));
        assert!(book.filter_at(0, 2, 2).is_none());

        book.edit_filter_by_cell(0, 2, 2).unwrap();
        assert_eq!(book.saved_view_at(0, 2, 2).unwrap().1, [2, 4]);
        let (enabled, mut undo) = book.edit_toggle_range_auto_filter(0, cell).unwrap();
        assert!(!enabled);
        assert!(book.range_auto_filter(0).is_none());
        let hidden = |book: &Book| {
            let mut rows: Vec<_> = book.workbook.worksheets[0]
                .rows
                .iter()
                .filter(|row| row.hidden)
                .map(|row| row.r)
                .collect();
            rows.sort_unstable();
            rows
        };
        assert_eq!(hidden(&book), [10]);
        undo.swap(&mut book);
        assert_eq!(book.range_auto_filter(0), Some(expected));
        assert_eq!(hidden(&book), [3, 10]);
        undo.swap(&mut book);
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(reopened.range_auto_filter(0), None);
        assert_eq!(reopened.saved_view_at(0, 9, 2).unwrap().1, [9]);
    }

    #[test]
    fn deleting_filtered_rows_updates_whole_columns_and_address_readers() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        book.paste_text(0, (4, 1), "Estado\tTotal\nNÃO\t12\nSIM\t20\nSIM\t6")
            .unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((4, 1), (7, 2)))
            .unwrap();
        for (column, formula) in [(4, "=SUM(B:B)"), (5, "=D1*2"), (6, "=ROW(B7)")] {
            book.update_cell_with_formula(0, 1, column, formula.into())
                .unwrap();
        }
        book.evaluate();
        let target = book.filter_target(0, 4, 1).unwrap();
        let (filter, visible) = book
            .edit_filter_values(target, vec!["NÃO".into()])
            .unwrap()
            .0
            .unwrap();
        let mut edit = deletion(&book, &filter, &visible, Scope::Sheet).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 4).unwrap(), "26");
        assert_eq!(book.get_formatted_cell_value(0, 1, 5).unwrap(), "52");
        assert_eq!(book.get_formatted_cell_value(0, 1, 6).unwrap(), "6");

        edit.swap(&mut book).unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 5).unwrap(), "76");
        assert_eq!(book.get_formatted_cell_value(0, 1, 6).unwrap(), "7");
        edit.swap(&mut book).unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 5).unwrap(), "52");
    }

    #[test]
    fn batched_filtered_subtotals_preserve_nested_subtotal_and_error_rules() {
        use ironcalc::base::cell::CellValue;
        let mut book = super::blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        book.add_sheet("Aux").unwrap();
        book.paste_text(1, (1, 1), "17").unwrap();
        let records = (0..5000)
            .map(|i| {
                if i % 2 == 0 {
                    "NÃO\t1\t2"
                } else {
                    "SIM\t1\t2"
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        book.paste_text(0, (3, 1), &format!("Grupo\tPrimeiro\tSegundo\n{records}"))
            .unwrap();
        book.update_cell_with_formula(0, 1, 2, "=SUBTOTAL(9,B4:B5003)".into())
            .unwrap();
        book.update_cell_with_formula(0, 1, 3, "=SUBTOTAL(9,C4:C5003)".into())
            .unwrap();
        book.update_cell_with_formula(0, 4, 3, "=SUBTOTAL(9,Aux!A1:A2)".into())
            .unwrap();
        book.update_cell_with_formula(0, 5, 2, "=1/0".into())
            .unwrap();
        book.evaluate();
        book.prepare_scalar_formula_positions();
        book.prepare_calculated_value_entry(0, 6, 3, "5".into())
            .unwrap();

        book.edit_toggle_range_auto_filter(0, GridRange::between((3, 1), (5003, 3)))
            .unwrap();
        let target = book.filter_target(0, 3, 1).unwrap();
        let (view, undo) = book.edit_filter_values(target, vec!["NÃO".into()]).unwrap();
        assert_eq!(view.unwrap().1.len(), 2500);
        let value =
            |book: &super::Book, column| book.get_cell_value_by_index(0, 1, column).unwrap();
        assert_eq!(value(&book, 2), CellValue::Number(2500.));
        assert_eq!(value(&book, 3), CellValue::Number(5001.));
        let mut undo = undo.unwrap();
        undo.swap(&mut book);
        assert_eq!(value(&book, 2), CellValue::String("#DIV/0!".into()));
        assert_eq!(value(&book, 3), CellValue::Number(10001.));
    }

    #[test]
    fn large_filtered_delete_updates_shifted_formula_dependencies() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        let mut data = String::from("Estado\tValor\tDobro");
        for row in 2..=6001 {
            let (state, value) = if row % 4 == 0 {
                ("SIM", 3)
            } else {
                ("NÃO", 1)
            };
            use std::fmt::Write as _;
            write!(data, "\n{state}\t{value}\t=B{row}*2").unwrap();
        }
        book.paste_text(0, (1, 1), &data).unwrap();
        book.update_cell_with_formula(0, 1, 4, "=SUM(C2:C6001)".into())
            .unwrap();
        book.evaluate();
        book.prepare_scalar_formula_positions();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (6001, 3)))
            .unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        let (filter, visible) = book
            .apply_filter_values(target, vec!["NÃO".into()])
            .unwrap()
            .unwrap();
        assert_eq!(visible.len(), 4_500);

        let mut edit = deletion(&book, &filter, &visible, Scope::Sheet).unwrap();
        let total = |book: &Book| book.get_cell_value_by_index(0, 1, 4).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(total(&book), CellValue::Number(9000.));
        edit.swap(&mut book).unwrap();
        assert_eq!(total(&book), CellValue::Number(18000.));
        edit.swap(&mut book).unwrap();
        book.prepare_calculated_value_entry(0, 1200, 2, "5".into())
            .unwrap();
        assert_eq!(total(&book), CellValue::Number(9004.));
    }

    #[test]
    fn filtering_updates_large_sumifs_with_aligned_criteria_rows() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        let mut data = String::from("Estado\tValores\n");
        for _ in 0..2_500 {
            data.push_str("NÃO\t1\nSIM\t2\n");
        }
        data.pop();
        book.paste_text(0, (1, 1), &data).unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (5_001, 2)))
            .unwrap();
        for (row, formula) in [
            (1, "=SUBTOTAL(9,B2:B5001)"),
            (2, "=SUMIFS(B2:B5001,A2:A5001,IF(D1=2500,\"SIM\",\"NÃO\"))"),
            (3, "=SUMIFS(B2:B5001,A2:A5001,IF(D1=2500,\"N?O\",\"SIM\"))"),
        ] {
            book.update_cell_with_formula(0, row, 4, formula.into())
                .unwrap();
        }
        book.evaluate();
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 4),
            Ok(CellValue::Number(2500.))
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 4),
            Ok(CellValue::Number(5000.))
        );

        let target = book.filter_target(0, 1, 1).unwrap();
        book.edit_filter_values(target, vec!["NÃO".into()]).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 4),
            Ok(CellValue::Number(5000.))
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 4),
            Ok(CellValue::Number(2500.))
        );
    }

    #[test]
    fn filtering_refreshes_subtotals_and_their_formula_readers() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        book.paste_text(0, (1, 1), "Estado\tTotal\nNÃO\t12\nSIM\t20\nNÃO\t6")
            .unwrap();
        let area = GridRange::between((1, 1), (4, 2));
        book.edit_toggle_range_auto_filter(0, area).unwrap();
        book.update_cell_with_formula(0, 1, 4, "=SUBTOTAL(9,B2:B4)".into())
            .unwrap();
        book.update_cell_with_formula(0, 2, 4, "=D1*2".into())
            .unwrap();
        book.update_cell_with_formula(0, 3, 4, "=D2+1".into())
            .unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(0, 3, 4).unwrap(), "77");

        let target = book.filter_target(0, 1, 1).unwrap();
        let mut edit = book
            .edit_filter_values(target, vec!["NÃO".into()])
            .unwrap()
            .1
            .unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 4).unwrap(), "18");
        assert_eq!(book.get_formatted_cell_value(0, 3, 4).unwrap(), "37");

        edit.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 3, 4).unwrap(), "77");
    }

    #[test]
    fn subtotal_recalculation_skips_nested_formulas_and_distinguishes_hidden_rows() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.set_locale("en").unwrap();
        book.paste_text(
            0,
            (1, 1),
            "Estado\tValor\nNÃO\t10\nSIM\t20\nNÃO\t=\"texto\"",
        )
        .unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (4, 2)))
            .unwrap();
        for (row, column, formula) in [
            (5, 2, "=SUBTOTAL(9,B2:B3)"),
            (6, 2, "=7"),
            (7, 2, "=B2+B3"),
            (1, 4, "=SUBTOTAL(9,B2:B7)"),
            (2, 4, "=SUBTOTAL(109,B2:B7)"),
            (3, 4, "=SUBTOTAL(2,B2:B7)"),
            (4, 4, "=SUBTOTAL(102,B2:B7)"),
            (5, 4, "=SUBTOTAL(3,B2:B7)"),
            (6, 4, "=SUBTOTAL(103,B2:B7)"),
        ] {
            book.update_cell_with_formula(0, row, column, formula.into())
                .unwrap();
        }
        book.set_row_hidden(0, 6, true).unwrap();
        book.evaluate();
        let values = |book: &Book| {
            (1..=6)
                .map(|row| book.get_cell_value_by_index(0, row, 4).unwrap())
                .collect::<Vec<_>>()
        };
        let numbers = |input: [f64; 6]| input.map(CellValue::Number);
        assert_eq!(values(&book), numbers([67., 60., 4., 3., 5., 4.]));

        let target = book.filter_target(0, 1, 1).unwrap();
        let mut edit = book
            .edit_filter_values(target, vec!["NÃO".into()])
            .unwrap()
            .1
            .unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 2),
            Ok(CellValue::Number(10.))
        );
        assert_eq!(values(&book), numbers([47., 40., 3., 2., 4., 3.]));
        edit.swap(&mut book);
        assert_eq!(values(&book), numbers([67., 60., 4., 3., 5., 4.]));
    }

    #[test]
    fn value_filter_reuses_shared_text_without_changing_labels_dates_or_reapply() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Estado\tGrupo\nNÃO\tAtual\nnão\tAtual\nNÃO\tAtual\nNAO\tAtual\nNão\tOutro\n\tAtual\n'01/01/2026\tAtual\n\tAtual",
        )
        .unwrap();
        let serial = 46_023.;
        let day = FilterDate::from_serial(serial).unwrap();
        book.update_cell_with_number(0, 9, 1, serial).unwrap();
        book.format_grid(
            0,
            GridRange::between((9, 1), (9, 1)),
            &FormatPatch {
                number: Some(NumberFormat {
                    preset: NumberPreset::DateTime,
                    decimals: 0,
                    grouping: false,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (9, 2)))
            .unwrap();
        let group = book.filter_target(0, 1, 2).unwrap();
        book.edit_filter_values(group, vec!["Atual".into()])
            .unwrap();

        let state = book.filter_target(0, 1, 1).unwrap();
        let (choices, _) = book.list_filter_choices(&state).unwrap();
        assert_eq!(
            choices
                .iter()
                .filter(|value| value.date.is_none())
                .map(|value| (value.label.as_str(), value.count))
                .collect::<Vec<_>>(),
            [("01/01/2026", 1), ("NAO", 1), ("NÃO", 3), ("", 1)],
        );
        assert_eq!(
            choices
                .iter()
                .filter_map(|value| Some((value.date?, value.count)))
                .collect::<Vec<_>>(),
            [(day, 1)],
        );
        let (view, _) = book
            .edit_filter_selection(
                state,
                FilterSelection {
                    values: vec!["não".into()],
                    dates: vec![DateGroup::Day(day)],
                },
            )
            .unwrap();
        assert_eq!(view.unwrap().1, [2, 3, 4, 9]);
        book.update_cell_with_text(0, 4, 1, "SIM").unwrap();
        assert_eq!(
            book.edit_reapply_filter(0, 1, 1).unwrap().0.unwrap().1,
            [2, 3, 9]
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filtro.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(reopened.saved_view_at(0, 1, 1).unwrap().1, [2, 3, 9]);
    }

    #[test]
    fn cell_filter_combines_criteria_and_reapply_updates_hidden_rows() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Estado\tGrupo\nExcluir\tA\nExcluir\tB\nManter\tA\nExcluir\tA",
        )
        .unwrap();
        book.paste_text(0, (8, 1), "Estado\tGrupo\nExcluir\tC\nManter\tC")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (5, 2)), "Primeira", true)
            .unwrap();
        book.create_table(0, GridRange::between((8, 1), (10, 2)), "Segunda", true)
            .unwrap();

        assert!(!book.can_filter_by_cell(0, 1, 1));
        assert!(!book.can_filter_by_cell(0, 7, 1));
        book.edit_filter_by_cell(0, 9, 1).unwrap();
        book.edit_filter_by_cell(0, 2, 1).unwrap();
        let rows = book.edit_filter_by_cell(0, 2, 2).unwrap().0.unwrap().1;
        assert_eq!(rows, [2, 5]);

        book.update_cell_with_text(0, 5, 1, "Manter").unwrap();
        book.update_cell_with_text(0, 2, 2, "B").unwrap();
        book.update_cell_with_text(0, 3, 2, "A").unwrap();
        let (view, edit) = book.edit_reapply_filter(0, 2, 1).unwrap();
        assert_eq!(view.unwrap().1, [3]);
        assert_eq!(book.saved_view_at(0, 9, 1).unwrap().1, [9]);
        let mut edit = edit.unwrap();
        edit.swap(&mut book);
        assert_eq!(book.saved_view_at(0, 2, 1).unwrap().1, [2, 5]);
        edit.swap(&mut book);
        assert_eq!(book.saved_view_at(0, 2, 1).unwrap().1, [3]);
        assert!(book.edit_reapply_filter(0, 2, 1).unwrap().1.is_none());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filtros.xlsx");
        save(&book, &path).unwrap();
        let (saved, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(saved.saved_view_at(0, 2, 1).unwrap().1, [3]);
        assert_eq!(saved.saved_view_at(0, 9, 1).unwrap().1, [9]);
    }

    #[test]
    fn dynamic_average_keeps_the_original_range_and_recomputes_after_editing() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tValor\nSul\t100\nNorte\t20\nNorte\t40\nNorte\t50\nNorte\tTexto",
        )
        .unwrap();
        let category = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(category, vec!["Norte".into()])
            .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        assert!(
            book.edit_dynamic_filter(target.clone(), DynamicFilter::AboveAverage)
                .unwrap()
                .0
                .unwrap()
                .1
                .is_empty()
        ); // 52.5 includes the hidden Sul record.
        let below = book
            .edit_dynamic_filter(target, DynamicFilter::BelowAverage)
            .unwrap();
        assert_eq!(below.0.unwrap().1, [3, 4, 5]);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("media.xlsx");
        save(&book, &file).unwrap();
        let (mut book, limits) = open(&file).unwrap();
        assert!(limits.is_empty());
        let target = book.filter_target(0, 1, 2).unwrap();
        assert_eq!(
            book.dynamic_filter(&target).unwrap(),
            Some(DynamicFilter::BelowAverage)
        );
        book.update_cell_with_number(0, 2, 2, 10.).unwrap();
        let (view, undo) = book.edit_reapply_filter(0, 1, 2).unwrap();
        assert_eq!(view.unwrap().1, [3]);
        undo.unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [3, 4, 5]);
    }

    #[test]
    fn relative_date_filter_reapplies_later_and_excludes_unformatted_serials() {
        let mut book = blank();
        book.update_cell_with_text(0, 1, 1, "Data").unwrap();
        for (row, serial) in [(2, 45351.75), (3, 45352.), (4, 45351.75)] {
            book.update_cell_with_number(0, row, 1, serial).unwrap();
        }
        book.format_grid(
            0,
            GridRange::between((2, 1), (3, 1)),
            &FormatPatch {
                number: Some(NumberFormat {
                    preset: NumberPreset::DateTime,
                    decimals: 0,
                    grouping: false,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let february = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let march = february.succ_opt().unwrap();
        let preset = DynamicFilter::from_xml("thisMonth").unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        let (view, _) = book
            .edit_dynamic_filter_at(target, preset, february)
            .unwrap();
        assert_eq!(view.unwrap().1, [2]);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("este-mes.xlsx");
        save(&book, &file).unwrap();
        let (mut book, limits) = open(&file).unwrap();
        assert!(limits.is_empty());
        assert_eq!(book.saved_view(0).unwrap().1, [2]);
        let (view, undo) = book.edit_reapply_filter_at(0, 1, 1, march).unwrap();
        assert_eq!(view.unwrap().1, [3]);
        undo.unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [2]);
    }

    #[test]
    fn rank_filter_keeps_ties_then_recalculates_the_cutoff_over_the_original_range() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Area\tValor\nSul\t110\nNorte\t90\nNorte\t90\nNorte\t40\nNorte\tTexto",
        )
        .unwrap();
        let category = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(category, vec!["Norte".into()])
            .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        let rank = RankFilter {
            top: true,
            percent: false,
            amount: 2.,
        };
        let (view, _) = book.edit_rank_filter(target.clone(), rank).unwrap();
        assert_eq!(view.unwrap().1, [3, 4]);

        let (view, edit) = book
            .edit_rank_filter(target.clone(), RankFilter { amount: 1., ..rank })
            .unwrap();
        assert!(view.unwrap().1.is_empty());
        edit.unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [3, 4]);

        book.update_cell_with_number(0, 5, 2, 120.).unwrap();
        let (view, mut edit) = book.edit_reapply_filter(0, 1, 2).unwrap();
        assert_eq!(view.unwrap().1, [5]);
        let path = tempfile::tempdir().unwrap();
        let filename = path.path().join("rank.xlsx");
        save(&book, &filename).unwrap();
        let (mut reopened, limitations) = open(&filename).unwrap();
        assert!(limitations.is_empty());
        let target = reopened.filter_target(0, 1, 2).unwrap();
        assert_eq!(reopened.rank_filter(&target).unwrap(), Some(rank));
        assert_eq!(reopened.saved_view(0).unwrap().1, [5]);
        assert_eq!(
            reopened.edit_reapply_filter(0, 1, 2).unwrap().0.unwrap().1,
            [5]
        );
        edit.as_mut().unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [3, 4]);
    }

    #[test]
    fn color_filter_combines_with_values_and_distinguishes_white_from_no_fill() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tValor\nSul\t20\nNorte\t30\nNorte\t40\nNorte\t50",
        )
        .unwrap();
        for (row, fill, font) in [
            (2, "#FFD000", ""),
            (3, "#FFD000", "#E00000"),
            (4, "#FFFFFF", "#E00000"),
            (5, "", ""),
        ] {
            book.format_grid(
                0,
                GridRange::between((row, 2), (row, 2)),
                &FormatPatch {
                    fill: Some(fill.into()),
                    text_color: Some(font.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let category = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(category, vec!["Norte".into()])
            .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        let options = book.list_filter_colors(&target).unwrap();
        assert_eq!(options.fills, [None, Some(0xFFD000), Some(0xFFFFFF)]);
        assert_eq!(options.fonts, [None, Some(0xE00000)]);
        let (view, _) = book
            .edit_color_filter(target.clone(), ColorFilterKind::Fill, Some(0xFFD000))
            .unwrap();
        assert_eq!(view.unwrap().1, [3]);
        let (view, undo) = book
            .edit_color_filter(target.clone(), ColorFilterKind::Font, Some(0xE00000))
            .unwrap();
        assert_eq!(view.unwrap().1, [3, 4]);
        undo.unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [3]);
        let (view, _) = book
            .edit_color_filter(target, ColorFilterKind::Fill, None)
            .unwrap();
        assert_eq!(view.unwrap().1, [5]);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cor-de-preenchimento.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        let target = reopened.filter_target(0, 1, 2).unwrap();
        assert_eq!(
            reopened.list_filter_colors(&target).unwrap().active,
            Some((ColorFilterKind::Fill, None))
        );
        assert_eq!(
            reopened.edit_reapply_filter(0, 1, 2).unwrap().0.unwrap().1,
            [5]
        );
    }

    #[test]
    fn icon_filter_keeps_set_identity_and_reverse_order_after_saving() {
        use ironcalc::base::cf_types::{
            CfRule, Cfvo, ConditionalFormatting, ExcelIcon, ExcelIconSet, Icon, IconThreshold,
        };

        let mut book = blank();
        book.paste_text(0, (1, 1), "Indicador\n10\n90\n90\nSem símbolo")
            .unwrap();
        for (set, range, reverse) in [
            (ExcelIconSet::TrafficLights1, "A2:A3", true),
            (ExcelIconSet::TrafficLights2, "A4", false),
        ] {
            let thresholds = [0., 50., 80.]
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    let index = index as u8;
                    let index = if reverse { 2 - index } else { index };
                    let icon = ExcelIcon { set, index };
                    IconThreshold {
                        icon: Icon::Excel(icon),
                        cfvo: Cfvo::Number(value),
                        color: Color::Rgb(icon.rgb().unwrap().into()),
                        is_strict: true,
                    }
                })
                .collect();
            book.workbook.worksheets[0]
                .conditional_formatting
                .push(ConditionalFormatting {
                    range: range.into(),
                    cf_rule: CfRule::IconSet {
                        thresholds,
                        show_value: true,
                    },
                    priority: 1,
                });
        }
        book.evaluate();
        let target = book.filter_target(0, 1, 1).unwrap();
        let green = IconFilter::new(ExcelIconSet::TrafficLights1, Some(2)).unwrap();
        let options = book.list_filter_colors(&target).unwrap();
        assert!(options.icons.contains(&green));
        assert!(
            options
                .icons
                .contains(&IconFilter::new(ExcelIconSet::TrafficLights2, Some(2)).unwrap())
        );
        assert!(options.icons.iter().any(|icon| icon.index.is_none()));
        let (view, _) = book.edit_icon_filter(target, green).unwrap();
        assert_eq!(view.unwrap().1, [2]);
        let stage = tempfile::tempdir().unwrap();
        let path = stage.path().join("icones.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            reopened.edit_reapply_filter(0, 1, 1).unwrap().0.unwrap().1,
            [2]
        );
        let target = reopened.filter_target(0, 1, 1).unwrap();
        assert_eq!(
            reopened.list_filter_colors(&target).unwrap().active_icon,
            Some(green)
        );
        let none = IconFilter::new(ExcelIconSet::TrafficLights1, None).unwrap();
        assert_eq!(
            reopened
                .edit_icon_filter(target, none)
                .unwrap()
                .0
                .unwrap()
                .1,
            [5]
        );
        save(&reopened, &path).unwrap();
        let (mut reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            reopened.edit_reapply_filter(0, 1, 1).unwrap().0.unwrap().1,
            [5]
        );
    }

    #[test]
    fn filtering_a_date_cell_groups_times_on_its_calendar_day() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Quando\tID\n\t1\n\t2\n\t3")
            .unwrap();
        for (row, date) in [(2, 46_000.1), (3, 46_000.8), (4, 46_001.)] {
            book.update_cell_with_number(0, row, 1, date).unwrap();
        }
        book.format_grid(
            0,
            GridRange::between((2, 1), (4, 1)),
            &FormatPatch {
                number: Some(NumberFormat {
                    preset: NumberPreset::DateTime,
                    decimals: 0,
                    grouping: false,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let rows = book.edit_filter_by_cell(0, 2, 1).unwrap().0.unwrap().1;
        assert_eq!(rows, [2, 3]);
        book.update_cell_with_text(0, 3, 1, "").unwrap();
        let rows = book.edit_filter_by_cell(0, 3, 1).unwrap().0.unwrap().1;
        assert_eq!(rows, [3]);
    }

    #[test]
    fn clearing_one_overlapping_filter_preserves_the_other_criterion_and_undo() {
        let mut book = blank();
        for (origin, text, name) in [
            (
                (1, 1),
                "ID\tEstado\n1\tMostrar\n2\tOcultar\n3\tMostrar",
                "Primeira",
            ),
            (
                (1, 5),
                "ID\tEstado\n4\tOcultar\n5\tMostrar\n6\tOcultar",
                "Segunda",
            ),
        ] {
            book.paste_text(0, origin, text).unwrap();
            book.create_table(0, GridRange::between(origin, (4, origin.1 + 1)), name, true)
                .unwrap();
            let target = book.filter_target(0, 1, origin.1 + 1).unwrap();
            book.apply_filter_values(target, vec!["Mostrar".into()])
                .unwrap();
        }
        let visible_in_second = |book: &Book| book.saved_view_at(0, 1, 6).unwrap().1;
        assert_eq!(visible_in_second(&book), [3]);
        assert_eq!(book.saved_view_at(0, 1, 2).unwrap().1, [3]);
        let (_, mut edit) = book.edit_clear_filter_at(0, 1, 2).unwrap();
        let mut edit = edit.take().unwrap();
        assert!(book.saved_view_at(0, 1, 2).is_none());
        assert_eq!(visible_in_second(&book), [2, 3, 4]);
        edit.swap(&mut book);
        assert!(book.saved_view_at(0, 1, 2).is_some());
        assert_eq!(visible_in_second(&book), [3]);
        edit.swap(&mut book);
        let target = book.filter_target(0, 1, 6).unwrap();
        assert!(book.has_filter_criterion(&target).unwrap());
        book.apply_filter_values(target, vec!["Mostrar".into()])
            .unwrap();
        assert_eq!(visible_in_second(&book), [3]);
    }

    #[test]
    fn filtered_deletion_preserves_and_remaps_neighboring_tables_through_undo() {
        let mut book = blank();
        for (origin, text, name) in [
            (
                (1, 1),
                "ID\tEstado\n1\tExcluir\n2\tManter\n3\tExcluir\n4\tManter",
                "Movimentos",
            ),
            (
                (1, 5),
                "Chave\tValor\n8\t80\n9\t90\n10\t100\n11\t110",
                "Lateral",
            ),
            ((10, 1), "Chave\tValor\n6\t60\n7\t70", "Cadastro"),
        ] {
            book.paste_text(0, origin, text).unwrap();
            let last = origin.0 + text.lines().count() as i32 - 1;
            book.create_table(
                0,
                GridRange::between(origin, (last, origin.1 + 1)),
                name,
                true,
            )
            .unwrap();
        }
        let target = book.filter_target(0, 1, 2).unwrap();
        let (view, rows) = book
            .apply_filter_values(target, vec!["Excluir".into()])
            .unwrap()
            .unwrap();
        let sheet_conflict = deletion_with_filter(&book, &view, &rows[..1], Scope::Sheet, true)
            .err()
            .unwrap();
        assert!(sheet_conflict.contains("Lateral"), "{sheet_conflict}");
        let state_before = book.workbook.clone();
        let filter_before = book.table_parts["Cadastro"].filter.clone();
        let mut edit = deletion_with_filter(&book, &view, &rows[..1], Scope::Table, true).unwrap();
        for _ in 0..2 {
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook.tables["Movimentos"].reference, "A1:B4");
            assert_eq!(book.workbook.tables["Lateral"].reference, "E1:F5");
            assert_eq!(book.workbook.tables["Cadastro"].reference, "A9:B11");
            let below_filter = book.table_parts["Cadastro"].filter.as_ref().unwrap();
            assert_eq!((below_filter.top, below_filter.bottom), (9, 11));
            assert_eq!(book.get_formatted_cell_value(0, 2, 5).unwrap(), "8");
            assert_eq!(book.get_formatted_cell_value(0, 10, 1).unwrap(), "6");
            assert_eq!(book.saved_view(0).unwrap().1, [3]);
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook, state_before);
            assert_eq!(book.table_parts["Cadastro"].filter, filter_before);
            assert_eq!(book.saved_view(0).unwrap().1, rows);
        }
    }

    #[test]
    fn deleting_table_cells_at_column_a_keeps_the_whole_row_reference() {
        let mut book = blank();
        for (col, header) in [(1, "Valor"), (2, "Status"), (3, "Extra")] {
            book.update_cell_with_text(0, 1, col, header).unwrap();
            for row in 2..=4 {
                book.update_cell_with_number(0, row, col, f64::from(row * 10 + col))
                    .unwrap();
            }
        }
        book.update_cell_with_number(0, 3, 4, 10.).unwrap();
        book.create_table(0, GridRange::between((1, 1), (4, 3)), "Registros", true)
            .unwrap();
        book.add_sheet("Resumo").unwrap();
        let formula = "=SUM(Planilha1!3:3)";
        book.update_cell_with_formula(1, 1, 1, formula.into())
            .unwrap();
        book.evaluate();
        let filter = Filter {
            sheet: 0,
            column: 2,
            value: String::new(),
            first: 2,
            last: 4,
        };
        let mut edit = deletion(&book, &filter, &[3], Scope::Table).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(
            book.get_cell_formula(1, 1, 1).unwrap().as_deref(),
            Some(formula)
        );
        assert_eq!(book.get_formatted_cell_value(1, 1, 1).unwrap(), "136");
    }

    #[test]
    fn formula_deletion_leaves_workbook_intact_if_a_matrix_survives() {
        let mut model = blank();
        model.update_cell_with_number(0, 2, 1, 8.0).unwrap();
        model.set_user_array_formula(0, 4, 2, 2, 1, "=A2").unwrap();
        model.evaluate();
        let before = model.workbook.clone();
        let filter = Filter {
            sheet: 0,
            column: 1,
            value: String::new(),
            first: 2,
            last: 4,
        };
        let error = deletion(&model, &filter, &[2], Scope::Sheet).err().unwrap();
        assert!(error.contains("matrizes"), "{error}");
        assert_eq!(model.workbook, before);
    }

    #[test]
    fn compaction_restores_sparse_rows_and_preserves_styles() {
        let mut model = blank();
        for row in [1, 3, 4, 6, 7, 11] {
            model
                .update_cell_with_number(0, row, 1, f64::from(row))
                .unwrap();
            model
                .update_cell_with_text(0, row, 8, &format!("Row {row}"))
                .unwrap();
        }
        model.set_row_hidden(0, 11, true).unwrap();
        model.workbook.worksheets[0].sheet_data.set_row(9, []);
        let expected_original = [1, 3, 4, 6, 7, 9, 11];
        let filter = Filter {
            sheet: 0,
            column: 1,
            first: 2,
            last: 7,
            value: String::new(),
        };
        let mut edit = deletion(&model, &filter, &[3, 6], Scope::Sheet).unwrap();
        for _ in 0..2 {
            edit.swap(&mut model).unwrap();
            assert_eq!(
                model.workbook.worksheets[0].sheet_data.rows(),
                [1, 3, 5, 7, 9]
            );
            assert_eq!(model.get_formatted_cell_value(0, 3, 8).unwrap(), "Row 4");
            assert_eq!(model.get_formatted_cell_value(0, 9, 8).unwrap(), "Row 11");
            assert!(model.is_row_hidden(0, 9).unwrap());
            edit.swap(&mut model).unwrap();
            assert_eq!(
                model.workbook.worksheets[0].sheet_data.rows(),
                expected_original
            );
            assert_eq!(model.get_formatted_cell_value(0, 3, 8).unwrap(), "Row 3");
            assert_eq!(model.get_formatted_cell_value(0, 6, 8).unwrap(), "Row 6");
            assert!(model.is_row_hidden(0, 11).unwrap());
        }
    }

    #[test]
    fn table_deletion_moves_packed_rows_and_restores_them_with_undo() {
        let mut book = blank();
        book.paste_text(0, (1, 2), "ID\tValor\n1\t10\n2\t20\n3\t30\n4\t40")
            .unwrap();
        book.create_table(0, GridRange::between((1, 2), (5, 3)), "Registros", true)
            .unwrap();
        let sheet = &mut book.workbook.worksheets[0];
        for row in 2..=5 {
            sheet.sheet_data.set_row(
                row,
                [
                    (
                        2,
                        Cell::NumberCell {
                            v: f64::from(row - 1),
                            s: 0,
                        },
                    ),
                    (
                        3,
                        Cell::NumberCell {
                            v: f64::from((row - 1) * 10),
                            s: 1,
                        },
                    ),
                ],
            );
        }
        sheet
            .sheet_data
            .set_cell(8, 2, Cell::NumberCell { v: 99.0, s: 0 });
        sheet
            .sheet_data
            .set_cell(1, 1, Cell::NumberCell { v: 11.0, s: 0 });
        let original = sheet.sheet_data.clone();
        let filter = Filter {
            sheet: 0,
            column: 2,
            first: 2,
            last: 5,
            value: String::new(),
        };
        let mut edit = deletion(&book, &filter, &[2, 4], Scope::Table).unwrap();
        assert!(matches!(&edit.data, RowDataEdit::WholeRows(_)));
        for _ in 0..2 {
            edit.swap(&mut book).unwrap();
            let data = &book.workbook.worksheets[0].sheet_data;
            assert_eq!(
                data.numbers_in_row_between(2, 2, 3),
                Some([2.0, 20.0].as_slice())
            );
            assert_eq!(
                data.numbers_in_row_between(3, 2, 3),
                Some([4.0, 40.0].as_slice())
            );
            assert_eq!(data.cell(3, 3).unwrap().get_style(), 1);
            assert_eq!(
                data.cell(6, 2).as_deref(),
                Some(&Cell::NumberCell { v: 99.0, s: 0 })
            );
            assert_eq!(
                data.cell(1, 1).as_deref(),
                Some(&Cell::NumberCell { v: 11.0, s: 0 })
            );
            assert_eq!(book.workbook.tables["Registros"].reference, "B1:C3");
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook.worksheets[0].sheet_data, original);
            assert_eq!(book.workbook.tables["Registros"].reference, "B1:C5");
        }
    }

    #[test]
    fn table_band_deletion_preserves_lateral_cells_and_restores_empty_rows_on_undo() {
        let mut book = blank();
        book.paste_text(0, (1, 2), "ID\tValor\n1\t10\n2\t20\n3\t30\n4\t40\n5\t50")
            .unwrap();
        book.create_table(0, GridRange::between((1, 2), (6, 3)), "Registros", true)
            .unwrap();
        let sheet = &mut book.workbook.worksheets[0];
        let number = |value, style| Cell::NumberCell { v: value, s: style };
        sheet.sheet_data.set_row(
            2,
            [
                (1, number(12., 0)),
                (2, number(1., 0)),
                (3, number(10., 0)),
                (5, number(52., 0)),
            ],
        );
        sheet
            .sheet_data
            .set_row(3, [(2, number(2., 0)), (3, number(20., 1))]);
        sheet.sheet_data.set_row(4, []);
        sheet.sheet_data.set_row(
            5,
            [(2, number(4., 0)), (3, number(40., 0)), (8, number(85., 0))],
        );
        sheet.sheet_data.set_row(
            6,
            [(2, number(5., 0)), (3, number(50., 0)), (5, number(56., 0))],
        );
        sheet
            .sheet_data
            .set_row(8, [(2, number(99., 0)), (8, number(88., 0))]);
        let original = sheet.sheet_data.clone();
        let filter = Filter {
            sheet: 0,
            column: 2,
            first: 2,
            last: 6,
            value: String::new(),
        };
        let mut edit = deletion(&book, &filter, &[2, 5], Scope::Table).unwrap();
        assert!(matches!(&edit.data, RowDataEdit::TableBand(_)));
        for _ in 0..2 {
            edit.swap(&mut book).unwrap();
            let data = &book.workbook.worksheets[0].sheet_data;
            for (row, col, value, style) in [
                (2, 1, 12., 0),
                (2, 2, 2., 0),
                (2, 3, 20., 1),
                (2, 5, 52., 0),
                (4, 2, 5., 0),
                (4, 3, 50., 0),
                (5, 8, 85., 0),
                (6, 2, 99., 0),
                (6, 5, 56., 0),
                (8, 8, 88., 0),
            ] {
                assert_eq!(data.cell(row, col).as_deref(), Some(&number(value, style)));
            }
            assert!(data.cell(3, 2).is_none());
            assert!(data.cell(8, 2).is_none());
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook.worksheets[0].sheet_data, original);
            assert_eq!(book.workbook.tables["Registros"].reference, "B1:C6");
        }
    }

    #[test]
    fn filtered_deletion_moves_hyperlink_anchors_and_round_trips_with_tables() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("entrada.xlsx");
        let output = directory.path().join("resultado.xlsx");
        let mut source = blank();
        source
            .paste_text(
                0,
                (1, 2),
                "ID\tEstado\n1\tApagar\n2\tManter\n3\tApagar\n4\tManter",
            )
            .unwrap();
        source.paste_text(0, (4, 5), "Lateral").unwrap();
        source.add_sheet("Índice").unwrap();
        source
            .create_table(0, GridRange::between((1, 2), (5, 3)), "Registros", true)
            .unwrap();
        source
            .new_defined_name("Destino", None, "Planilha1!$B$5")
            .unwrap();
        let external = Link::External {
            target: "https://example.invalid/catalogo?a=1&b=2#item".into(),
            tooltip: Some("Abrir catálogo".into()),
        };
        let direct = Link::Internal {
            location: "Planilha1!$B$5".into(),
            tooltip: None,
        };
        let named = Link::Internal {
            location: "Destino".into(),
            tooltip: Some("Ir ao registro".into()),
        };
        let original = HashMap::from([
            ((2, 2), external.clone()),
            ((3, 2), direct.clone()),
            ((4, 5), external.clone()),
            ((5, 2), named.clone()),
            ((5, 3), external.clone()),
        ]);
        source.workbook.worksheets[0].links = original.clone();
        source.workbook.worksheets[1]
            .links
            .insert((1, 1), direct.clone());
        let target = source.filter_target(0, 1, 3).unwrap();
        source
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap();
        save(&source, &input).unwrap();

        for scope in [Scope::Table, Scope::Sheet] {
            let (mut book, limitations) = open(&input).unwrap();
            assert!(limitations.is_empty(), "{limitations:?}");
            assert_eq!(book.workbook.worksheets[0].links, original);
            let (filter, visible) = book.saved_view(0).unwrap();
            assert_eq!(visible, [2, 4]);
            let before_name = book.workbook.defined_names.clone();
            let mut edit = deletion_with_filter(&book, &filter, &visible, scope, true).unwrap();

            let mut expected = HashMap::from([
                ((2, 2), direct.clone()),
                ((3, 2), named.clone()),
                ((3, 3), external.clone()),
            ]);
            if scope == Scope::Table {
                expected.insert((4, 5), external.clone());
            }
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook.worksheets[0].links, expected);
            assert_eq!(book.workbook.defined_names[0].formula, "Planilha1!$B$3");
            edit.swap(&mut book).unwrap();
            assert_eq!(book.workbook.worksheets[0].links, original);
            assert_eq!(book.workbook.defined_names, before_name);
            edit.swap(&mut book).unwrap();
            save(&book, &output).unwrap();
            let (reopened, limitations) = open(&output).unwrap();
            assert!(limitations.is_empty(), "{limitations:?}");
            assert_eq!(reopened.workbook.worksheets[0].links, expected);
            assert_eq!(
                reopened.workbook.worksheets[1].links,
                HashMap::from([((1, 1), direct.clone())])
            );
            assert_eq!(reopened.workbook.tables["Registros"].reference, "B1:C3");
            assert_eq!(reopened.get_formatted_cell_value(0, 2, 2).unwrap(), "2");
        }
    }

    #[test]
    fn structural_edits_move_links_with_or_without_cell_contents() {
        let mut book = blank();
        let link = Link::Internal {
            location: "Planilha1!$B$3".into(),
            tooltip: None,
        };
        let links = |position| HashMap::from([(position, link.clone())]);
        book.workbook.worksheets[0].links = links((3, 2));

        let mut rows = insertion(&book, 0, 2, 2).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].links, links((4, 2)));
        rows.swap(&mut book).unwrap();
        let mut cols = column_edit(&book, 0, 2, 2, true).unwrap();
        cols.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].links, links((3, 3)));
        cols.swap(&mut book).unwrap();

        let (mut rows, _) = selected_row_deletion(&book, 0, 3, 3).unwrap();
        rows.swap(&mut book).unwrap();
        assert!(book.workbook.worksheets[0].links.is_empty());
        rows.swap(&mut book).unwrap();
        let mut cols = column_edit(&book, 0, 1, 1, false).unwrap();
        cols.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].links, links((3, 1)));
        cols.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].links, links((3, 2)));

        let edge = (LAST_ROW, crate::formula_rows::LAST_COLUMN);
        book.workbook.worksheets[0].links = links(edge);
        assert!(insertion(&book, 0, 1, 1).is_err());
        assert!(column_edit(&book, 0, 1, 1, true).is_err());
        assert_eq!(book.workbook.worksheets[0].links, links(edge));
    }

    #[test]
    fn deletion_preview_matches_the_shift_of_a_second_filtered_table() {
        let mut book = blank();
        for (top, name) in [(1, "TabelaA"), (9, "TabelaB")] {
            book.paste_text(0, (top, 1), "ID\tEstado\n1\tSIM\n2\tNÃO\n3\tSIM\n4\tNÃO")
                .unwrap();
            book.create_table(0, GridRange::between((top, 1), (top + 4, 2)), name, true)
                .unwrap();
            let target = book.filter_target(0, top, 2).unwrap();
            book.apply_filter_values(target, vec!["SIM".into()])
                .unwrap();
        }
        book.paste_text(0, (2, 8), "Marcador lateral").unwrap();
        book.paste_text(0, (15, 8), "Marcador inferior").unwrap();
        book.update_cell_with_formula(0, 16, 8, "=ROW(H15)".into())
            .unwrap();
        book.set_row_hidden(0, 7, true).unwrap();
        book.evaluate();
        let (filter, visible) = book.saved_view_at(0, 1, 2).unwrap();
        assert_eq!(visible, [2, 4]);
        let selected = &visible[..1];
        for error in [
            book.preview_visible_deletion(&filter, selected, Scope::Table)
                .err()
                .unwrap(),
            deletion_with_filter(&book, &filter, selected, Scope::Table, true)
                .err()
                .unwrap(),
        ] {
            assert!(error.contains("TabelaB"), "{error}");
        }
        let preview = book
            .preview_visible_deletion(&filter, selected, Scope::Sheet)
            .unwrap();
        assert_eq!(
            preview.displaced,
            [DisplacedFilterArea {
                name: "TabelaB".into(),
                before: GridRange::between((9, 1), (13, 2)),
                after: GridRange::between((8, 1), (12, 2)),
            }]
        );

        let mut edit = deletion_with_filter(&book, &filter, selected, Scope::Sheet, true).unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.tables["TabelaA"].reference, "A1:B4");
        assert_eq!(book.workbook.tables["TabelaB"].reference, "A8:B12");
        assert_eq!(book.saved_view_at(0, 8, 2).unwrap().1, [9, 11]);
        assert!(book.is_row_hidden(0, 6).unwrap());
        assert_eq!(book.get_formatted_cell_value(0, 15, 8).unwrap(), "14");
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.tables["TabelaB"].reference, "A9:B13");
        assert_eq!(book.get_formatted_cell_value(0, 16, 8).unwrap(), "15");
    }

    #[test]
    fn deleting_visible_records_moves_an_inactive_range_filter_inside_the_table_columns() {
        let mut book = blank();
        let table_area = GridRange::between((1, 1), (7, 2));
        let before = GridRange::between((11, 1), (16, 2));
        let after = GridRange::between((9, 1), (14, 2));
        book.paste_text(
            0,
            (1, 1),
            "ID\tEstado\nM1\tNAO\nM2\tSIM\nM3\tNAO\nM4\tSIM\nM5\tNAO\nM6\tSIM",
        )
        .unwrap();
        book.paste_text(
            0,
            (11, 1),
            "Chave\tSituação\nC1\tAtivo\nC2\tInativo\nC3\tAtivo\nC4\tInativo\nC5\tAtivo",
        )
        .unwrap();
        book.create_table(0, table_area, "Origem", true).unwrap();
        book.edit_toggle_range_auto_filter(0, before).unwrap();
        let sort_at = |top, bottom| {
            SavedSort::for_levels(
                GridRange::between((top, 1), (bottom, 2)),
                SortOrientation::Rows,
                &[SortLevel {
                    column: 1,
                    order: SortOrder::Value(SortDirection::Ascending),
                }],
                |_, _| unreachable!("sort by value"),
            )
            .unwrap()
        };
        book.saved_sorts.insert(0, sort_at(12, 16));
        book.paste_text(0, (18, 4), "Marcador lateral").unwrap();
        book.update_cell_with_formula(0, 19, 4, "=ROW(A18)".into())
            .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        let (filter, visible) = book
            .apply_filter_values(target, vec!["NAO".into()])
            .unwrap()
            .unwrap();
        assert_eq!(visible, [2, 4, 6]);
        let selected = &visible[..2];
        let preview = book
            .preview_visible_deletion(&filter, selected, Scope::Table)
            .unwrap();
        assert_eq!(
            preview.displaced,
            [DisplacedFilterArea {
                name: "AutoFiltro".into(),
                before,
                after,
            }]
        );

        let mut edit = deletion_with_filter(&book, &filter, selected, Scope::Table, true).unwrap();
        edit.swap(&mut book).unwrap();
        let check = |book: &Book| {
            assert_eq!(book.range_auto_filter(0), Some(after));
            assert_eq!(book.saved_sorts.get(&0), Some(&sort_at(10, 14)));
            assert_eq!(book.workbook.tables["Origem"].reference, "A1:B5");
            assert_eq!(book.saved_view_at(0, 1, 2).unwrap().1, [4]);
            assert!(book.saved_view_at(0, 9, 2).is_none());
            assert_eq!(book.get_formatted_cell_value(0, 9, 1).unwrap(), "Chave");
            assert_eq!(book.get_formatted_cell_value(0, 14, 1).unwrap(), "C5");
            assert_eq!(
                book.get_formatted_cell_value(0, 18, 4).unwrap(),
                "Marcador lateral"
            );
            assert_eq!(book.get_formatted_cell_value(0, 19, 4).unwrap(), "16");
        };
        check(&book);
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("deslocamento.xlsx");
        save(&book, &copy).unwrap();
        let (reopened, limits) = open(&copy).unwrap();
        assert!(limits.is_empty());
        check(&reopened);

        edit.swap(&mut book).unwrap();
        assert_eq!(book.range_auto_filter(0), Some(before));
        assert_eq!(book.saved_sorts.get(&0), Some(&sort_at(12, 16)));
        assert_eq!(book.get_formatted_cell_value(0, 19, 4).unwrap(), "18");
        let target = book.filter_target(0, 11, 2).unwrap();
        book.apply_filter_values(target, vec!["Ativo".into()])
            .unwrap();
        assert!(
            book.preview_visible_deletion(&filter, selected, Scope::Table)
                .err()
                .unwrap()
                .contains("Limpe os critérios")
        );
        assert!(deletion_with_filter(&book, &filter, selected, Scope::Table, true).is_err());

        book.edit_toggle_range_auto_filter(0, before).unwrap();
        book.paste_text(0, (11, 3), "Extra\n1\n2\n3\n4\n5").unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((11, 2), (16, 3)))
            .unwrap();
        assert!(
            book.preview_visible_deletion(&filter, selected, Scope::Table)
                .err()
                .unwrap()
                .contains("parte das colunas")
        );
        assert!(deletion_with_filter(&book, &filter, selected, Scope::Table, true).is_err());
    }

    #[test]
    fn table_deletion_preserves_merged_rectangles_and_rejects_partial_shifts() {
        use ironcalc::base::expressions::types::Area;

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("mesclagens.xlsx");
        let output = dir.path().join("resultado.xlsx");
        let mut book = blank();
        book.paste_text(
            0,
            (3, 2),
            "ID\tEstado\n1\tApagar\n2\tManter\n3\tApagar\n4\tManter",
        )
        .unwrap();
        book.create_table(0, GridRange::between((3, 2), (7, 3)), "Registros", true)
            .unwrap();
        book.paste_text(0, (1, 1), "Título").unwrap();
        book.paste_text(0, (4, 5), "Lateral").unwrap();
        book.update_cell_with_formula(0, 9, 2, "=B7".into())
            .unwrap();
        for (row, column, width, height) in [(1, 1, 2, 1), (4, 5, 2, 2), (9, 2, 2, 2)] {
            book.merge_cells(&Area {
                sheet: 0,
                row,
                column,
                width,
                height,
            })
            .unwrap();
        }
        let target = book.filter_target(0, 3, 3).unwrap();
        book.apply_filter_values(target, vec!["Apagar".into()])
            .unwrap();
        save(&book, &input).unwrap();
        let (mut book, limitations) = open(&input).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let (filter, visible) = book.saved_view(0).unwrap();
        assert_eq!(visible, [4, 6]);
        let original = book.workbook.worksheets[0].merged_cells.clone();
        let mut edit = deletion_with_filter(&book, &filter, &visible, Scope::Table, true).unwrap();
        let expected = vec![
            original[0],
            original[1],
            MergedCell {
                row: 7,
                ..original[2]
            },
        ];
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].merged_cells, expected);
        assert_eq!(book.get_formatted_cell_value(0, 7, 2).unwrap(), "4");
        assert_eq!(book.get_formatted_cell_value(0, 4, 5).unwrap(), "Lateral");
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].merged_cells, original);
        assert_eq!(book.get_formatted_cell_value(0, 9, 2).unwrap(), "4");
        edit.swap(&mut book).unwrap();
        save(&book, &output).unwrap();
        let (saved, limitations) = open(&output).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(saved.workbook.worksheets[0].merged_cells, expected);
        assert_eq!(saved.workbook.tables["Registros"].reference, "B3:C5");
        assert_eq!(saved.get_formatted_cell_value(0, 7, 2).unwrap(), "4");

        edit.swap(&mut book).unwrap();
        book.merge_cells(&Area {
            sheet: 0,
            row: 12,
            column: 1,
            width: 2,
            height: 1,
        })
        .unwrap();
        let before = book.workbook.clone();
        let error = deletion_with_filter(&book, &filter, &visible, Scope::Table, true)
            .err()
            .expect("a table-band shift would split a merged cell");
        assert!(error.contains("apenas parte"), "{error}");
        assert_eq!(book.workbook, before);
        let mut whole = deletion_with_filter(&book, &filter, &visible, Scope::Sheet, true).unwrap();
        whole.swap(&mut book).unwrap();
        let sheet = &book.workbook.worksheets[0];
        assert_eq!(
            sheet.merged_cells,
            [
                original[0],
                MergedCell {
                    height: 1,
                    ..original[1]
                },
                MergedCell {
                    row: 7,
                    ..original[2]
                },
                MergedCell {
                    row: 10,
                    ..before.worksheets[0].merged_cells[3]
                },
            ]
        );
        assert_eq!(book.get_formatted_cell_value(0, 4, 5).unwrap(), "");
        whole.swap(&mut book).unwrap();
        assert_eq!(book.workbook, before);
    }

    #[test]
    fn row_and_column_edits_expand_and_shrink_merged_ranges() {
        use ironcalc::base::expressions::types::Area;

        let mut book = blank();
        book.paste_text(0, (2, 1), "Cabeçalho").unwrap();
        for (row, column, width, height) in [(2, 1, 3, 3), (6, 5, 1, 2), (7, 1, 2, 1)] {
            book.merge_cells(&Area {
                sheet: 0,
                row,
                column,
                width,
                height,
            })
            .unwrap();
        }
        let before = book.workbook.worksheets[0].merged_cells.clone();
        let mut rows = insertion(&book, 0, 3, 3).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(
            book.workbook.worksheets[0].merged_cells,
            [
                MergedCell {
                    height: 4,
                    ..before[0]
                },
                MergedCell {
                    row: 7,
                    ..before[1]
                },
                MergedCell {
                    row: 8,
                    ..before[2]
                }
            ]
        );
        rows.swap(&mut book).unwrap();
        let mut cols = column_edit(&book, 0, 2, 2, true).unwrap();
        cols.swap(&mut book).unwrap();
        assert_eq!(
            book.workbook.worksheets[0].merged_cells,
            [
                MergedCell {
                    width: 4,
                    ..before[0]
                },
                MergedCell {
                    column: 6,
                    ..before[1]
                },
                MergedCell {
                    width: 3,
                    ..before[2]
                }
            ]
        );
        cols.swap(&mut book).unwrap();

        let (mut rows, _) = selected_row_deletion(&book, 0, 7, 7).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].merged_cells, [before[0]]);
        rows.swap(&mut book).unwrap();
        let mut cols = column_edit(&book, 0, 2, 3, false).unwrap();
        cols.swap(&mut book).unwrap();
        assert_eq!(
            book.workbook.worksheets[0].merged_cells,
            [
                MergedCell {
                    width: 1,
                    ..before[0]
                },
                MergedCell {
                    column: 3,
                    ..before[1]
                }
            ]
        );
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "Cabeçalho");
        cols.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].merged_cells, before);

        let last_col = crate::formula_rows::LAST_COLUMN;
        book.merge_cells(&Area {
            sheet: 0,
            row: LAST_ROW - 1,
            column: last_col - 1,
            width: 2,
            height: 2,
        })
        .unwrap();
        assert!(insertion(&book, 0, 1, 1).is_err());
        assert!(column_edit(&book, 0, 1, 1, true).is_err());
    }

    #[test]
    fn adding_the_first_record_updates_an_empty_filtered_table() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "ID\tEstado\n1\tApagar\n2\tApagar")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        let (filter, visible) = book
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap()
            .unwrap();
        book.workbook.worksheets[0].links.insert(
            (2, 1),
            Link::Internal {
                location: "Planilha1!B2".into(),
                tooltip: None,
            },
        );
        let mut deletion =
            deletion_with_filter(&book, &filter, &visible, Scope::Table, true).unwrap();
        deletion.swap(&mut book).unwrap();
        assert!(book.workbook.worksheets[0].links.is_empty());
        assert!(book.saved_view(0).unwrap().1.is_empty());
        let mut edit = book.edit_value(0, 2, 1, "7".into()).unwrap().unwrap();
        assert!(edit.changed_table_view());
        assert_eq!(book.saved_view(0).unwrap().1, [2]);
        edit.swap(&mut book);
        assert!(book.saved_view(0).unwrap().1.is_empty());
    }

    #[test]
    fn print_area_edits_preserve_titles_and_existing_ranges_through_undo_and_save() {
        let mut book = blank();
        let name = "Resumo d'abril";
        book.add_sheet(name).unwrap();
        let layout = book.print_layouts.entry(1).or_default();
        layout
            .ranges
            .read(
                "_xlnm.Print_Area",
                "'Resumo d''abril'!$A$1:$B$2,'Resumo d''abril'!$E$5:$F$6",
                name,
            )
            .unwrap();
        layout
            .ranges
            .read("_xlnm.Print_Titles", "'Resumo d''abril'!$1:$2", name)
            .unwrap();
        let selection = GridRange::between((2, 2), (4, 4));
        let mut edit = book.edit_print_area(1, Some(selection)).unwrap().unwrap();
        assert_eq!(book.print_area_reference(1).as_deref(), Some("$B$2:$D$4"));
        assert!(book.edit_print_area(1, Some(selection)).unwrap().is_none());
        edit.swap(&mut book).unwrap();
        assert_eq!(
            book.print_area_reference(1).as_deref(),
            Some("$A$1:$B$2, $E$5:$F$6")
        );
        edit.swap(&mut book).unwrap();

        let mut clear = book.edit_print_area(1, None).unwrap().unwrap();
        assert_eq!(book.print_settings(1), Some((false, true)));
        clear.swap(&mut book).unwrap();
        book.edit_print_area(0, Some(selection)).unwrap();
        book.edit_print_area(0, None).unwrap();
        assert!(book.print_settings(0).is_none());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("area-de-impressao.xlsx");
        save(&book, &path).unwrap();
        let (opened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(opened.print_area_reference(1).as_deref(), Some("$B$2:$D$4"));
        assert_eq!(opened.print_settings(1), Some((true, true)));
        assert_eq!(opened.print_area_reference(0), None);
    }

    #[test]
    fn print_titles_roundtrip_for_one_sheet_and_preserve_the_area_and_breaks() {
        let mut book = blank();
        let sheet = 1;
        book.add_sheet("Janeiro, d'abril").unwrap();
        let area = GridRange::between((2, 2), (10, 5));
        book.edit_print_area(sheet, Some(area)).unwrap();
        book.edit_page_breaks(sheet, area, PageBreakAction::Insert)
            .unwrap();
        let mut edit = book
            .edit_print_titles(sheet, "C4:D2", "c : a")
            .unwrap()
            .unwrap();
        let expected = ["$2:$4".to_owned(), "$A:$C".to_owned()];
        assert_eq!(book.print_title_references(sheet), Some(expected.clone()));
        assert!(
            book.edit_print_titles(sheet, "$2:$4", "$A:$C")
                .unwrap()
                .is_none()
        );
        assert!(book.edit_print_titles(sheet, "8", "A,XFD").is_err());
        assert!(book.edit_print_titles(sheet, "0:1", "B").is_err());
        assert_eq!(book.print_title_references(sheet), Some(expected.clone()));
        edit.swap(&mut book).unwrap();
        assert_eq!(book.print_title_references(sheet), Some(Default::default()));
        edit.swap(&mut book).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("titulos.xlsx");
        save(&book, &path).unwrap();
        let (mut opened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(opened.print_title_references(0), Some(Default::default()));
        assert_eq!(opened.print_title_references(sheet), Some(expected.clone()));
        assert_eq!(
            opened.print_area_reference(sheet).as_deref(),
            Some("$B$2:$E$10")
        );
        assert_eq!(opened.page_breaks(sheet), book.page_breaks(sheet));
        let mut clear = opened.edit_print_titles(sheet, "", "xFd").unwrap().unwrap();
        assert_eq!(
            opened.print_title_references(sheet),
            Some(["".into(), "$XFD:$XFD".into()])
        );
        clear.swap(&mut opened).unwrap();
        assert_eq!(opened.print_title_references(sheet), Some(expected));
        opened.edit_print_titles(sheet, "", "").unwrap().unwrap();
        save(&opened, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            reopened.print_title_references(sheet),
            Some(Default::default())
        );
        assert_eq!(reopened.print_settings(sheet), Some((true, false)));
    }

    #[test]
    fn page_setup_keeps_printer_settings_and_other_print_controls_through_history_and_save() {
        let mut book = blank();
        book.workbook.worksheets[0].show_grid_lines = false;
        book.add_sheet("Resumo").unwrap();
        book.edit_print_area(0, Some(GridRange::between((1, 1), (35, 12))))
            .unwrap();
        book.edit_print_titles(0, "1", "B").unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((20, 2), (20, 2)),
            PageBreakAction::Insert,
        )
        .unwrap();
        let layout = book.print_layouts.get_mut(&0).unwrap();
        layout.elements.read("pageSetup", r#"<pageSetup paperWidth="9in" paperHeight="12in" orientation="portrait" scale="85" r:id="rIdRustcelPrinter"/>"#.into()).unwrap();
        layout
            .elements
            .read(
                "headerFooter",
                r#"<headerFooter><oddHeader>&amp;LConferência</oddHeader></headerFooter>"#.into(),
            )
            .unwrap();
        layout.printer = Some(vec![1, 2, 3]);
        let original = book.page_settings(0);
        assert_eq!(original.paper, PagePaper::Custom);
        let orientation_only = PageSettings {
            orientation: PageOrientation::Landscape,
            ..original
        };
        let mut orientation = book
            .edit_page_settings(0, orientation_only)
            .unwrap()
            .unwrap();
        assert!(
            book.print_layouts[&0]
                .elements
                .render()
                .contains("paperWidth=\"9in\"")
        );
        orientation.swap(&mut book).unwrap();

        let settings = PageSettings {
            orientation: PageOrientation::Landscape,
            paper: PagePaper::Standard(9),
            margins: PageMargins {
                left: 0.5,
                right: 0.4,
                top: 0.6,
                bottom: 0.7,
                header: 0.2,
                footer: 0.25,
            },
            center_horizontally: true,
            center_vertically: true,
            print_grid_lines: true,
            print_headings: true,
            ..original
        };
        let mut edit = book.edit_page_settings(0, settings).unwrap().unwrap();
        assert!(book.edit_page_settings(0, settings).unwrap().is_none());
        let invalid = PageSettings {
            margins: PageMargins {
                left: f64::NAN,
                ..settings.margins
            },
            ..settings
        };
        assert!(book.edit_page_settings(0, invalid).is_err());
        assert_eq!(book.page_settings(0), settings);
        edit.swap(&mut book).unwrap();
        assert_eq!(book.page_settings(0), original);
        edit.swap(&mut book).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("configurar-pagina.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(reopened.page_settings(0), settings);
        assert_eq!(reopened.page_settings(1), PageSettings::default());
        assert!(!reopened.workbook.worksheets[0].show_grid_lines);
        assert_eq!(
            reopened.print_area_reference(0).as_deref(),
            Some("$A$1:$L$35")
        );
        assert_eq!(
            reopened.print_title_references(0),
            Some(["$1:$1".into(), "$B:$B".into()])
        );
        assert_eq!(reopened.page_breaks(0), book.page_breaks(0));
        let layout = &reopened.print_layouts[&0];
        assert_eq!(layout.printer.as_deref(), Some(&[1, 2, 3][..]));
        let xml = layout.elements.render();
        assert!(xml.contains("scale=\"85\""));
        assert!(!xml.contains("paperWidth"));
        assert!(xml.contains("<oddHeader>&amp;LConferência</oddHeader>"));
        let next = PageSettings {
            print_grid_lines: false,
            ..settings
        };
        reopened.edit_page_settings(0, next).unwrap().unwrap();
        assert_eq!(reopened.page_settings(0), next);
    }

    #[test]
    fn output_options_roundtrip_and_restore_automatic_page_numbering() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.set_user_input(1, 2, 1, "=1/0".into()).unwrap();
        let original = book.page_settings(1);
        let mut header = HeaderFooterSettings::default();
        header.regular.footer.center = "Página &P de &N".into();
        let custom = PageSettings {
            first_page_number: Some(7),
            page_order: PrintPageOrder::OverThenDown,
            cell_errors: PrintCellErrors::NotAvailable,
            black_and_white: true,
            draft: true,
            ..original
        };
        let mut edit = book
            .edit_print_configuration(1, custom, Some(&header))
            .unwrap()
            .unwrap();
        edit.swap(&mut book).unwrap();
        assert_eq!(book.page_settings(1), original);
        edit.swap(&mut book).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opcoes.xlsx");
        save(&book, &path).unwrap();
        let (mut opened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(opened.page_settings(0), PageSettings::default());
        assert_eq!(opened.page_settings(1), custom);
        assert_eq!(opened.print_header_footer(1).unwrap(), header);
        assert_eq!(opened.get_formatted_cell_value(1, 2, 1).unwrap(), "#DIV/0!");

        for cell_errors in [
            PrintCellErrors::Displayed,
            PrintCellErrors::Blank,
            PrintCellErrors::Dash,
        ] {
            let next = PageSettings {
                first_page_number: None,
                cell_errors,
                ..custom
            };
            opened.edit_page_settings(1, next).unwrap();
            save(&opened, &path).unwrap();
            let (reopened, limits) = open(&path).unwrap();
            assert!(limits.is_empty());
            assert_eq!(reopened.page_settings(1), next);
            let xml = reopened.print_layouts[&1].elements.render();
            assert!(!xml.contains("useFirstPageNumber"));
            assert!(xml.contains("firstPageNumber=\"7\""));
        }
        let negative = PageSettings {
            first_page_number: Some(-2),
            ..custom
        };
        opened.edit_page_settings(1, negative).unwrap();
        assert_eq!(opened.page_settings(1), negative);
        assert!(
            opened.print_layouts[&1]
                .elements
                .render()
                .contains("firstPageNumber=\"4294967294\"")
        );
    }

    #[test]
    fn header_footer_and_other_print_settings_roundtrip_as_one_history_edit() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.edit_print_titles(1, "1", "A").unwrap();
        let original = book.page_settings(1);
        let page = PageSettings {
            orientation: PageOrientation::Landscape,
            ..original
        };
        let mut header = HeaderFooterSettings {
            different_first: true,
            different_even: true,
            align_with_margins: false,
            ..HeaderFooterSettings::default()
        };
        header.first.header.center = "Capa".into();
        header.even.footer.left = "Par &P".into();
        header.regular.header.left = "A && B".into();
        header.regular.footer.right = "Página &P de &N".into();
        let mut edit = book
            .edit_print_configuration(1, page, Some(&header))
            .unwrap()
            .unwrap();
        assert!(
            book.edit_print_configuration(1, page, Some(&header))
                .unwrap()
                .is_none()
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(book.page_settings(1), original);
        assert_eq!(
            book.print_header_footer(1).unwrap(),
            HeaderFooterSettings::default()
        );
        edit.swap(&mut book).unwrap();

        let mut invalid = header.clone();
        invalid.even.header.left = "X".repeat(254);
        assert!(
            book.edit_print_configuration(1, original, Some(&invalid))
                .is_err()
        );
        assert_eq!(book.page_settings(1), page);
        assert_eq!(book.print_header_footer(1).unwrap(), header);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cabecalho-rodape.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            reopened.print_header_footer(0).unwrap(),
            HeaderFooterSettings::default()
        );
        assert_eq!(reopened.print_header_footer(1).unwrap(), header);
        assert_eq!(reopened.page_settings(1), page);
        assert_eq!(
            reopened.print_title_references(1),
            Some(["$1:$1".into(), "$A:$A".into()])
        );
    }

    #[test]
    fn print_scaling_roundtrips_both_modes_without_losing_manual_breaks() {
        let mut book = blank();
        let location = GridRange::between((10, 1), (10, 1));
        book.edit_page_breaks(0, location, PageBreakAction::Insert)
            .unwrap();
        book.edit_print_titles(0, "1", "").unwrap();
        let layout = book.print_layouts.get_mut(&0).unwrap();
        let fit_properties = r#"<pageSetUpPr autoPageBreaks="0" fitToPage="true"/>"#;
        layout
            .elements
            .read("pageSetUpPr", fit_properties.into())
            .unwrap();
        layout
            .elements
            .read(
                "pageSetup",
                r#"<pageSetup scale="85" fitToHeight="0" orientation="landscape"/>"#.into(),
            )
            .unwrap();
        let fitted = book.page_settings(0);
        assert_eq!(
            fitted.scale,
            PrintScale {
                mode: PrintScaleMode::FitPages,
                percentage: 85,
                width: 1,
                height: 0
            }
        );
        let fixed = PageSettings {
            scale: PrintScale {
                mode: PrintScaleMode::Percentage,
                percentage: 125,
                ..fitted.scale
            },
            ..fitted
        };
        let mut edit = book.edit_page_settings(0, fixed).unwrap().unwrap();
        assert_eq!(book.page_settings(0), fixed);
        assert_eq!(
            book.print_layouts[&0].elements.render_sheet_properties(),
            r#"<pageSetUpPr autoPageBreaks="0"/>"#
        );
        assert!(
            book.edit_page_settings(
                0,
                PageSettings {
                    scale: PrintScale {
                        percentage: 9,
                        ..fixed.scale
                    },
                    ..fixed
                }
            )
            .is_err()
        );
        edit.swap(&mut book).unwrap();
        assert!(book.print_fits_to_pages(0));
        assert_eq!(
            book.print_layouts[&0].elements.render_sheet_properties(),
            fit_properties
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ajustar-a-paginas.xlsx");
        for expected in [fitted, fixed] {
            save(&book, &path).unwrap();
            let (reopened, limits) = open(&path).unwrap();
            assert!(limits.is_empty());
            assert_eq!(reopened.page_settings(0), expected);
            assert_eq!(reopened.page_breaks(0).0[0].before, 10);
            assert!(reopened.page_breaks(0).0[0].manual);
            assert_eq!(
                reopened.print_title_references(0),
                Some(["$1:$1".into(), "".into()])
            );
            edit.swap(&mut book).unwrap();
        }
    }

    #[test]
    fn saved_xlsx_omits_an_absent_creation_date_from_core_properties() {
        let mut book = blank();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("propriedades.xlsx");
        let read_properties = || {
            let file = File::open(&path).unwrap();
            let mut zip = zip::ZipArchive::new(file).unwrap();
            let mut properties = String::new();
            zip.by_name("docProps/core.xml")
                .unwrap()
                .read_to_string(&mut properties)
                .unwrap();
            properties
        };
        book.workbook.metadata.created = "2026-12-03T06:00:00Z".into();
        save(&book, &path).unwrap();
        assert!(read_properties().contains("2026-12-03T06:00:00Z</dcterms:created>"));

        book.workbook.metadata.created.clear();
        book.edit_print_titles(0, "1", "A").unwrap().unwrap();
        save(&book, &path).unwrap();
        let properties = read_properties();
        assert!(!properties.contains("dcterms:created"));
        assert!(properties.contains("dcterms:modified"));
        let (opened, limits) = open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            opened.print_title_references(0),
            Some(["$1:$1".into(), "$A:$A".into()])
        );
    }

    #[test]
    fn undo_and_redo_restore_print_ranges_after_filter_deletion() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tEstado\n1\tApagar\n2\tManter\n3\tApagar\n4\tManter",
        )
        .unwrap();
        let mut layout = SavedPrintLayout::default();
        let titles = "_xlnm.Print_Titles";
        let area = "_xlnm.Print_Area";
        layout
            .ranges
            .read(area, "Planilha1!$A$1:$B$5", "Planilha1")
            .unwrap();
        layout
            .ranges
            .read(titles, "Planilha1!$A:$B,Planilha1!$1:$2", "Planilha1")
            .unwrap();
        let original = layout.ranges.clone();
        book.print_layouts.insert(0, layout);
        let target = book.filter_target(0, 1, 2).unwrap();
        let (filter, visible) = book
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap()
            .unwrap();
        let mut edit = deletion_with_filter(&book, &filter, &visible, Scope::Sheet, true).unwrap();
        let mut expected = PrintRanges::default();
        expected
            .read(area, "Planilha1!$A$1:$B$3", "Planilha1")
            .unwrap();
        expected
            .read(titles, "Planilha1!$A:$B,Planilha1!$1:$1", "Planilha1")
            .unwrap();
        for _ in 0..2 {
            edit.swap(&mut book).unwrap();
            assert!(book.print_layouts[&0].ranges == expected);
            edit.swap(&mut book).unwrap();
            assert!(book.print_layouts[&0].ranges == original);
        }
    }

    #[test]
    fn worksheet_stream_flushes_blocks_and_propagates_write_errors() {
        struct LimitedWriter {
            written: usize,
        }

        impl std::io::Write for LimitedWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.written + bytes.len() > 80_000 {
                    return Err(std::io::Error::other("test write limit"));
                }
                self.written += bytes.len();
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut book = blank();
        for row in 1..=4000 {
            book.update_cell_with_number(0, row, 1, f64::from(row))
                .unwrap();
        }
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let mut destination = LimitedWriter { written: 0 };
        let result = export::write_xlsx_parts_streamed(&book, &mut archive, |_, _, part| {
            if let export::XlsxPart::Worksheet(sheet) = part {
                sheet.write_to(&mut destination)?;
            }
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("test write limit"));
        assert!(destination.written > 64 * 1024);

        let path = tempfile::tempdir().unwrap();
        let filename = path.path().join("rows.xlsx");
        save(&book, &filename).unwrap();
        let (reopened, limitations) = open(&filename).unwrap();
        assert!(limitations.is_empty());
        for row in 1..=4000 {
            assert_eq!(
                reopened.get_cell_value_by_index(0, row, 1).unwrap(),
                CellValue::Number(f64::from(row)),
            );
        }
    }

    #[test]
    fn direct_save_keeps_a_file_changed_during_xlsx_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Concorrência.xlsx");
        let book = blank();
        save(&book, &path).unwrap();
        let expected = FileRevision::read(&path).unwrap();
        let external = b"conteudo gravado por outro editor";
        let outcome = save_with_revision(&book, &path, Some(expected), |step| {
            if step == SaveProgress::Persisting {
                fs::write(&path, external).unwrap();
            }
        });
        assert!(outcome.unwrap_err().contains("O XLSX mudou"));
        assert_eq!(fs::read(path).unwrap(), external);
    }

    #[test]
    fn reports_saving_each_sheet_before_persisting_the_xlsx() {
        let folder = tempfile::tempdir().unwrap();
        let mut book = blank();
        book.add_sheet("Detalhes").unwrap();
        book.update_cell_with_number(1, 2, 2, 42.).unwrap();
        let expected = [
            SaveProgress::Preparing,
            SaveProgress::Writing {
                completed: 0,
                total: 2,
            },
            SaveProgress::Writing {
                completed: 1,
                total: 2,
            },
            SaveProgress::Writing {
                completed: 2,
                total: 2,
            },
            SaveProgress::Persisting,
        ];
        for name in ["simples", "com_zoom"] {
            if name == "com_zoom" {
                book.set_sheet_zoom(1, 85).unwrap();
            }
            let path = folder.path().join(format!("{name}.xlsx"));
            let mut stages = Vec::new();
            save_with_progress(&book, &path, |progress| stages.push(progress)).unwrap();
            assert_eq!(stages, expected);
            let (saved, limits) = open(&path).unwrap();
            assert!(limits.is_empty());
            assert_eq!(
                saved.get_cell_value_by_index(1, 2, 2).unwrap(),
                CellValue::Number(42.)
            );
            assert_eq!(saved.sheet_zoom(1), book.sheet_zoom(1));
        }
    }

    #[test]
    fn saves_repeated_formulas_with_their_own_coordinates_and_results() {
        use std::io::Read;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("formulas-repetidas.xlsx");
        let mut workbook = blank();
        workbook.set_language("en").unwrap();
        workbook.set_locale("en").unwrap();
        workbook.update_cell_with_number(0, 1, 1, 10.).unwrap();
        workbook.update_cell_with_number(0, 7, 2, 42.).unwrap();
        let formula_rows = (2..=6).chain(8..=11);
        for (index, row) in formula_rows.clone().enumerate() {
            workbook
                .update_cell_with_number(0, row, 1, (index % 4) as f64)
                .unwrap();
            let formula =
                format!(r#"=IF(A{row}=0,"A&B",IF(A{row}=1,TRUE(),IF(A{row}=2,1/0,A{row}+$A$1)))"#);
            workbook
                .update_cell_with_formula(0, row, 2, formula)
                .unwrap();
        }
        for row in 2..=6 {
            workbook
                .update_cell_with_formula(0, row, 3, "=A2+".into())
                .unwrap();
        }
        workbook.evaluate();
        save(&workbook, &path).unwrap();

        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        for row in formula_rows.clone() {
            assert!(xml.contains(&format!("<f>IF(A{row}=0,")), "{xml}");
        }
        assert!(!xml.contains(r#"<f t="shared""#));
        assert!(xml.contains(r#"<c r="B3" t="b"><f>IF(A3"#));
        assert!(xml.contains(r#"<c r="B4" t="e"><f>IF(A4"#));
        assert!(xml.contains(r#"<c r="B6" t="str"><f>IF(A6"#));
        assert!(xml.contains(r#"<c r="B7"><v>42</v></c>"#));
        assert!(xml.contains(r#"<c r="C3" t="e"><f>A2+</f>"#), "{xml}");
        drop(zip);

        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        reopened.set_language("en").unwrap();
        reopened.set_locale("en").unwrap();
        for row in formula_rows {
            assert_eq!(
                reopened.get_cell_formula(0, row, 2),
                workbook.get_cell_formula(0, row, 2)
            );
            assert_eq!(
                reopened.get_formatted_cell_value(0, row, 2),
                workbook.get_formatted_cell_value(0, row, 2)
            );
        }
    }

    #[test]
    fn show_formulas_uses_the_native_worksheet_view_with_values_intact() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "7\t=A1*6\n'=A1*6").unwrap();
        book.set_sheet_headings(0, false).unwrap();
        book.set_sheet_zoom(0, 130).unwrap();
        book.workbook
            .worksheet_mut(0)
            .unwrap()
            .set_column_width(2, 77.)
            .unwrap();
        let actual_width = book
            .workbook
            .worksheet(0)
            .unwrap()
            .get_actual_column_width(2)
            .unwrap();
        assert!(book.shown_formula(0, 1, 2).is_none());
        assert!(!book.set_sheet_show_formulas(0, true).unwrap());
        assert_eq!(book.shown_formula(0, 1, 2).as_deref(), Some("=A1*6"));
        assert!(book.shown_formula(0, 1, 1).is_none());
        assert!(book.shown_formula(0, 2, 1).is_none());
        assert!(!book.sheet_shows_formulas(1));
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("Mostrar fórmulas.xlsx");
        save(&book, &file).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&file).unwrap()).unwrap();
        for (number, expected) in [(1, true), (2, false)] {
            let mut xml = String::new();
            archive
                .by_name(&format!("xl/worksheets/sheet{number}.xml"))
                .unwrap()
                .read_to_string(&mut xml)
                .unwrap();
            assert_eq!(xml.contains(r#"showFormulas="1""#), expected);
        }
        let (mut reopened, limits) = open(&file).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(reopened.shown_formula(0, 1, 2).as_deref(), Some("=A1*6"));
        assert!(!reopened.sheet_headings(0));
        assert_eq!(reopened.sheet_zoom(0), 130);
        assert_eq!(
            reopened.get_cell_value_by_index(0, 1, 2).unwrap(),
            CellValue::Number(42.)
        );
        assert!(
            (reopened
                .workbook
                .worksheet(0)
                .unwrap()
                .get_actual_column_width(2)
                .unwrap()
                - actual_width)
                .abs()
                < 0.01
        );
        assert!(reopened.set_sheet_show_formulas(0, false).unwrap());
        assert!(reopened.shown_formula(0, 1, 2).is_none());
        assert!(!reopened.sheet_headings(0));
    }

    #[test]
    fn saves_and_reopens_cross_sheet_formula() {
        let mut model = blank();
        model.add_sheet("Resumo").unwrap();
        model.update_cell_with_number(0, 2, 1, 12.0).unwrap();
        model
            .set_user_input(1, 1, 1, "=Planilha1!A2*2".into())
            .unwrap();
        model.evaluate();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Formula.xlsx");
        save(&model, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 1).unwrap(), "24");
        reopened.update_cell_with_number(0, 2, 1, 15.0).unwrap();
        reopened.evaluate();
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 1).unwrap(), "30");
    }

    #[test]
    fn opening_uses_worksheet_metadata_without_interpreting_cell_text_as_markup() {
        let folder = tempfile::tempdir().unwrap();
        let seed = folder.path().join("Base.xlsx");
        let input = folder.path().join("Planilha.xlsx");
        let copied = folder.path().join("Copia.xlsx");
        save(&blank(), &seed).unwrap();
        let mut source = zip::ZipArchive::new(File::open(seed).unwrap()).unwrap();
        let mut dest = zip::ZipWriter::new(File::create(&input).unwrap());
        use std::io::Write as _;
        const SHEET: &str = "xl/worksheets/sheet1.xml";
        for index in 0..source.len() {
            let part = source.by_index(index).unwrap();
            if part.name().unwrap() == SHEET {
                dest.start_file(SHEET, zip::write::SimpleFileOptions::default())
                    .unwrap();
                dest.write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:s="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <dimension ref="A1:B3"/>
  <sheetViews><sheetView workbookViewId="0"><pane xSplit="1" ySplit="1" topLeftCell="B2" state="frozen"/></sheetView></sheetViews>
  <s:sheetData>
    <row r="1"><c r="B1" t="inlineStr"><is><t><![CDATA[Texto </s:sheetData> <sheetProtection/>]]></t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>Manter</t></is></c></row>
    <row r="3" hidden="1"><c r="A3" t="inlineStr"><is><t>Excluir</t></is></c></row>
  </s:sheetData>
  <autoFilter ref="A1:B3"><filterColumn colId="0"><filters><filter val="Manter"/></filters></filterColumn></autoFilter>
  <headerFooter><oddFooter><![CDATA[Texto </s:sheetData>]]></oddFooter></headerFooter>
</worksheet>"#).unwrap();
            } else {
                dest.raw_copy_file(part).unwrap();
            }
        }
        dest.finish().unwrap();
        let verify = |path: &Path| {
            let (book, limitations) = open(path).unwrap();
            assert!(limitations.is_empty(), "{limitations:?}");
            assert_eq!(
                book.get_formatted_cell_value(0, 1, 2).unwrap(),
                "Texto </s:sheetData> <sheetProtection/>"
            );
            assert_eq!(book.saved_view(0).unwrap().1, [2]);
            let worksheet = book.workbook.worksheet(0).unwrap();
            assert_eq!((worksheet.frozen_rows, worksheet.frozen_columns), (1, 1));
            assert!(
                book.print_layouts[&0]
                    .elements
                    .render()
                    .contains("Texto </s:sheetData>")
            );
            book
        };
        save(&verify(&input), &copied).unwrap();
        verify(&copied);
    }

    #[test]
    fn keeps_hidden_records_and_supports_undo() {
        let mut model = blank();
        for row in 2..=5 {
            model
                .update_cell_with_text(0, row, 1, if row % 2 == 0 { "Excluir" } else { "Manter" })
                .unwrap();
            model
                .update_cell_with_number(0, row, 8, row as f64)
                .unwrap();
        }
        let filter = Filter {
            sheet: 0,
            column: 1,
            value: "excluir".into(),
            first: 2,
            last: 5,
        };
        let selected = filter.visible(&model);
        assert_eq!(selected, [2, 4]);
        let mut edit = deletion(&model, &filter, &selected, Scope::Sheet).unwrap();
        edit.swap(&mut model).unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 8).unwrap(), "3");
        assert_eq!(model.get_formatted_cell_value(0, 3, 8).unwrap(), "5");
        edit.swap(&mut model).unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 8).unwrap(), "2");
    }
}
#[test]
fn whole_row_and_column_edits_move_frozen_boundaries_and_undo() {
    let mut book = blank();
    book.set_frozen_rows(0, 3).unwrap();
    book.set_frozen_columns(0, 3).unwrap();
    let (mut delete_rows, _) = selected_row_deletion(&book, 0, 2, 2).unwrap();
    delete_rows.swap(&mut book).unwrap();
    let mut delete_columns = column_edit(&book, 0, 2, 2, false).unwrap();
    delete_columns.swap(&mut book).unwrap();
    assert_eq!(book.get_frozen_rows_count(0), Ok(2));
    assert_eq!(book.get_frozen_columns_count(0), Ok(2));
    let mut insert_rows = insertion(&book, 0, 2, 2).unwrap();
    insert_rows.swap(&mut book).unwrap();
    let mut insert_columns = column_edit(&book, 0, 2, 2, true).unwrap();
    insert_columns.swap(&mut book).unwrap();
    assert_eq!(book.get_frozen_rows_count(0), Ok(3));
    assert_eq!(book.get_frozen_columns_count(0), Ok(3));
    insert_columns.swap(&mut book).unwrap();
    insert_rows.swap(&mut book).unwrap();
    assert_eq!(book.get_frozen_rows_count(0), Ok(2));
    assert_eq!(book.get_frozen_columns_count(0), Ok(2));
    delete_columns.swap(&mut book).unwrap();
    delete_rows.swap(&mut book).unwrap();
    assert_eq!(book.get_frozen_rows_count(0), Ok(3));
    assert_eq!(book.get_frozen_columns_count(0), Ok(3));
}
