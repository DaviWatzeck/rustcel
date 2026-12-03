#![cfg_attr(not(test), windows_subsystem = "windows")]
mod advanced_filter_ui;
mod busy_view;
mod cell_editor;
mod conditional_ui;
mod consolidate_ui;
mod data_table_ui;
mod duplicates_ui;
mod filter_ui;
mod find_ui;
mod format_ui;
mod formula_audit_ui;
mod formula_errors_ui;
mod formula_evaluation_ui;
mod formula_names_ui;
mod go_to;
mod goal_seek_ui;
mod header_footer_ui;
mod mascot;
mod names_ui;
mod page_break_ui;
mod page_setup_ui;
mod print_preview_ui;
mod print_titles_ui;
#[cfg(all(test, windows))]
mod responsiveness_bench;
mod save_dialog;
mod scenarios_ui;
mod selection_names_ui;
mod selection_summary;
mod series_ui;
mod sort_ui;
mod startup;
mod subtotal_ui;
mod text_columns_ui;
mod text_export_ui;
mod text_import_ui;
mod ui_preferences;
mod validation_ui;
mod watch_ui;
mod workspace_ui;

use cell_editor::{
    AfterEdit, CellEditor, EditorCommand, EditorOrigin, EditorSelection, EditorStart,
    SelectedReference,
};
use conditional_ui::{ConditionalAction, ConditionalDialog, HighlightMode};
use duplicates_ui::{DuplicatesAction, DuplicatesDialog};
use eframe::egui::{
    self, Align, Color32, Key, Layout, RichText, ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use find_ui::{FindDialog, SearchAction, SearchIntent};
use format_ui::{FormatAction, FormatDialog};
use formula_names_ui::FormulaNames;
use ironcalc::base::{
    expressions::{types::CellReferenceIndex, utils::number_to_column},
    formula_steps::FormulaSteps,
    types::{Color, SheetState},
    worksheet::NavigationDirection,
};
use names_ui::NamesDialog;
use rustcel::grid_style::{
    self, CellAppearance, CellKind, FILTER_ARROW_SPACE, GridCell, RowHeights, VisibleMerges,
};
use rustcel::{
    book::{
        self, BlockEdit, Book, ClipboardBlock, ColumnEdit, ConditionalEdit, CreateTableEdit,
        DefinedNameEdit, Dimension, DimensionEdit, FileRevision, FillDirection, Filter, FilterEdit,
        FilterTarget, FilterUpdate, GridRange, ListValidationEdit, MergeAction, MergeEdit,
        MergeOutcome, PageBreakAction, PageBreakEdit, PageSettingsEdit, PrintRangesEdit, RowEdit,
        RowVisibilityEdit, Scope, SearchAddress, SearchEdit, SheetPosition, SortAppearance,
        SortEdit, SortLevel, SortTarget, StyleEdit, TabAction, TabEdit, TextColumnsPlan,
        TotalFunction, TotalsEdit, TotalsInfo, ValidationConfirmation, ValueEntry,
    },
    filter::{
        DynamicFilter, FilterCondition, FilterData, FilterOperator, FilterSelection, RankFilter,
        TextCondition, TextFilterOperator,
    },
    filter_picker::FilterPicker,
};
use selection_names_ui::SelectionNamesDialog;
use series_ui::{SeriesAction, SeriesDialog};
use sort_ui::SortDialog;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};
use text_columns_ui::{SplitAction, SplitDialog};
use ui_preferences::{Preferences, RecentAction};
use validation_ui::{
    ChoiceAction, ChoiceAnchor, ValidationAction, ValidationDialog, ValidationPicker,
};
use workspace_ui::{
    CHROME, CHROME_LINE, Commands, HEADER, Icon, MUTED, Ribbon, SCROLL_THUMB, TABLE_HEADER,
    TABLE_STRIPE, band,
};

const INK: Color32 = Color32::from_gray(36);
const ACCENT: Color32 = Color32::from_rgb(167, 68, 18);
const ACCENT_BG: Color32 = Color32::from_rgb(250, 231, 218);
const LINE: Color32 = Color32::from_gray(219);
const PAPER: Color32 = Color32::from_gray(244);
const ROW: f32 = grid_style::DEFAULT_ROW_PIXELS;
const COL: f32 = 124.;
const ROW_HEADER_WIDTH: f32 = 40.;
const COLUMN_HEADER_HEIGHT: f32 = 22.;
const FORMULA_BAR_DEFAULT_HEIGHT: f32 = 64.;
const FORMULA_BAR_MIN_HEIGHT: f32 = 36.;
const REFERENCE_COLOR: Color32 = Color32::from_rgb(105, 78, 144);
const UNDO_LIMIT: usize = 100;

enum Finished {
    Opened(Book, PathBuf, Vec<String>, Option<FileRevision>),
    Filtered(Book, book::Result<FilterUpdate>),
    AdvancedOptions(Book, book::Result<book::AdvancedFilterOptions>),
    AdvancedFiltered(Book, book::Result<AdvancedOutcome>),
    ConsolidationPrepared(Book, book::Result<book::ConsolidationPlan>),
    ConsolidationApplied(Book, book::Result<(BlockEdit, GridRange)>),
    GoalSearched(Book, book::Result<book::GoalSeekPlan>),
    GoalApplied(Book, book::Result<(BlockEdit, GridRange)>),
    DataTablePrepared(Book, book::Result<book::DataTablePlan>),
    DataTableChanged(Book, book::Result<(BlockEdit, GridRange)>, &'static str),
    FormulaAudited(Book, book::FormulaAudit, book::AuditStep),
    FormulaChecked(Book, u32, book::Result<Vec<SearchAddress>>),
    FormulaEvaluated(Book, CellReferenceIndex, bool, book::Result<FormulaSteps>),
    CalculationChanged(Book, book::CalculationOptions),
    Calculated(Book, Option<u32>, bool, book::Result<()>),
    TextPreview(
        Book,
        book::Result<(
            book::DelimitedSource,
            book::TextImportOptions,
            book::TextPreview,
        )>,
    ),
    TextPreviewUpdated(Book, book::Result<book::TextPreview>),
    TextImported(Book, book::Result<book::ImportedTextEdit>, u32),
    TextExported(Book, PathBuf, book::Result<book::TextExportReport>),
    PrintDocumentPrepared(Book, book::Result<book::PrintDocument>),
    PdfExported(Book, PathBuf, book::Result<usize>),
    #[cfg(windows)]
    PrintSubmitted(Book, book::Result<rustcel::native_print::PrintReport>),
    ScenarioChanged(Book, book::Result<book::ScenarioEdit>, &'static str),
    ScenarioSummary(Book, book::Result<TabEdit>, u32),
    SheetFiltersCleared(Book, book::Result<Option<book::FilterEdit>>),
    AutoFilter(Book, book::Result<(bool, FilterEdit)>),
    FilterValues(Book, book::Result<FilterPane>),
    FilterColors(Book, book::Result<filter_ui::ColorFilterDialog>),
    SortOptions(Book, book::Result<SortDialog>),
    SortAppearance(Book, sort_ui::AppearanceKey, book::Result<SortAppearance>),
    Sorted(Book, book::Result<SortEdit>, Instant),
    Styled(Book, book::Result<(StyleEdit, Option<GridRange>)>),
    ValidationPasted(Book, book::Result<(Option<ListValidationEdit>, GridRange)>),
    ValidationChecked(Book, u32, bool, book::Result<HashSet<(i32, i32)>>),
    TextColumns(Book, book::Result<TextColumnsPlan>),
    DuplicateOptions(Book, book::Result<DuplicatesDialog>),
    DuplicatesRemoved(Book, book::Result<book::DuplicateRemoval>),
    SeriesFilled(Book, book::Result<(BlockEdit, Option<GridRange>)>),
    Names(
        Book,
        book::Result<Option<DefinedNameEdit>>,
        &'static str,
        Option<usize>,
    ),
    SelectionNamesPreview(Book, book::Result<book::NamesFromSelection>),
    SelectionNamesApplied(Book, Option<DefinedNameEdit>, usize, usize),
    Conditional(
        Book,
        book::Result<Option<ConditionalEdit>>,
        &'static str,
        Option<ConditionalDialog>,
    ),
    Merged(Book, book::Result<MergeOutcome>, GridRange, MergeAction),
    ColumnFitted(Book, i32, book::Result<Option<f32>>),
    RowsFitted(Book, book::Result<Option<(DimensionEdit, usize)>>),
    ColumnWidthsPasted(Book, book::Result<Option<DimensionEdit>>),
    RowVisibility(Book, book::Result<Option<RowVisibilityEdit>>, i32, bool),
    OutlineChanged(Book, book::Result<Option<book::OutlineEdit>>),
    Found(Book, book::Result<Vec<SearchAddress>>, SearchIntent),
    SpecialSelected(Book, book::Result<book::CellAreas>, go_to::SpecialOptions),
    Replaced(Book, book::Result<SearchEdit>),
    TableOptions(Book, book::Result<TableDialog>),
    TableCreated(Book, book::Result<CreateTableEdit>),
    TotalsChanged(Book, book::Result<Option<TotalsEdit>>),
    SubtotalOptions(Book, book::Result<subtotal_ui::Dialog>),
    SubtotalsChanged(
        Book,
        book::Result<(SheetEdit, String)>,
        Option<(Filter, Vec<i32>)>,
    ),
    Tabs(Book, book::Result<Option<TabEdit>>, u32),
    SheetStructure(
        Book,
        book::Result<StructureResult>,
        StructureAxis,
        StructureAction,
        i32,
        Instant,
    ),
    Deleted(Book, book::Result<DeletedResult>, usize, Instant),
    Copied(Book, book::Result<ClipboardBlock>),
    BlockEdited(
        Book,
        book::Result<(BlockEdit, Option<GridRange>)>,
        &'static str,
    ),
    SelectionEntry(Book, book::Result<ValueEntry>, CellEditor),
    History(
        Book,
        HistoryEntry,
        bool,
        Option<(Filter, Vec<i32>)>,
        u32,
        Result<(), String>,
    ),
    Saved(
        Book,
        PathBuf,
        book::Result<Option<FileRevision>>,
        Option<WorkbookTransition>,
    ),
    Error(String),
}

enum AdvancedOutcome {
    InPlace(FilterUpdate),
    Copied(BlockEdit, GridRange),
    Review(advanced_filter_ui::CopyReview),
}

struct DeletedResult {
    edit: RowEdit,
    view: Option<(Filter, Vec<i32>)>,
    anchor: (i32, i32),
}

struct DeleteDialog {
    selected: DeletionRows,
    selection_only: bool,
    scope: Scope,
    keep_filter: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum DeletionRows {
    Span(Range<usize>),
    Exact(Vec<i32>),
}

impl DeletionRows {
    fn as_slice<'a>(&'a self, visible: &'a [i32]) -> &'a [i32] {
        match self {
            Self::Span(range) => visible.get(range.clone()).unwrap_or_default(),
            Self::Exact(rows) => rows,
        }
    }
}

struct MergeConfirmation {
    range: GridRange,
    action: MergeAction,
    discarded: usize,
}

struct WorkbookProgress<P> {
    filename: String,
    progress: Arc<Mutex<P>>,
    started: Instant,
}

impl<P> WorkbookProgress<P> {
    fn new(path: &std::path::Path, initial: P) -> Self {
        Self {
            filename: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            progress: Arc::new(Mutex::new(initial)),
            started: Instant::now(),
        }
    }
}

enum SheetEdit {
    Rows(RowEdit),
    Columns(ColumnEdit),
    Cells(BlockEdit),
    Sort(SortEdit),
    Style(StyleEdit),
    Conditional(ConditionalEdit),
    Validation(ListValidationEdit),
    Merge(MergeEdit),
    Search(SearchEdit),
    Table(CreateTableEdit),
    Totals(TotalsEdit),
    Subtotals(book::SubtotalEdit),
    Tabs(TabEdit),
    Scenario(book::ScenarioEdit),
    Filter(FilterEdit),
    RowVisibility(RowVisibilityEdit),
    Dimension(DimensionEdit),
    Outline(book::OutlineEdit),
    PrintRanges(PrintRangesEdit),
    PageSettings(PageSettingsEdit),
    PageBreaks(PageBreakEdit),
    Names(DefinedNameEdit),
    Watches(book::WatchEdit),
    FormulaErrors(book::FormulaErrorEdit),
    CalculationOptions(book::CalculationOptions),
    TextImported(book::ImportedTextEdit),
    Panes {
        sheet: usize,
        rows: i32,
        columns: i32,
    },
    View {
        sheet: u32,
        zoom: u16,
        grid_lines: bool,
    },
    Headings {
        sheet: u32,
        visible: bool,
    },
    ShowFormulas {
        sheet: u32,
        show: bool,
    },
    PageBreakView {
        sheet: u32,
        enabled: bool,
    },
}

impl SheetEdit {
    fn swap(&mut self, book: &mut Book) -> book::Result<()> {
        match self {
            Self::Rows(edit) => edit.swap(book),
            Self::Dimension(edit) => edit.swap(book),
            Self::Outline(edit) => edit.swap(book),
            Self::Subtotals(edit) => edit.swap(book),
            Self::PrintRanges(edit) => edit.swap(book),
            Self::PageSettings(edit) => edit.swap(book),
            Self::PageBreaks(edit) => edit.swap(book),
            Self::Names(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Watches(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::FormulaErrors(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::CalculationOptions(options) => {
                book.swap_calculation_options(options);
                Ok(())
            }
            Self::TextImported(edit) => edit.swap(book),
            Self::Columns(edit) => edit.swap(book),
            Self::Sort(edit) => edit.swap(book),
            Self::Tabs(edit) => edit.swap(book),
            Self::Scenario(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Totals(edit) => edit.swap(book),
            Self::Conditional(edit) => edit.swap(book),
            Self::Validation(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Style(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Merge(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Search(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Table(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Cells(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Filter(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::RowVisibility(edit) => {
                edit.swap(book);
                Ok(())
            }
            Self::Panes {
                sheet,
                rows,
                columns,
            } => {
                let worksheet = book
                    .workbook
                    .worksheets
                    .get_mut(*sheet)
                    .ok_or("A aba não existe.")?;
                std::mem::swap(rows, &mut worksheet.frozen_rows);
                std::mem::swap(columns, &mut worksheet.frozen_columns);
                Ok(())
            }
            Self::View {
                sheet,
                zoom,
                grid_lines,
            } => {
                let previous_zoom = book.sheet_zoom(*sheet);
                book.set_sheet_zoom(*sheet, *zoom)?;
                *zoom = previous_zoom;
                let worksheet = book.workbook.worksheet_mut(*sheet)?;
                std::mem::swap(grid_lines, &mut worksheet.show_grid_lines);
                Ok(())
            }
            Self::Headings { sheet, visible } => {
                *visible = book.set_sheet_headings(*sheet, *visible)?;
                Ok(())
            }
            Self::ShowFormulas { sheet, show } => {
                *show = book.set_sheet_show_formulas(*sheet, *show)?;
                Ok(())
            }
            Self::PageBreakView { sheet, enabled } => {
                *enabled = book.set_sheet_page_break_preview(*sheet, *enabled)?;
                Ok(())
            }
        }
    }
}

struct HistoryEntry {
    edit: SheetEdit,
    before: u64,
    after: u64,
}

#[derive(Default)]
struct EditHistory {
    undo: VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    current: u64,
    saved: u64,
    calculated_since_save: bool,
    next: u64,
}

impl EditHistory {
    fn is_dirty(&self) -> bool {
        self.current != self.saved || self.calculated_since_save
    }

    fn mark_saved(&mut self) {
        self.saved = self.current;
        self.calculated_since_save = false;
    }

    fn record(&mut self, edit: Option<SheetEdit>) {
        let before = self.current;
        self.next += 1;
        self.current = self.next;
        self.redo.clear();
        if let Some(edit) = edit {
            if self.undo.len() == UNDO_LIMIT {
                self.undo.pop_front();
            }
            self.undo.push_back(HistoryEntry {
                edit,
                before,
                after: self.current,
            });
        } else {
            // An operation without an inverse makes older edits unsafe to replay.
            self.undo.clear();
        }
    }

    fn available(&self, redo: bool) -> bool {
        if redo {
            !self.redo.is_empty()
        } else {
            !self.undo.is_empty()
        }
    }

    fn take(&mut self, redo: bool) -> Option<HistoryEntry> {
        if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }
    }

    fn finish(&mut self, entry: HistoryEntry, redo: bool, applied: bool) {
        if applied {
            self.current = if redo { entry.after } else { entry.before };
        }
        if redo == applied {
            self.undo.push_back(entry);
        } else {
            self.redo.push(entry);
        }
    }
}

fn clipboard_sequence() -> Option<u32> {
    #[cfg(windows)]
    {
        // This query does not open the clipboard or change its contents.
        let number =
            unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        return (number != 0).then_some(number);
    }
    #[cfg(not(windows))]
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PasteChoice {
    All,
    AllExceptBorders,
    Formulas,
    Values,
    FormulasAndNumberFormats,
    ValuesAndNumberFormats,
    Formats,
    Validation,
    ColumnWidths,
    Link,
}

impl PasteChoice {
    fn arithmetic_content(self) -> Option<book::PasteContent> {
        use book::PasteContent;
        Some(match self {
            Self::All => PasteContent::All,
            Self::AllExceptBorders => PasteContent::AllExceptBorders,
            Self::Values => PasteContent::Values,
            Self::Formulas => PasteContent::Formulas,
            Self::ValuesAndNumberFormats => PasteContent::ValuesAndNumberFormats,
            Self::FormulasAndNumberFormats => PasteContent::FormulasAndNumberFormats,
            _ => return None,
        })
    }
}

enum PasteSource {
    Text(String),
    Cells(Arc<ClipboardBlock>, PasteChoice, book::PasteOptions),
    Arithmetic(
        Arc<ClipboardBlock>,
        book::PasteContent,
        book::PasteOptions,
        book::PasteOperation,
    ),
}

struct PasteSpecial {
    choice: PasteChoice,
    options: book::PasteOptions,
    operation: Option<book::PasteOperation>,
}

struct FilterPane {
    picker: FilterPicker,
    keyboard: filter_ui::PickerKeyboard,
    header: Option<(i32, i32)>,
    header_label: String,
    was_anchored: bool,
}

struct ConditionDialog {
    target: FilterTarget,
    had_criterion: bool,
    mode: ConditionMode,
    operator: FilterOperator,
    dynamic: DynamicFilter,
    rank: RankFilter,
    rank_amount: String,
    text_operator: TextFilterOperator,
    second_text_operator: TextFilterOperator,
    use_second_text: bool,
    and: bool,
    first: String,
    second: String,
    error: Option<String>,
    focus_first: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConditionMode {
    Comparison(FilterData),
    Text,
    Rank,
    Dynamic,
}

enum ConditionSelection {
    Numeric(FilterCondition),
    Text(TextCondition),
    Rank(RankFilter),
    Dynamic(DynamicFilter),
}

struct TableDialog {
    range: GridRange,
    name: String,
    has_headers: bool,
}

struct TotalsDialog {
    table: TotalsInfo,
    anchor: (i32, i32),
    visible: bool,
    choice: Option<TotalFunction>,
}

fn total_function_label(function: TotalFunction) -> &'static str {
    match function {
        TotalFunction::None => "Nenhum",
        TotalFunction::Sum => "Soma",
        TotalFunction::Average => "Média",
        TotalFunction::Count => "Contar preenchidos",
        TotalFunction::CountNumbers => "Contar números",
        TotalFunction::Min => "Mínimo",
        TotalFunction::Max => "Máximo",
        TotalFunction::StdDev => "Desvio padrão",
        TotalFunction::Variance => "Variância",
    }
}

enum TabDialog {
    Rename {
        sheet: u32,
        name: String,
        focus: bool,
        error: Option<String>,
    },
    Move {
        sheet: u32,
        before: Option<u32>,
    },
    CustomColor {
        sheet: u32,
        rgb: [u8; 3],
    },
    Unhide {
        sheet: u32,
    },
}

enum TabRequest {
    Select(u32),
    Add,
    Rename(u32),
    Move(u32),
    MoveBefore { sheet: u32, before: u32 },
    Duplicate(u32),
    Color(u32, Color),
    CustomColor(u32),
    Hide(u32),
    Unhide,
}

enum BookSource {
    Blank,
    File(PathBuf),
    Example,
}

enum WorkbookTransition {
    Close,
    Replace(BookSource),
}

#[derive(Clone, Copy)]
enum StructureAction {
    Insert,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StructureAxis {
    Rows,
    Columns,
}

impl StructureAxis {
    fn span_label(self, first: i32, last: i32) -> String {
        match (self, first == last) {
            (Self::Rows, true) => format!("Linha {first}"),
            (Self::Rows, false) => format!("Linhas {first} a {last}"),
            (Self::Columns, true) => format!("Coluna {}", number_to_column(first).unwrap()),
            (Self::Columns, false) => format!(
                "Colunas {} a {}",
                number_to_column(first).unwrap(),
                number_to_column(last).unwrap()
            ),
        }
    }

    fn structure_labels(self, single: bool) -> (&'static str, &'static str) {
        match (self, single) {
            (Self::Rows, true) => ("Inserir linha acima", "Excluir linha"),
            (Self::Rows, false) => ("Inserir linhas acima", "Excluir linhas"),
            (Self::Columns, true) => ("Inserir coluna à esquerda", "Excluir coluna"),
            (Self::Columns, false) => ("Inserir colunas à esquerda", "Excluir colunas"),
        }
    }
}

enum HeaderCommand {
    Edit(StructureAxis, i32, i32, StructureAction),
    Dimension(Dimension, i32),
    FitColumn(i32),
    FitRows(i32),
    Visibility(StructureAxis, i32, i32, bool),
}

struct StructureResult {
    edit: SheetEdit,
    count: usize,
    view: Option<(Filter, Vec<i32>)>,
}

fn comparison_label(data: FilterData, operator: FilterOperator) -> &'static str {
    use FilterOperator::*;
    match (data, operator) {
        (FilterData::Date, Greater) => "Depois de",
        (FilterData::Date, AtLeast) => "A partir de",
        (FilterData::Date, Less) => "Antes de",
        (FilterData::Date, AtMost) => "Até",
        (_, Greater) => "Maior que",
        (_, AtLeast) => "Maior ou igual a",
        (_, Less) => "Menor que",
        (_, AtMost) => "Menor ou igual a",
        (_, Between) => "Entre",
    }
}

struct App {
    model: Option<Book>,
    file: Option<PathBuf>,
    file_revision: Option<FileRevision>,
    title: String,
    brand_icon: egui::TextureHandle,
    commands: Commands,
    ribbon: Ribbon,
    preferences: Preferences,
    preferences_store: Option<ui_preferences::Store>,
    recent_files: Vec<PathBuf>,
    limitations: Vec<String>,
    sheet: u32,
    active: (i32, i32),
    selection_anchor: Option<(i32, i32)>,
    selection_areas: Option<Arc<book::CellAreas>>,
    selection_end: (i32, i32),
    dragging_selection: bool,
    grid_focused: bool,
    selection_summary: Option<((u32, GridRange), selection_summary::SummaryScan)>,
    header_resize: Option<workspace_ui::HeaderResize>,
    clipboard: Option<(u32, Arc<ClipboardBlock>)>,
    paste_special: Option<PasteSpecial>,
    input: String,
    formula_drag: Option<(f32, f32)>,
    cell_editor: Option<CellEditor>,
    filter_text: String,
    filter: Option<(Filter, Vec<i32>)>,
    hidden_rows: Vec<i32>,
    row_heights: RowHeights,
    row_styles: HashMap<i32, i32>,
    picker: Option<FilterPane>,
    color_filter: Option<filter_ui::ColorFilterDialog>,
    conditions: Option<ConditionDialog>,
    sort_dialog: Option<SortDialog>,
    advanced_filter_dialog: Option<advanced_filter_ui::Dialog>,
    consolidate_dialog: Option<consolidate_ui::Dialog>,
    goal_seek_dialog: Option<goal_seek_ui::Dialog>,
    data_table_dialog: Option<data_table_ui::Dialog>,
    formula_audit: formula_audit_ui::AuditView,
    formula_checker: Option<formula_errors_ui::Checker>,
    formula_evaluation: Option<formula_evaluation_ui::Dialog>,
    watch_window: watch_ui::WatchWindow,
    scenarios_dialog: Option<scenarios_ui::Dialog>,
    duplicates_dialog: Option<DuplicatesDialog>,
    series_dialog: Option<SeriesDialog>,
    format_dialog: Option<FormatDialog>,
    conditional_dialog: Option<ConditionalDialog>,
    dimension_dialog: Option<DimensionDialog>,
    zoom_dialog: Option<workspace_ui::ZoomDialog>,
    find_dialog: Option<FindDialog>,
    names_dialog: Option<NamesDialog>,
    formula_names: Option<FormulaNames>,
    selection_names_dialog: Option<SelectionNamesDialog>,
    go_to_dialog: Option<go_to::Dialog>,
    address_draft: Option<String>,
    table_dialog: Option<TableDialog>,
    totals_dialog: Option<TotalsDialog>,
    subtotal_dialog: Option<subtotal_ui::Dialog>,
    print_titles: Option<print_titles_ui::Dialog>,
    page_setup: Option<page_setup_ui::Dialog>,
    print_preview: Option<print_preview_ui::Dialog>,
    page_break_view: page_break_ui::View,
    tab_dialog: Option<TabDialog>,
    tab_drag: Option<u32>,
    tab_divider_drag: Option<(f32, f32)>,
    tab_strip_view: book::TabStripView,
    restore_tab_strip: bool,
    revealed_tab: Option<(u32, u32)>,
    tab_overflow: [bool; 2],
    structure_dialog: Option<(StructureAxis, i32, i32)>,
    delete_dialog: Option<DeleteDialog>,
    merge_confirmation: Option<MergeConfirmation>,
    validation_choices: Option<ValidationPicker>,
    validation_confirmation: Option<PendingValidation>,
    validation_setup: Option<ValidationDialog>,
    validation_prompt_dismissed: Option<(u32, (i32, i32))>,
    validation_circles: HashMap<u32, ValidationCircles>,
    text_columns: Option<SplitDialog>,
    text_columns_review: Option<TextColumnsPlan>,
    history: EditHistory,
    task: Option<Receiver<Finished>>,
    opening_workbook: Option<WorkbookProgress<book::OpenProgress>>,
    text_import_dialog: Option<text_import_ui::Dialog>,
    text_export_dialog: Option<text_export_ui::Dialog>,
    text_file_progress: Option<Arc<std::sync::atomic::AtomicU8>>,
    saving_workbook: Option<WorkbookProgress<book::SaveProgress>>,
    status: String,
    busy: &'static str,
    first_col: i32,
    restore_column: Option<i32>,
    last_drawn_column: i32,
    last_drawn_frozen_column: i32,
    drawn_rows: Range<usize>,
    drawn_frozen_rows: usize,
    grid_viewport: GridViewport,
    scroll: Option<f32>,
    pending_transition: Option<WorkbookTransition>,
    allow_close: bool,
    measure_delete: Option<(PathBuf, bool)>,
    busy_started: Option<Instant>,
    last_grid: busy_view::PanelView,
    last_tabs: busy_view::PanelView,
    last_grid_zoom: u16,
    measurement: Option<serde_json::Value>,
}

struct PendingValidation {
    confirmation: ValidationConfirmation,
    inline: Option<AfterEdit>,
    transition: Option<WorkbookTransition>,
}

struct ValidationCircles {
    revision: Option<u64>,
    cells: HashSet<(i32, i32)>,
}

#[derive(Default)]
struct GridViewport {
    row_start: f32,
    height: f32,
    width: f32,
    size: Vec2,
}

struct DimensionDialog {
    first: Dimension,
    last: i32,
    initial_size: f64,
    initial_text: String,
    draft: String,
    focus: bool,
}

fn blank_workspace() -> Book {
    let mut book = book::blank();
    if let Some(font) = book.workbook.styles.fonts.first_mut() {
        font.name = grid_style::WORKSHEET_FONTS[0].into();
        font.sz = 11;
        font.scheme = ironcalc::base::types::FontScheme::None;
    }
    let sheet = &mut book.workbook.worksheets[0];
    sheet
        .set_column_width(1, 78.)
        .expect("valid initial column width");
    sheet.cols[0].max = 16_384;
    book
}

fn grid_column_width(
    worksheet: &ironcalc::base::types::Worksheet,
    column: i32,
    column_scale: f32,
) -> f32 {
    let width = worksheet.get_column_width(column).unwrap_or(f64::from(COL)) as f32;
    if width > 0. {
        Dimension::Column(column).clamp_pixels(width) * column_scale
    } else {
        0.
    }
}

fn grid_heading_size(zoom: f32, headings: bool) -> Vec2 {
    if headings {
        Vec2::new(
            (ROW_HEADER_WIDTH * zoom).clamp(24., 144.),
            (COLUMN_HEADER_HEIGHT * zoom).clamp(16., 72.),
        )
    } else {
        Vec2::ZERO
    }
}

impl App {
    #[cfg(test)]
    fn new(ctx: &egui::Context, path: Option<PathBuf>, measurement: Option<PathBuf>) -> Self {
        grid_style::configure_fonts(ctx);
        let mut app = Self::from_workspace(ctx, brand_texture(ctx), blank_workspace(), measurement);
        if let Some(path) = path {
            app.open(ctx.clone(), path);
        }
        app
    }

    fn from_workspace(
        ctx: &egui::Context,
        brand_icon: egui::TextureHandle,
        book: Book,
        measurement: Option<PathBuf>,
    ) -> Self {
        workspace_ui::configure(ctx);
        Self {
            model: Some(book),
            file: None,
            file_revision: None,
            title: "Pasta nova".into(),
            brand_icon,
            commands: Commands::default(),
            ribbon: Ribbon::default(),
            preferences: Preferences::default(),
            preferences_store: None,
            recent_files: Vec::new(),
            limitations: vec![],
            sheet: 0,
            active: (1, 1),
            selection_anchor: None,
            selection_areas: None,
            selection_end: (1, 1),
            dragging_selection: false,
            grid_focused: true,
            selection_summary: None,
            header_resize: None,
            clipboard: None,
            paste_special: None,
            input: String::new(),
            formula_drag: None,
            cell_editor: None,
            filter_text: String::new(),
            filter: None,
            hidden_rows: Vec::new(),
            row_heights: RowHeights::default(),
            row_styles: HashMap::new(),
            picker: None,
            color_filter: None,
            conditions: None,
            sort_dialog: None,
            advanced_filter_dialog: None,
            consolidate_dialog: None,
            goal_seek_dialog: None,
            data_table_dialog: None,
            formula_audit: formula_audit_ui::AuditView::default(),
            formula_checker: None,
            formula_evaluation: None,
            watch_window: watch_ui::WatchWindow::default(),
            scenarios_dialog: None,
            duplicates_dialog: None,
            series_dialog: None,
            format_dialog: None,
            conditional_dialog: None,
            dimension_dialog: None,
            zoom_dialog: None,
            find_dialog: None,
            names_dialog: None,
            formula_names: None,
            selection_names_dialog: None,
            go_to_dialog: None,
            address_draft: None,
            table_dialog: None,
            totals_dialog: None,
            subtotal_dialog: None,
            print_titles: None,
            page_setup: None,
            print_preview: None,
            page_break_view: page_break_ui::View::default(),
            tab_dialog: None,
            tab_drag: None,
            tab_divider_drag: None,
            tab_strip_view: book::TabStripView::default(),
            restore_tab_strip: true,
            revealed_tab: None,
            tab_overflow: [false; 2],
            structure_dialog: None,
            delete_dialog: None,
            merge_confirmation: None,
            validation_choices: None,
            validation_confirmation: None,
            validation_setup: None,
            validation_prompt_dismissed: None,
            validation_circles: HashMap::new(),
            text_columns: None,
            text_columns_review: None,
            history: EditHistory::default(),
            task: None,
            opening_workbook: None,
            text_import_dialog: None,
            text_export_dialog: None,
            text_file_progress: None,
            saving_workbook: None,
            status: "Pronto".into(),
            busy: "",
            first_col: 1,
            restore_column: None,
            last_drawn_column: 1,
            last_drawn_frozen_column: 0,
            drawn_rows: 0..0,
            drawn_frozen_rows: 0,
            grid_viewport: GridViewport::default(),
            scroll: None,
            pending_transition: None,
            allow_close: false,
            measure_delete: measurement.map(|path| (path, false)),
            busy_started: None,
            last_grid: busy_view::PanelView::default(),
            last_tabs: busy_view::PanelView::default(),
            last_grid_zoom: book::DEFAULT_ZOOM,
            measurement: None,
        }
    }

    #[cfg(test)]
    fn load_preferences(&mut self, path: PathBuf) {
        self.apply_preferences(ui_preferences::Store::open(path));
    }

    fn apply_preferences(
        &mut self,
        (store, preferences, recent_files): (ui_preferences::Store, Preferences, Vec<PathBuf>),
    ) {
        self.ribbon = if preferences.ribbon_collapsed {
            Ribbon::Collapsed
        } else {
            Ribbon::Expanded
        };
        self.preferences = preferences;
        self.preferences_store = Some(store);
        self.recent_files = recent_files;
    }

    fn save_preferences(&mut self, ctx: &egui::Context) {
        self.preferences.ribbon_collapsed = self.ribbon != Ribbon::Expanded;
        if self.formula_drag.is_none()
            && let Some(store) = &mut self.preferences_store
            && store.update(self.preferences).is_err()
        {
            self.status = "Não foi possível salvar as preferências da interface.".into();
            ctx.request_repaint();
        }
    }

    fn change_recent(&mut self, action: RecentAction) {
        if let Some(store) = &self.preferences_store {
            match store.update_recent(&action) {
                Ok(files) => {
                    self.recent_files = files;
                    return;
                }
                Err(_) => {
                    if !self.status.is_empty() {
                        self.status.push_str(" · ");
                    }
                    self.status
                        .push_str("Não foi possível gravar o histórico de arquivos.");
                }
            }
        }
        action.apply(&mut self.recent_files);
    }

    fn remember_file(&mut self, path: &Path) {
        if let Ok(path) = std::path::absolute(path)
            && path.to_str().is_some()
        {
            self.change_recent(RecentAction::Remember(path));
        }
    }

    fn start(
        &mut self,
        ctx: egui::Context,
        label: &'static str,
        job: impl FnOnce() -> Finished + Send + 'static,
    ) {
        let (send, recv) = mpsc::channel();
        self.task = Some(recv);
        self.busy = label;
        self.busy_started = Some(Instant::now());
        ctx.request_repaint();
        std::thread::spawn(move || {
            if let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)) {
                let _ = send.send(result);
            }
            drop(send);
            ctx.request_repaint();
        });
    }

    fn open(&mut self, ctx: egui::Context, path: PathBuf) {
        let opening = WorkbookProgress::new(
            &path,
            book::OpenProgress {
                percent: 0,
                stage: "Preparando o arquivo",
            },
        );
        let progress = Arc::clone(&opening.progress);
        self.opening_workbook = Some(opening);
        let repaint = ctx.clone();
        self.start(ctx, "Abrindo pasta de trabalho…", move || {
            let initial = FileRevision::read(&path).ok();
            let result = book::open_with_progress(&path, |next| {
                if let Ok(mut current) = progress.lock() {
                    *current = next;
                }
                repaint.request_repaint();
            });
            match result {
                Ok((model, limits)) => {
                    let revision =
                        initial.filter(|initial| FileRevision::read(&path).ok() == Some(*initial));
                    Finished::Opened(model, path, limits, revision)
                }
                Err(e) => Finished::Error(e),
            }
        });
    }

    fn receive(&mut self, ctx: &egui::Context) -> bool {
        let Some(task) = &self.task else {
            return false;
        };
        let result = match task.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Finished::Error("A operação foi interrompida.".into())
            }
        };
        self.task = None;
        self.busy_started = None;
        self.opening_workbook = None;
        self.text_file_progress = None;
        self.saving_workbook = None;
        self.selection_summary = None;
        let opened_workbook = matches!(result, Finished::Opened(..));
        match result {
            Finished::Opened(model, path, limits, revision) => {
                let title = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.load(model, title);
                self.file_revision = revision;
                self.limitations = limits;
                self.status = if self.limitations.is_empty() {
                    match &self.filter {
                        Some((_, rows)) => format!(
                            "Filtro do Excel restaurado · {} linhas visíveis",
                            rows.len()
                        ),
                        None => "Pasta de trabalho aberta.".into(),
                    }
                } else {
                    format!(
                        "Visualização · gravação indisponível para {}",
                        self.limitations.join(", ")
                    )
                };
                self.remember_file(&path);
                self.file = Some(path);
            }
            Finished::Filtered(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((view, edit)) => {
                        let applied = view.is_some();
                        self.status = view.as_ref().map_or_else(
                            || "Filtro da área limpo.".into(),
                            |(_, rows)| format!("{} linhas correspondem ao filtro.", rows.len()),
                        );
                        self.filter = view.or_else(|| self.model.as_ref()?.saved_view(self.sheet));
                        self.sync_hidden_rows();
                        if let Some((filter, _)) = self.filter.as_ref().filter(|_| applied) {
                            let header = (filter.first - 1, filter.column);
                            self.select_cell(header, false);
                            self.load_active();
                            self.scroll = Some(self.row_heights.top(self.row_index(header.0), ROW));
                        }
                        if let Some(edit) = edit {
                            self.history.record(Some(SheetEdit::Filter(edit)));
                        }
                    }
                    Err(err) => self.status = err,
                }
            }
            Finished::AdvancedOptions(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(options) => {
                        self.advanced_filter_dialog = Some(advanced_filter_ui::Dialog::new(options))
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::AdvancedFiltered(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(AdvancedOutcome::InPlace((view, edit))) => {
                        let count = view.as_ref().map_or(0, |(_, rows)| rows.len());
                        self.advanced_filter_dialog = None;
                        self.set_restored_view(view);
                        self.load_active();
                        if let Some(edit) = edit {
                            self.history.record(Some(SheetEdit::Filter(edit)));
                        }
                        self.status = format!("Filtro avançado · {count} registros visíveis");
                    }
                    Ok(AdvancedOutcome::Copied(edit, range)) => {
                        self.advanced_filter_dialog = None;
                        self.finish_block_edit(
                            edit,
                            Some(range),
                            "Resultado do filtro avançado copiado",
                        );
                    }
                    Ok(AdvancedOutcome::Review(review)) => {
                        if let Some(dialog) = &mut self.advanced_filter_dialog {
                            dialog.review = Some(review);
                        }
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.advanced_filter_dialog {
                            dialog.error = Some(error.clone());
                        }
                        self.status = error;
                    }
                }
            }
            Finished::ConsolidationPrepared(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.consolidate_dialog {
                    match result {
                        Ok(plan) if plan.overwrites == 0 => {
                            self.apply_consolidation(ctx, plan, false)
                        }
                        Ok(plan) => dialog.review = Some(plan),
                        Err(error) => dialog.error = Some(error),
                    }
                }
            }
            Finished::ConsolidationApplied(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) => {
                        self.consolidate_dialog = None;
                        self.finish_block_edit(edit, Some(range), "Dados consolidados");
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.consolidate_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::GoalSearched(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.goal_seek_dialog {
                    match result {
                        Ok(plan) => dialog.plan = Some(plan),
                        Err(error) => dialog.error = Some(error),
                    }
                }
            }
            Finished::GoalApplied(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) => {
                        self.goal_seek_dialog = None;
                        self.finish_block_edit(edit, Some(range), "Valor da meta aplicado");
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.goal_seek_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::DataTablePrepared(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.data_table_dialog {
                    match result {
                        Ok(plan) if plan.overwrites == 0 => self.apply_data_table(ctx, plan, false),
                        Ok(plan) => dialog.review = Some(plan),
                        Err(error) => dialog.error = Some(error),
                    }
                }
            }
            Finished::DataTableChanged(model, result, status) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) => {
                        self.data_table_dialog = None;
                        self.finish_block_edit(edit, Some(range), status);
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.data_table_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::FormulaAudited(model, trace, step) => {
                self.model = Some(model);
                self.finish_formula_audit(trace, step);
            }
            Finished::FormulaChecked(model, sheet, result) => {
                self.model = Some(model);
                self.finish_formula_check(sheet, result);
            }
            Finished::FormulaEvaluated(model, cell, enter, result) => {
                self.model = Some(model);
                self.finish_formula_evaluation(cell, enter, result);
            }
            Finished::TextPreview(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((source, options, preview)) => {
                        self.text_import_dialog =
                            Some(text_import_ui::Dialog::new(source, options, preview));
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::TextPreviewUpdated(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.text_import_dialog {
                    dialog.set_preview(result);
                }
            }
            Finished::TextImported(model, result, previous_id) => {
                self.model = Some(model);
                match result {
                    Ok(edit) => {
                        let mut status =
                            format!("{} registros importados · Ctrl+Z para desfazer", edit.rows);
                        if edit.retained > 0 {
                            status.push_str(&format!(
                                " · {} valores mantidos como texto",
                                edit.retained
                            ));
                        }
                        self.history.record(Some(SheetEdit::TextImported(edit)));
                        self.text_import_dialog = None;
                        self.finish_tab_change(previous_id);
                        self.status = status;
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.text_import_dialog {
                            dialog.failed(error);
                        }
                    }
                }
            }
            Finished::TextExported(model, path, result) => {
                self.model = Some(model);
                match result {
                    Ok(report) => {
                        self.text_export_dialog = None;
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.status = format!(
                            "{} linhas × {} colunas exportadas · {name}",
                            report.rows, report.columns
                        );
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.text_export_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::PrintDocumentPrepared(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.print_preview {
                    dialog.set_document(result);
                }
            }
            Finished::PdfExported(model, path, result) => {
                self.model = Some(model);
                let notice = result.map(|count| {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    if count == 1 {
                        format!("Uma página exportada · {file}")
                    } else {
                        format!("{count} páginas exportadas · {file}")
                    }
                });
                if let Ok(status) = &notice {
                    self.status = status.clone();
                }
                if let Some(dialog) = &mut self.print_preview {
                    dialog.pdf_notice = Some(notice);
                }
            }
            #[cfg(windows)]
            Finished::PrintSubmitted(model, result) => {
                self.model = Some(model);
                let notice = result.map(|report| {
                    if report.pages == 1 {
                        format!("Uma página enviada para {}", report.printer)
                    } else {
                        format!("{} páginas enviadas para {}", report.pages, report.printer)
                    }
                });
                if let Ok(status) = &notice {
                    self.status = status.clone();
                }
                if let Some(dialog) = &mut self.print_preview {
                    dialog.pdf_notice = Some(notice);
                }
            }
            Finished::CalculationChanged(model, previous) => {
                self.model = Some(model);
                self.history
                    .record(Some(SheetEdit::CalculationOptions(previous)));
                self.finish_calculation("Opções de cálculo atualizadas");
            }
            Finished::Calculated(model, sheet, has_formulas, result) => {
                self.model = Some(model);
                match result {
                    Ok(()) => {
                        for audit in self.validation_circles.values_mut() {
                            audit.revision = None;
                        }
                        self.history.calculated_since_save |=
                            has_formulas && self.limitations.is_empty();
                        self.finish_calculation(if sheet.is_some() {
                            "Planilha recalculada"
                        } else {
                            "Pasta de trabalho recalculada"
                        });
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::ScenarioChanged(model, result, status) => {
                let selected = model.selected_scenario(self.sheet);
                self.model = Some(model);
                match result {
                    Ok(edit) => {
                        if edit.changed_table_view() {
                            self.filter = self.model.as_ref().unwrap().saved_view(self.sheet);
                        }
                        self.history.record(Some(SheetEdit::Scenario(edit)));
                        if let Some(dialog) = &mut self.scenarios_dialog {
                            dialog.committed(selected);
                        }
                        self.load_active();
                        self.status = format!("{status} · Ctrl+Z para desfazer");
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.scenarios_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::ScenarioSummary(model, result, previous_id) => {
                self.model = Some(model);
                match result {
                    Ok(edit) => {
                        self.scenarios_dialog = None;
                        self.history.record(Some(SheetEdit::Tabs(edit)));
                        self.finish_tab_change(previous_id);
                        self.status = "Resumo de cenários criado · Ctrl+Z para desfazer".into();
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.scenarios_dialog {
                            dialog.error = Some(error);
                        }
                    }
                }
            }
            Finished::SheetFiltersCleared(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.filter = None;
                        self.sync_hidden_rows();
                        self.history.record(Some(SheetEdit::Filter(edit)));
                        self.status = "Filtros da aba limpos · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => self.status = "A aba já está sem filtros ativos.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::AutoFilter(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((enabled, edit)) => {
                        let (row, column) = self.active;
                        let book = self.model.as_ref().unwrap();
                        self.filter = book
                            .saved_view_at(self.sheet, row, column)
                            .or_else(|| book.saved_view(self.sheet));
                        self.sync_hidden_rows();
                        self.history.record(Some(SheetEdit::Filter(edit)));
                        self.status = if enabled {
                            "AutoFiltro ativado."
                        } else {
                            "AutoFiltro removido."
                        }
                        .into();
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::FilterValues(model, result) => {
                match result {
                    Ok(picker) => self.picker = Some(picker),
                    Err(err) => self.status = err,
                }
                self.model = Some(model);
            }
            Finished::FilterColors(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(dialog) => self.color_filter = Some(dialog),
                    Err(error) => self.status = error,
                }
            }
            Finished::SortOptions(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(dialog) => self.sort_dialog = Some(dialog),
                    Err(err) => self.status = err,
                }
            }
            Finished::SortAppearance(model, key, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.sort_dialog {
                    let appearance = result.unwrap_or_else(|error| {
                        self.status = error;
                        SortAppearance::default()
                    });
                    dialog.load(key, appearance);
                }
            }
            Finished::Sorted(model, result, started) => {
                self.model = Some(model);
                match result {
                    Ok(edit) if edit.changed() => {
                        let grouped_rows = edit.moves_grouped_rows();
                        let grouped_columns = edit.moves_grouped_columns();
                        let records = match (edit.orientation(), grouped_rows || grouped_columns) {
                            (book::SortOrientation::Rows, true) => "linhas classificadas em grupos",
                            (book::SortOrientation::Rows, false) => "linhas visíveis classificadas",
                            (book::SortOrientation::Columns, true) => {
                                "colunas classificadas em grupos"
                            }
                            (book::SortOrientation::Columns, false) => {
                                "colunas visíveis classificadas"
                            }
                        };
                        self.status = format!(
                            "{} {records} em {:.0} ms · Ctrl+Z para desfazer",
                            edit.record_count(),
                            started.elapsed().as_secs_f64() * 1000.
                        );
                        self.history.record(Some(SheetEdit::Sort(edit)));
                        if grouped_rows {
                            self.refresh_row_visibility(None);
                        } else {
                            if grouped_columns {
                                self.select_visible_column();
                            }
                            self.load_active();
                        }
                    }
                    Ok(edit) => {
                        self.status = if edit.orientation() == book::SortOrientation::Columns {
                            "A ordem das colunas foi mantida.".into()
                        } else {
                            "A ordem das linhas foi mantida.".into()
                        };
                    }
                    Err(err) => self.status = err,
                }
            }
            Finished::SpecialSelected(model, result, options) => {
                self.model = Some(model);
                match result {
                    Ok(areas) => {
                        self.select_areas(areas, options.mode == go_to::SpecialMode::Visible)
                    }
                    Err(error) => {
                        self.status = error.clone();
                        self.go_to_dialog = Some(go_to::Dialog::special_with(options, Some(error)));
                    }
                }
            }
            Finished::Styled(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) if !edit.is_empty() => {
                        self.status =
                            format!("{} células formatadas · Ctrl+Z para desfazer", edit.len());
                        self.history.record(Some(SheetEdit::Style(edit)));
                        if let Some(range) = range {
                            self.select_cell((range.top, range.left), false);
                            self.select_cell((range.bottom, range.right), true);
                        }
                        self.load_active();
                    }
                    Ok(_) => self.status = "O formato selecionado já está aplicado.".into(),
                    Err(err) => self.status = err,
                }
            }
            Finished::ValidationPasted(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((Some(edit), range)) => {
                        self.history.record(Some(SheetEdit::Validation(edit)));
                        self.select_cell((range.top, range.left), false);
                        self.select_cell((range.bottom, range.right), true);
                        self.load_active();
                        self.status = "Validação colada · Ctrl+Z para desfazer".into();
                    }
                    Ok((None, _)) => self.status = "A validação foi mantida.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::ValidationChecked(model, id, requested, result) => {
                self.model = Some(model);
                match result {
                    Ok(cells) => {
                        if requested {
                            self.status = match cells.len() {
                                0 => "Nenhum dado inválido encontrado.".into(),
                                1 => "1 célula com dado inválido.".into(),
                                count => format!("{count} células com dados inválidos."),
                            };
                        }
                        self.validation_circles.insert(
                            id,
                            ValidationCircles {
                                revision: Some(self.history.current),
                                cells,
                            },
                        );
                    }
                    Err(error) => {
                        self.validation_circles.remove(&id);
                        self.status = error;
                    }
                }
            }
            Finished::TextColumns(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(plan) if plan.overwrites != 0 => self.text_columns_review = Some(plan),
                    Ok(plan) => self.apply_text_columns(ctx, plan),
                    Err(error) => {
                        if let Some(dialog) = &mut self.text_columns {
                            dialog.error = Some(error);
                        } else {
                            self.status = error;
                        }
                    }
                }
            }
            Finished::DuplicateOptions(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(dialog) => {
                        self.duplicates_dialog = Some(dialog);
                        self.status = "Escolha as colunas para comparar.".into();
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::DuplicatesRemoved(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(result) => {
                        if let Some(dialog) = &mut self.duplicates_dialog {
                            dialog.result = Some((result.removed, result.remaining));
                        }
                        let summary = duplicates_ui::summary(result.removed, result.remaining);
                        if let Some(edit) = result.edit {
                            self.history.record(Some(SheetEdit::Rows(edit)));
                            self.selection_summary = None;
                            let book = self.model.as_ref().unwrap();
                            self.filter = book
                                .saved_view_at(self.sheet, self.active.0, self.active.1)
                                .or_else(|| book.saved_view(self.sheet));
                            self.refresh_row_visibility(None);
                            self.status = format!("{summary} · Ctrl+Z para desfazer");
                        } else {
                            self.status = summary;
                        }
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.duplicates_dialog {
                            dialog.error = Some(error.clone());
                        }
                        self.status = error;
                    }
                }
            }
            Finished::SeriesFilled(model, result) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) => {
                        self.series_dialog = None;
                        self.finish_block_edit(edit, range, "Série preenchida");
                    }
                    Err(error) => {
                        if let Some(dialog) = &mut self.series_dialog {
                            dialog.error = Some(error.clone());
                        }
                        self.status = error;
                    }
                }
            }
            Finished::Names(model, result, message, selection) => {
                self.model = Some(model);
                let error = match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Names(edit)));
                        self.status = format!("{message} · Ctrl+Z para desfazer");
                        self.load_active();
                        None
                    }
                    Ok(None) => None,
                    Err(error) => Some(error),
                };
                if let Some(dialog) = &mut self.names_dialog {
                    if dialog.finish(error, selection) {
                        self.names_dialog = None;
                    }
                } else if let Some(error) = error {
                    self.status = error;
                }
            }
            Finished::SelectionNamesPreview(model, result) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.selection_names_dialog {
                    match result {
                        Ok(preview) => {
                            dialog.preview = Some(preview);
                            dialog.error = None;
                            self.status = "Prévia dos nomes definida.".into();
                        }
                        Err(error) => {
                            dialog.error = Some(error);
                            self.status = "Confira as bordas selecionadas.".into();
                        }
                    }
                }
            }
            Finished::SelectionNamesApplied(model, edit, added, replaced) => {
                self.model = Some(model);
                self.selection_names_dialog = None;
                if let Some(edit) = edit {
                    self.history.record(Some(SheetEdit::Names(edit)));
                    self.status = format!(
                        "Nomes criados: {added} · Substituídos: {replaced} · Ctrl+Z para desfazer"
                    );
                    self.load_active();
                } else {
                    self.status = "Os nomes existentes foram mantidos.".into();
                }
            }
            Finished::Conditional(model, result, description, draft) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Conditional(edit)));
                        self.status = format!("{description} · Ctrl+Z para desfazer");
                    }
                    Ok(None) => self.status = "A regra foi mantida.".into(),
                    Err(error) => {
                        if let Some(mut draft) = draft {
                            draft.report_error(error.clone());
                            self.conditional_dialog = Some(draft);
                        }
                        self.status = error;
                    }
                }
            }
            Finished::Merged(model, result, range, action) => {
                self.model = Some(model);
                match result {
                    Ok(MergeOutcome::Confirm(discarded)) => {
                        self.merge_confirmation = Some(MergeConfirmation {
                            range,
                            action,
                            discarded,
                        });
                    }
                    Ok(MergeOutcome::Applied(edit)) => {
                        self.history.record(Some(SheetEdit::Merge(edit)));
                        self.select_cell((range.top, range.left), false);
                        if matches!(action, MergeAction::Unmerge | MergeAction::Across) {
                            self.select_cell((range.bottom, range.right), true);
                        }
                        self.load_active();
                        self.status = if action == MergeAction::Unmerge {
                            "Células desmescladas · Ctrl+Z para desfazer"
                        } else {
                            "Células mescladas · Ctrl+Z para desfazer"
                        }
                        .into();
                    }
                    Ok(MergeOutcome::Unchanged) => self.status = "A seleção foi mantida.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::Found(model, result, intent) => {
                self.model = Some(model);
                if let Some(dialog) = &mut self.find_dialog {
                    match result {
                        Ok(found) => {
                            dialog.status = format!("{} células encontradas.", found.len());
                            dialog.results = Some(found);
                            self.use_find_results(ctx, intent);
                        }
                        Err(error) => dialog.status = error,
                    }
                }
            }
            Finished::Replaced(model, result) => {
                self.model = Some(model);
                self.status = match result {
                    Ok(edit) if !edit.is_empty() => {
                        let count = edit.len();
                        self.history.record(Some(SheetEdit::Search(edit)));
                        self.load_active();
                        format!("{count} células alteradas · Ctrl+Z para desfazer")
                    }
                    Ok(_) => "Nenhuma célula foi alterada.".into(),
                    Err(error) => error,
                };
                if let Some(dialog) = &mut self.find_dialog {
                    dialog.invalidate();
                    dialog.status = self.status.clone();
                }
            }
            Finished::TableOptions(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(dialog) => self.table_dialog = Some(dialog),
                    Err(error) => self.status = error,
                }
            }
            Finished::TableCreated(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(edit) => {
                        self.status = format!("Tabela {} criada · Ctrl+Z para desfazer", edit.name);
                        self.restore_view();
                        self.select_cell((edit.area.top, edit.area.left), false);
                        if edit.area.left < self.first_col
                            || edit.area.left > self.last_drawn_column
                        {
                            self.first_col = edit.area.left;
                        }
                        self.scroll =
                            Some(self.row_heights.top(self.row_index(edit.area.top), ROW));
                        self.load_active();
                        self.history.record(Some(SheetEdit::Table(edit)));
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::TotalsChanged(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Totals(edit)));
                        self.sync_hidden_rows();
                        self.load_active();
                        self.status = "Totais atualizados · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => self.status = "Totais mantidos.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::SubtotalOptions(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(dialog) => self.subtotal_dialog = Some(dialog),
                    Err(error) => self.status = error,
                }
            }
            Finished::SubtotalsChanged(model, result, view) => {
                self.model = Some(model);
                match result {
                    Ok((edit, status)) => {
                        self.set_restored_view(view);
                        self.load_active();
                        self.status = status;
                        self.history.record(Some(edit));
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::SheetStructure(model, result, axis, action, first, started) => {
                self.model = Some(model);
                match result {
                    Ok(StructureResult { edit, count, view }) => {
                        let label = match action {
                            StructureAction::Insert => "inseridas",
                            StructureAction::Delete => "excluídas",
                        };
                        let (active_row, active_column) = self.active;
                        self.set_restored_view(view);
                        let location = match axis {
                            StructureAxis::Rows => {
                                let index = self
                                    .row_index(first)
                                    .min(self.visible_row_count().saturating_sub(1));
                                self.scroll = Some(self.row_heights.top(index, ROW));
                                (self.row_at(index), active_column)
                            }
                            StructureAxis::Columns => {
                                if first < self.first_col || first > self.last_drawn_column {
                                    self.first_col = first;
                                }
                                (active_row, first)
                            }
                        };
                        self.select_cell(location, false);
                        self.load_active();
                        self.history.record(Some(edit));
                        let elapsed = started.elapsed().as_secs_f64() * 1_000.;
                        let unit = if axis == StructureAxis::Rows {
                            "linhas"
                        } else {
                            "colunas"
                        };
                        self.status = format!(
                            "{count} {unit} {label} em {elapsed:.0} ms · Ctrl+Z para desfazer"
                        );
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::Saved(model, path, result, transition) => {
                self.model = Some(model);
                match result {
                    Ok(revision) => {
                        self.title = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        self.file_revision = revision;
                        self.history.mark_saved();
                        self.status = "Pasta de trabalho salva.".into();
                        self.remember_file(&path);
                        self.file = Some(path);
                        if let Some(transition) = transition {
                            self.apply_transition(ctx, transition);
                        }
                    }
                    Err(e) => self.status = e,
                }
            }
            Finished::Copied(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(block) => {
                        let copied = arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.set_text(block.text.clone()));
                        match copied {
                            Ok(()) => {
                                self.clipboard = clipboard_sequence()
                                    .map(|sequence| (sequence, Arc::new(block)));
                                self.status = "Seleção copiada.".into();
                            }
                            Err(err) => self.status = format!("Não foi possível copiar. {err}"),
                        }
                    }
                    Err(err) => self.status = err,
                }
            }
            Finished::ColumnWidthsPasted(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Dimension(edit)));
                        self.load_active();
                        self.status = "Larguras coladas · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => self.status = "As larguras já estão aplicadas.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::RowsFitted(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(Some((edit, count))) => {
                        self.refresh_row_heights();
                        self.keep_scroll_position();
                        self.history.record(Some(SheetEdit::Dimension(edit)));
                        self.status = if count == 1 {
                            "Altura de 1 linha ajustada ao conteúdo.".into()
                        } else {
                            format!("Altura de {count} linhas ajustada ao conteúdo.")
                        };
                    }
                    Ok(None) => self.status = "As alturas já estão ajustadas ao conteúdo.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::ColumnFitted(model, column, result) => {
                let before = model
                    .get_column_width(self.sheet, column)
                    .unwrap_or_default();
                self.model = Some(model);
                match result {
                    Ok(Some(width)) if (f64::from(width) - before).abs() >= 0.5 => {
                        self.resize_dimension(Dimension::Column(column), width);
                    }
                    Ok(Some(_)) => self.status = "A largura já está ajustada ao conteúdo.".into(),
                    Ok(None) => {
                        self.status = "A coluna não tem conteúdo visível para ajustar.".into()
                    }
                    Err(error) => self.status = error,
                }
            }
            Finished::RowVisibility(model, result, first, hidden) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::RowVisibility(edit)));
                        self.refresh_row_visibility((!hidden).then_some(first));
                        self.status = if hidden {
                            "Linhas ocultadas · Ctrl+Z para desfazer"
                        } else {
                            "Linhas reexibidas · Ctrl+Z para desfazer"
                        }
                        .into();
                    }
                    Ok(None) => self.status = "Nenhuma linha mudou de visibilidade.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::BlockEdited(model, result, action) => {
                self.model = Some(model);
                match result {
                    Ok((edit, range)) => self.finish_block_edit(edit, range, action),
                    Err(error) => self.status = error,
                }
            }
            Finished::SelectionEntry(model, result, mut editor) => {
                self.model = Some(model);
                match result {
                    Ok(ValueEntry::Applied(Some(edit))) => {
                        self.finish_block_edit(edit, None, "Seleção preenchida")
                    }
                    Ok(ValueEntry::Applied(None) | ValueEntry::Unchanged) => {
                        self.status = "Nenhuma célula foi alterada.".into();
                    }
                    Ok(ValueEntry::Confirm(confirmation)) => {
                        self.validation_confirmation = Some(PendingValidation {
                            confirmation,
                            inline: None,
                            transition: None,
                        });
                    }
                    Err(error) => {
                        self.status = error.clone();
                        editor.error = Some(error);
                        self.cell_editor = Some(editor);
                        ctx.memory_mut(|memory| memory.request_focus(CellEditor::id()));
                    }
                }
            }
            Finished::Deleted(model, result, count, started) => {
                self.model = Some(model);
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
                match result {
                    Ok(result) => {
                        self.history.record(Some(SheetEdit::Rows(result.edit)));
                        let kept_filter = result.view.is_some();
                        self.filter = result
                            .view
                            .or_else(|| self.model.as_ref()?.saved_view(self.sheet));
                        self.status = format!(
                            "{count} linhas excluídas em {elapsed_ms:.0} ms · Ctrl+Z para desfazer"
                        );
                        self.sync_hidden_rows();
                        let (first, column) = result.anchor;
                        let row = if let Some((filter, visible)) =
                            self.filter.as_ref().filter(|_| kept_filter)
                        {
                            visible
                                .get(visible.partition_point(|&row| row < first))
                                .copied()
                                .or_else(|| visible.last().copied())
                                .unwrap_or(filter.first - 1)
                        } else {
                            let index = self
                                .row_index(first)
                                .min(self.visible_row_count().saturating_sub(1));
                            self.row_at(index)
                        };
                        self.select_cell((row, column), false);
                        self.scroll = Some(self.row_heights.top(self.row_index(row), ROW));
                        if self.measure_delete.is_some() {
                            self.measurement = Some(serde_json::json!({
                                "status":"ok", "excluded":count, "ready_frame_ms":elapsed_ms
                            }));
                        }
                    }
                    Err(err) => {
                        if self.measure_delete.is_some() {
                            self.measurement =
                                Some(serde_json::json!({"status":"error", "error":&err}));
                        }
                        self.status = err;
                        self.restore_view();
                    }
                }
                self.load_active();
            }
            Finished::Tabs(model, result, previous_id) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Tabs(edit)));
                        self.tab_dialog = None;
                        self.finish_tab_change(previous_id);
                        self.status = "Abas atualizadas · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => self.tab_dialog = None,
                    Err(error) => {
                        if let Some(TabDialog::Rename { error: message, .. }) = &mut self.tab_dialog
                        {
                            *message = Some(error);
                        } else {
                            self.tab_dialog = None;
                            self.status = error;
                        }
                    }
                }
            }
            Finished::OutlineChanged(model, result) => {
                self.model = Some(model);
                match result {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::Outline(edit)));
                        self.refresh_row_visibility(None);
                        self.select_visible_column();
                        self.status =
                            "Estrutura de tópicos atualizada · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => self.status = "Estrutura de tópicos sem alterações.".into(),
                    Err(error) => self.status = error,
                }
            }
            Finished::History(model, entry, redo, view, previous_id, result) => {
                self.model = Some(model);
                let edit = &entry.edit;
                let restore_view = matches!(
                    edit,
                    SheetEdit::Rows(_)
                        | SheetEdit::Columns(_)
                        | SheetEdit::Table(_)
                        | SheetEdit::Filter(_)
                        | SheetEdit::Subtotals(_)
                );
                let update_table_view = matches!(edit, SheetEdit::Cells(cells) if cells.changed_table_view())
                    || matches!(edit, SheetEdit::Scenario(changes) if changes.changed_table_view());
                let applied = result.is_ok();
                match result {
                    Ok(()) => {
                        if matches!(edit, SheetEdit::Tabs(_) | SheetEdit::TextImported(_)) {
                            self.finish_tab_change(previous_id);
                        } else if matches!(edit, SheetEdit::Totals(_)) {
                            self.sync_hidden_rows();
                        } else if matches!(edit, SheetEdit::Outline(edit) if edit.sheet() == self.sheet)
                        {
                            self.refresh_row_visibility(None);
                            self.select_visible_column();
                        } else if matches!(edit, SheetEdit::Sort(edit) if edit.sheet() == self.sheet && edit.moves_grouped_columns())
                        {
                            self.select_visible_column();
                        } else if matches!(edit, SheetEdit::RowVisibility(edit) if edit.sheet() == self.sheet)
                            || matches!(edit, SheetEdit::Sort(edit) if edit.sheet() == self.sheet && edit.moves_grouped_rows())
                        {
                            self.refresh_row_visibility(None);
                        } else if let SheetEdit::Dimension(edit) = edit
                            && edit.sheet() == self.sheet
                        {
                            if edit.changes_row_heights() {
                                self.refresh_row_heights();
                                self.keep_scroll_position();
                            } else {
                                self.select_visible_column();
                            }
                        } else if matches!(edit, SheetEdit::Panes { sheet, .. } if *sheet == self.sheet as usize)
                            || matches!(edit, SheetEdit::View { sheet, .. } | SheetEdit::Headings { sheet, .. } if *sheet == self.sheet)
                        {
                            self.keep_scroll_position();
                        } else if matches!(edit, SheetEdit::ShowFormulas { sheet, .. } if *sheet == self.sheet)
                        {
                            self.refresh_formula_view();
                        }
                        self.status = if redo {
                            "Alteração refeita."
                        } else {
                            "Alteração desfeita."
                        }
                        .into();
                    }
                    Err(err) => self.status = err,
                }
                self.history.finish(entry, redo, applied);
                if applied && restore_view {
                    self.set_restored_view(view);
                    self.scroll = Some(0.);
                } else if applied && update_table_view {
                    self.filter = view;
                }
                self.load_active();
            }
            Finished::Error(e) => {
                self.status = if self.can_recover_view() {
                    format!(
                        "Falha na operação · {e} Última visualização · Abra o arquivo novamente em Arquivo."
                    )
                } else {
                    format!("Falha na operação · {e}")
                };
            }
        }
        opened_workbook
    }

    fn load(&mut self, model: Book, title: String) {
        let sheet = model.active_tab();
        self.tab_strip_view = model.tab_strip_view();
        self.restore_tab_strip = true;
        self.model = Some(model);
        self.last_grid = busy_view::PanelView::default();
        self.last_tabs = busy_view::PanelView::default();
        self.last_grid_zoom = book::DEFAULT_ZOOM;
        self.page_break_view = page_break_ui::View::default();
        self.grid_viewport = GridViewport::default();
        self.selection_summary = None;
        self.header_resize = None;
        self.file = None;
        self.file_revision = None;
        self.title = title;
        self.limitations.clear();
        self.history = EditHistory::default();
        self.filter = None;
        self.picker = None;
        self.color_filter = None;
        self.conditions = None;
        self.sort_dialog = None;
        self.advanced_filter_dialog = None;
        self.consolidate_dialog = None;
        self.goal_seek_dialog = None;
        self.data_table_dialog = None;
        self.text_import_dialog = None;
        self.text_export_dialog = None;
        self.formula_audit = formula_audit_ui::AuditView::default();
        self.formula_checker = None;
        self.formula_evaluation = None;
        self.watch_window = watch_ui::WatchWindow::default();
        self.scenarios_dialog = None;
        self.duplicates_dialog = None;
        self.series_dialog = None;
        self.format_dialog = None;
        self.conditional_dialog = None;
        self.find_dialog = None;
        self.names_dialog = None;
        self.formula_names = None;
        self.selection_names_dialog = None;
        self.go_to_dialog = None;
        self.address_draft = None;
        self.table_dialog = None;
        self.totals_dialog = None;
        self.subtotal_dialog = None;
        self.print_titles = None;
        self.page_setup = None;
        self.print_preview = None;
        self.tab_dialog = None;
        self.tab_drag = None;
        self.tab_divider_drag = None;
        self.revealed_tab = None;
        self.tab_overflow = [false; 2];
        self.structure_dialog = None;
        self.delete_dialog = None;
        self.merge_confirmation = None;
        self.validation_choices = None;
        self.validation_confirmation = None;
        self.validation_setup = None;
        self.validation_prompt_dismissed = None;
        self.validation_circles.clear();
        self.text_columns = None;
        self.text_columns_review = None;
        self.cell_editor = None;
        self.clipboard = None;
        self.paste_special = None;
        self.filter_text.clear();
        self.show_tab(sheet);
    }

    fn restore_sheet_position(&mut self) {
        let position = self
            .model
            .as_ref()
            .and_then(|book| book.sheet_position(self.sheet));
        if let Some(position) = position {
            self.select_cell(position.active, false);
        }
        self.restore_view();
        let Some(position) = position else { return };
        if self.hidden_rows.binary_search(&position.active.0).is_err() {
            self.select_cell(position.active, false);
            let anchor = (position.range.top, position.range.left);
            let end = (position.range.bottom, position.range.right);
            if anchor != end {
                self.selection_anchor = (anchor != self.active).then_some(anchor);
                self.selection_end = end;
            }
        }
        let (frozen_rows, frozen_columns) = self.frozen_panes();
        let index = self.row_index(position.top_left.0.max(frozen_rows + 1));
        self.scroll = Some(self.row_heights.top(index, ROW));
        self.first_col = position.top_left.1.max(frozen_columns + 1);
        self.restore_column = None;
    }

    fn remember_sheet_position(&mut self) {
        if self.model.is_none() {
            return;
        }
        let (frozen_rows, frozen_columns) = self.frozen_panes();
        let row_index = self.scroll.map_or(self.drawn_rows.start, |pos| {
            self.row_heights
                .index_at(pos, self.visible_row_count().max(1), ROW)
        });
        let range = self.selection();
        let position = SheetPosition {
            active: self.active,
            range,
            top_left: (
                self.row_at(row_index).max(frozen_rows + 1),
                self.first_col.max(frozen_columns + 1),
            ),
        };
        self.model
            .as_mut()
            .unwrap()
            .set_sheet_position(self.sheet, position)
            .expect("grid position is within the current worksheet");
    }

    fn restore_view(&mut self) {
        let view = self.model.as_ref().and_then(|book| {
            book.saved_view_at(self.sheet, self.active.0, self.active.1)
                .or_else(|| book.saved_view(self.sheet))
        });
        self.set_restored_view(view);
    }

    fn set_restored_view(&mut self, view: Option<(Filter, Vec<i32>)>) {
        self.filter = view;
        self.sync_hidden_rows();
        self.restore_column = None;
        if let Some((filter, _)) = &self.filter {
            let header = (filter.first - 1, filter.column);
            self.restore_column = Some(header.1);
            self.select_cell(header, false);
        }
        if self.hidden_rows.binary_search(&self.active.0).is_ok() && self.visible_row_count() != 0 {
            let next = self
                .row_index(self.active.0)
                .min(self.visible_row_count() - 1);
            self.select_cell((self.row_at(next), self.active.1), false);
        }
    }

    fn clear_filter(&mut self, ctx: &egui::Context) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        self.start(ctx.clone(), "Limpando filtro…", move || {
            let result = model.edit_clear_filter_at(sheet, row, column);
            Finished::Filtered(model, result)
        });
    }

    fn open_advanced_filter(&mut self, ctx: &egui::Context) {
        if !self.require_single_area() {
            return;
        }
        let (sheet, selection) = (self.sheet, self.selection());
        let Some(model) = self.model.take() else {
            return;
        };
        self.start(
            ctx.clone(),
            "Identificando o intervalo da lista…",
            move || {
                let result = model.advanced_filter_options(sheet, selection);
                Finished::AdvancedOptions(model, result)
            },
        );
    }

    fn show_advanced_filter(&mut self, ctx: &egui::Context) {
        use advanced_filter_ui::{Action, CopyReview};
        let Some(dialog) = &mut self.advanced_filter_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.is_none()) {
            Some(Action::Close) => self.advanced_filter_dialog = None,
            Some(Action::Back) => dialog.review = None,
            Some(Action::Apply(options, destination)) => {
                dialog.error = None;
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(ctx.clone(), "Avaliando o filtro avançado…", move || {
                    let result = model.plan_advanced_filter(sheet, options).and_then(|plan| {
                        let Some(destination) = destination else {
                            return model
                                .apply_advanced_filter(plan)
                                .map(AdvancedOutcome::InPlace);
                        };
                        let (output, _, overwrite) =
                            model.plan_advanced_copy(&plan, destination)?;
                        if overwrite {
                            Ok(AdvancedOutcome::Review(CopyReview {
                                plan,
                                destination,
                                output,
                            }))
                        } else {
                            model
                                .copy_advanced_filter(plan, destination)
                                .map(|(edit, area)| AdvancedOutcome::Copied(edit, area))
                        }
                    });
                    Finished::AdvancedFiltered(model, result)
                });
            }
            Some(Action::Confirm) => {
                let Some(review) = dialog.review.take() else {
                    return;
                };
                let Some(mut model) = self.model.take() else {
                    return;
                };
                self.start(
                    ctx.clone(),
                    "Copiando os registros filtrados…",
                    move || {
                        let result = model
                            .copy_advanced_filter(review.plan, review.destination)
                            .map(|(edit, area)| AdvancedOutcome::Copied(edit, area));
                        Finished::AdvancedFiltered(model, result)
                    },
                );
            }
            None => {}
        }
    }

    fn open_consolidation(&mut self) {
        if self.model.is_some() {
            let (row, col) = self.active;
            let column = number_to_column(col).expect("valid active column");
            self.consolidate_dialog = Some(consolidate_ui::Dialog::new(
                self.sheet,
                format!("{column}{row}"),
            ));
        }
    }

    fn show_consolidation(&mut self, ctx: &egui::Context) {
        use consolidate_ui::Action;
        let Some(dialog) = &mut self.consolidate_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.as_ref()) {
            Some(Action::Plan(sources, options, at)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(ctx.clone(), "Calculando a consolidação…", move || {
                    let result = model.plan_consolidation(sheet, at, &sources, options);
                    Finished::ConsolidationPrepared(model, result)
                });
            }
            Some(Action::Apply(plan)) => self.apply_consolidation(ctx, plan, true),
            Some(Action::Close) => self.consolidate_dialog = None,
            None => {}
        }
    }

    fn apply_consolidation(
        &mut self,
        ctx: &egui::Context,
        plan: book::ConsolidationPlan,
        replace: bool,
    ) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        self.start(
            ctx.clone(),
            "Gravando os resultados da consolidação…",
            move || {
                let result = model.apply_consolidation(plan, replace);
                Finished::ConsolidationApplied(model, result)
            },
        );
    }

    fn open_goal_seek(&mut self) {
        if let Some(model) = &self.model {
            self.goal_seek_dialog = Some(goal_seek_ui::Dialog::new(
                self.sheet,
                self.active,
                model.get_locale(),
            ));
        }
    }

    fn show_goal_seek(&mut self, ctx: &egui::Context) {
        use goal_seek_ui::Action;
        let Some(dialog) = &mut self.goal_seek_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.is_none()) {
            Some(Action::Close) => self.goal_seek_dialog = None,
            Some(Action::Search(request)) => {
                let Some(model) = self.model.take() else {
                    return;
                };
                self.start(ctx.clone(), "Buscando valor para a meta…", move || {
                    let result = model.plan_goal_seek(request);
                    Finished::GoalSearched(model, result)
                });
            }
            Some(Action::Apply(plan)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                self.start(ctx.clone(), "Aplicando o valor sugerido…", move || {
                    let result = model.apply_goal_seek(plan);
                    Finished::GoalApplied(model, result)
                });
            }
            None => {}
        }
    }

    fn open_data_table(&mut self) {
        if !self.require_single_area() {
            return;
        }
        let Some(model) = &self.model else {
            return;
        };
        let table = model.data_table_at(self.sheet, self.active);
        let options = table.map_or(
            book::DataTableOptions {
                range: self.selection(),
                row_input: None,
                column_input: None,
            },
            |table| table.options,
        );
        let existing = table.map(|table| (table.body.top, table.body.left));
        self.data_table_dialog = Some(data_table_ui::Dialog::new(options, existing));
    }

    fn apply_data_table(&mut self, ctx: &egui::Context, plan: book::DataTablePlan, replace: bool) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Calculando a Tabela de Dados…", move || {
            let result = model.apply_data_table(plan, replace);
            Finished::DataTableChanged(model, result, "Tabela de Dados calculada")
        });
    }

    fn show_data_table(&mut self, ctx: &egui::Context) {
        use data_table_ui::Action;
        let Some(dialog) = &mut self.data_table_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.is_none()) {
            Some(Action::Close) => self.data_table_dialog = None,
            Some(Action::Apply(plan)) => self.apply_data_table(ctx, plan, true),
            Some(Action::Prepare(options)) => {
                let Some(model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(
                    ctx.clone(),
                    "Conferindo o intervalo da tabela…",
                    move || {
                        let result = model.plan_data_table(sheet, options);
                        Finished::DataTablePrepared(model, result)
                    },
                );
            }
            Some(Action::Remove(anchor)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(ctx.clone(), "Removendo a Tabela de Dados…", move || {
                    let result = model.remove_data_table(sheet, anchor);
                    Finished::DataTableChanged(model, result, "Tabela de Dados removida")
                });
            }
            None => {}
        }
    }

    fn open_scenarios(&mut self) {
        if let Some(book) = &self.model {
            self.scenarios_dialog = Some(scenarios_ui::Dialog::new(
                self.sheet,
                self.selection(),
                book.selected_scenario(self.sheet),
            ));
        }
    }

    fn show_scenarios(&mut self, ctx: &egui::Context) {
        use scenarios_ui::{Action, Change};
        let Some(dialog) = &mut self.scenarios_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.as_ref()) {
            Some(Action::Close) => self.scenarios_dialog = None,
            Some(Action::Change(action)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(ctx.clone(), "Atualizando os cenários…", move || {
                    let status = action.status();
                    let result = match action {
                        Change::Save(existing, draft) => {
                            model.edit_scenario(sheet, existing, draft)
                        }
                        Change::Show(index) => model.show_scenario(sheet, index),
                        Change::Delete(index) => model.delete_scenario(sheet, index),
                        Change::Merge(source) => model.merge_scenarios(sheet, source),
                    };
                    Finished::ScenarioChanged(model, result, status)
                });
            }
            Some(Action::Summary(results)) => {
                self.remember_sheet_position();
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                let previous_id = model.workbook.worksheets[sheet as usize].sheet_id;
                self.start(ctx.clone(), "Comparando os cenários…", move || {
                    let result = model.edit_scenario_summary(sheet, &results);
                    Finished::ScenarioSummary(model, result, previous_id)
                });
            }
            None => {}
        }
    }

    fn clear_sheet_filters(&mut self, ctx: &egui::Context) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        self.start(ctx.clone(), "Limpando filtros da aba…", move || {
            let result = model.edit_clear_sheet_filters(sheet);
            Finished::SheetFiltersCleared(model, result)
        });
    }

    fn open_subtotal_dialog(&mut self, ctx: &egui::Context) {
        if !self.require_single_area() {
            return;
        }
        let Some(model) = self.model.take() else {
            return;
        };
        let (sheet, selection, active) = (self.sheet, self.selection(), self.active);
        self.start(
            ctx.clone(),
            "Identificando a lista para subtotais…",
            move || {
                let result = (|| {
                    let existing = model.existing_subtotals(sheet, active)?;
                    let replacing = existing.is_some().then_some(active);
                    let options = if let Some(existing) = existing {
                        existing
                    } else {
                        let area = model.subtotal_target(sheet, selection, active)?;
                        book::SubtotalOptions {
                            area,
                            group_by: area.left,
                            subgroup_by: None,
                            columns: vec![area.right],
                            function: book::SubtotalFunction::Sum,
                            page_break_between_groups: false,
                            summary_below: model.workbook.worksheets[sheet as usize]
                                .outline
                                .summary_below,
                        }
                    };
                    let area = options.area;
                    let headers = (area.left..=area.right)
                        .map(|column| {
                            let letter = number_to_column(column).unwrap_or_default();
                            let heading = model
                                .get_formatted_cell_value(sheet, area.top, column)
                                .unwrap_or_default();
                            let label = if heading.is_empty() {
                                letter
                            } else {
                                format!("{letter} · {heading}")
                            };
                            (column, label)
                        })
                        .collect();
                    Ok(subtotal_ui::Dialog::new(options, headers, replacing))
                })();
                Finished::SubtotalOptions(model, result)
            },
        );
    }

    fn show_subtotal_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.subtotal_dialog else {
            return;
        };
        if let Some(action) = dialog.show(ctx) {
            self.subtotal_dialog = None;
            self.change_subtotals(ctx, action);
        }
    }

    fn change_subtotals(&mut self, ctx: &egui::Context, action: subtotal_ui::Action) {
        let message = match action {
            subtotal_ui::Action::Apply(_, Some(_)) => "Substituindo subtotais…",
            subtotal_ui::Action::Apply(_, None) => "Inserindo subtotais…",
            subtotal_ui::Action::Remove(_) => "Removendo subtotais…",
            subtotal_ui::Action::Cancel => return,
        };
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        self.start(ctx.clone(), message, move || {
            let result = match action {
                subtotal_ui::Action::Apply(options, replacing) => {
                    let (edit, message) = if let Some(active) = replacing {
                        (
                            model.replace_subtotals(sheet, active, options),
                            "substituídos",
                        )
                    } else {
                        (model.insert_subtotals(sheet, options), "inseridos")
                    };
                    edit.map(|edit| {
                        let status = format!(
                            "{} subtotais e um total geral {message} · Ctrl+Z para desfazer",
                            edit.subtotal_count(),
                        );
                        (SheetEdit::Subtotals(edit), status)
                    })
                }
                subtotal_ui::Action::Remove(active) => {
                    model.remove_subtotals(sheet, active).map(|(edit, count)| {
                        let status = format!(
                            "{} subtotais e um total geral removidos · Ctrl+Z para desfazer",
                            count - 1
                        );
                        (SheetEdit::Rows(edit), status)
                    })
                }
                subtotal_ui::Action::Cancel => unreachable!(),
            };
            let view = if result.is_ok() {
                model
                    .saved_view_at(sheet, row, column)
                    .or_else(|| model.saved_view(sheet))
            } else {
                None
            };
            Finished::SubtotalsChanged(model, result, view)
        });
    }

    fn show_totals_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.totals_dialog else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new("table_totals".into()).show(ctx, |ui| {
            ui.heading(format!("Totais da tabela {}", dialog.table.name));
            ui.checkbox(&mut dialog.visible, "Mostrar linha de totais");
            if dialog.table.visible && dialog.table.filtered && !dialog.visible {
                ui.label("Com o filtro ativo, ocultar os totais remove a linha inteira da planilha, incluindo as células ao lado.");
            }
            ui.add_enabled_ui(dialog.visible, |ui| {
                ui.label(format!("Função da coluna {}", dialog.table.column));
                egui::ComboBox::from_id_salt("table_totals_function")
                    .selected_text(
                        dialog
                            .choice
                            .map_or("Manter configuração", total_function_label),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut dialog.choice, None, "Manter configuração");
                        for option in TotalFunction::OPTIONS {
                            ui.selectable_value(
                                &mut dialog.choice,
                                Some(option),
                                total_function_label(option),
                            );
                        }
                    });
            });
            ui.horizontal(|ui| {
                cancel = ui.button("Cancelar").clicked();
                apply = ui.button("Aplicar").clicked();
            });
        });
        if apply {
            let dialog = self.totals_dialog.take().unwrap();
            let Some(mut book) = self.model.take() else {
                return;
            };
            let sheet = self.sheet;
            let choice = dialog.choice.filter(|_| dialog.visible);
            self.start(ctx.clone(), "Atualizando totais…", move || {
                let result = book.edit_totals(sheet, dialog.anchor, dialog.visible, choice);
                Finished::TotalsChanged(book, result)
            });
        } else if cancel || modal.should_close() {
            self.totals_dialog = None;
        }
    }

    fn load_active(&mut self) {
        let single = self.single_selection();
        self.active = self.merge_anchor(self.active);
        if single {
            self.selection_end = self.active;
        }
        if let Some(model) = &self.model {
            self.input = model
                .data_table_formula_label(self.sheet, self.active)
                .unwrap_or_else(|| {
                    model
                        .get_localized_cell_content(self.sheet, self.active.0, self.active.1)
                        .unwrap_or_default()
                });
        }
    }

    fn set_frozen_panes(&mut self, rows: i32, columns: i32) {
        let Some(book) = &mut self.model else { return };
        let sheet = self.sheet as usize;
        let worksheet = &mut book.workbook.worksheets[sheet];
        if (worksheet.frozen_rows, worksheet.frozen_columns) == (rows, columns) {
            return;
        }
        let mut edit = SheetEdit::Panes {
            sheet,
            rows,
            columns,
        };
        edit.swap(book).expect("active worksheet exists");
        self.history.record(Some(edit));
        self.keep_scroll_position();
        self.status = if rows == 0 && columns == 0 {
            "Painéis descongelados."
        } else {
            "Painéis congelados."
        }
        .into();
    }

    fn keep_scroll_position(&mut self) {
        self.scroll = Some(self.row_heights.top(self.drawn_rows.start, ROW));
    }

    fn refresh_row_heights(&mut self) {
        if let Some(book) = &self.model
            && let Ok(sheet) = book.workbook.worksheet(self.sheet)
        {
            self.row_heights = RowHeights::new(sheet, &self.hidden_rows, ROW);
        }
    }

    fn resize_dimension(&mut self, dimension: Dimension, pixels: f32) {
        let Some(book) = &mut self.model else { return };
        match book.resize_dimension(self.sheet, dimension, pixels) {
            Ok(edit) => {
                if matches!(dimension, Dimension::Row(_)) {
                    self.refresh_row_heights();
                    self.keep_scroll_position();
                }
                self.status = match dimension {
                    Dimension::Row(row) => format!("Altura da linha {row} ajustada."),
                    Dimension::Column(column) => format!(
                        "Largura da coluna {} ajustada.",
                        number_to_column(column).unwrap()
                    ),
                };
                self.history.record(Some(SheetEdit::Dimension(edit)));
            }
            Err(error) => self.status = error,
        }
    }

    fn fit_row_selection(&mut self, ctx: &egui::Context, header: Option<i32>) {
        if self.cell_editor.is_some() || !self.limitations.is_empty() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let selection = self.selection_areas.clone();
        let range = selection
            .as_ref()
            .map_or_else(|| self.selection(), |areas| areas.bounds());
        let in_selection = header.is_none_or(|row| {
            selection.as_ref().map_or_else(
                || (range.top..=range.bottom).contains(&row),
                |areas| areas.has_row(row),
            )
        });
        let (rows, areas) = if in_selection {
            (range.top..=range.bottom, selection)
        } else {
            let row = header.expect("a header outside the selection");
            (row..=row, None)
        };
        let sheet = self.sheet;
        let definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        self.start(ctx.clone(), "Ajustando altura ao conteúdo…", move || {
            let result =
                grid_style::autofit_rows(&mut model, sheet, rows, areas.as_deref(), definitions);
            Finished::RowsFitted(model, result)
        });
    }

    fn fit_column(&mut self, ctx: &egui::Context, column: i32) {
        let Some(model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        let hidden_rows = self.hidden_rows.clone();
        let definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        self.start(
            ctx.clone(),
            "Ajustando largura ao conteúdo…",
            move || {
                let result =
                    grid_style::fit_column(&model, sheet, column, &hidden_rows, definitions);
                Finished::ColumnFitted(model, column, result)
            },
        );
    }

    fn select_visible_column(&mut self) {
        let Some(book) = &self.model else { return };
        let (row, column) = self.active;
        let visible = |column| !book.is_column_hidden(self.sheet, column).unwrap_or(false);
        if !visible(column)
            && let Some(neighbor) = (column + 1..=16_384)
                .chain((1..column).rev())
                .find(|&col| visible(col))
        {
            self.first_col = self.first_col.min(neighbor);
            self.select_cell((row, neighbor), false);
            self.reveal_cell(self.active);
        }
    }

    fn rows_to_reveal(&self, first: i32, last: i32) -> Option<(i32, i32)> {
        let start = self.row_index(first);
        let end = self.row_index(last + 1);
        let first = if start == 0 {
            1
        } else {
            self.row_at(start - 1) + 1
        };
        let last = if end == self.visible_row_count() {
            1_048_576
        } else {
            self.row_at(end) - 1
        };
        let hidden = self.hidden_rows.partition_point(|&row| row < first);
        self.hidden_rows
            .get(hidden)
            .is_some_and(|&row| row <= last)
            .then_some((first, last))
    }

    fn change_outline(
        &mut self,
        ctx: &egui::Context,
        axis: book::OutlineAxis,
        action: book::OutlineAction,
    ) {
        if matches!(
            action,
            book::OutlineAction::Group(..) | book::OutlineAction::Ungroup(..)
        ) && !self.require_single_area()
        {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        self.start(
            ctx.clone(),
            "Atualizando estrutura de tópicos…",
            move || {
                let result = model.edit_outline(sheet, axis, action);
                Finished::OutlineChanged(model, result)
            },
        );
    }

    fn edit_row_visibility(&mut self, ctx: &egui::Context, first: i32, last: i32, hidden: bool) {
        if !self.require_single_area() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        let label = if hidden {
            "Ocultando linhas…"
        } else {
            "Reexibindo linhas…"
        };
        self.start(ctx.clone(), label, move || {
            let result = model.edit_rows_hidden(sheet, first, last, hidden);
            Finished::RowVisibility(model, result, first, hidden)
        });
    }

    fn refresh_row_visibility(&mut self, reveal_from: Option<i32>) {
        let mut top = self.row_at(self.drawn_rows.start);
        if let Some(first) = reveal_from {
            top = top.min(first);
        }
        self.sync_hidden_rows();
        if let Some((filter, visible)) = &mut self.filter {
            *visible = self.model.as_ref().unwrap().visible_filter_rows(filter);
        }
        self.scroll = Some(self.row_heights.top(self.row_index(top), ROW));
        if self.hidden_rows.binary_search(&self.active.0).is_ok() && self.visible_row_count() != 0 {
            let index = self
                .row_index(self.active.0)
                .min(self.visible_row_count() - 1);
            let selection = (self.row_at(index), self.active.1);
            self.select_cell(selection, false);
            self.reveal_cell(selection);
        }
        self.load_active();
    }

    fn edit_column_visibility(&mut self, first: i32, last: i32, hidden: bool) {
        if !self.require_single_area() {
            return;
        }
        let Some(book) = &mut self.model else { return };
        match book.edit_columns_hidden(self.sheet, first, last, hidden) {
            Ok(Some(edit)) => {
                self.history.record(Some(SheetEdit::Dimension(edit)));
                self.select_visible_column();
                if !hidden {
                    self.first_col = self.first_col.min(first);
                }
                self.load_active();
                self.status = if hidden {
                    "Colunas ocultadas · Ctrl+Z para desfazer"
                } else {
                    "Colunas reexibidas · Ctrl+Z para desfazer"
                }
                .into();
            }
            Ok(None) => {}
            Err(error) => self.status = error,
        }
    }

    fn sheet_view(&self) -> (u16, bool) {
        self.model
            .as_ref()
            .map_or((self.last_grid_zoom, true), |book| {
                let grid_lines = book
                    .workbook
                    .worksheet(self.sheet)
                    .is_ok_and(|sheet| sheet.show_grid_lines);
                (book.sheet_zoom(self.sheet), grid_lines)
            })
    }

    fn can_recover_view(&self) -> bool {
        self.model.is_none() && self.task.is_none() && self.last_grid.available()
    }

    fn change_sheet_view(&mut self, zoom: u16, grid_lines: bool) {
        let before = self.sheet_view();
        if before == (zoom, grid_lines) {
            return;
        }
        let Some(book) = &mut self.model else {
            return;
        };
        let mut edit = SheetEdit::View {
            sheet: self.sheet,
            zoom,
            grid_lines,
        };
        match edit.swap(book) {
            Ok(()) => {
                if before.0 != zoom {
                    self.keep_scroll_position();
                }
                self.history.record(Some(edit));
                self.status = if before.0 != zoom {
                    format!("Zoom da aba · {zoom}%")
                } else if grid_lines {
                    "Linhas de grade visíveis.".into()
                } else {
                    "Linhas de grade ocultas.".into()
                };
            }
            Err(error) => self.status = error,
        }
    }

    fn zoom_to_selection(&mut self) {
        let Some(model) = &self.model else { return };
        let size = self.grid_viewport.size;
        if size.x <= 0. || size.y <= 0. {
            return;
        }
        let worksheet = &model.workbook.worksheets[self.sheet as usize];
        let headings = model.sheet_headings(self.sheet);
        let range = self.selection();
        let (frozen_rows, frozen_columns) = self.frozen_panes();
        let column_scale = grid_style::formula_column_scale(model.sheet_shows_formulas(self.sheet));
        let column_width = |column| grid_column_width(worksheet, column, column_scale);
        let width_limit = size.x * f32::from(book::DEFAULT_ZOOM) / f32::from(book::MIN_ZOOM);
        let width = |first, last| {
            let mut width = 0.;
            for column in first..=last {
                width += column_width(column);
                if width > width_limit {
                    break;
                }
            }
            width
        };
        let row_top = |row| self.row_heights.top(self.row_index(row), ROW);
        let left = range.left.max(frozen_columns + 1);
        let first_scrollable_row = range.top.max(frozen_rows + 1);
        let bottom = row_top(range.bottom + 1);
        let scroll_width = width(left, range.right);
        if scroll_width + width(range.left, frozen_columns.min(range.right)) <= 0.
            || bottom <= row_top(range.top)
        {
            self.status = "A seleção está oculta.".into();
            return;
        }
        let frozen_width = width(1, frozen_columns.min(range.right));
        let frozen_height = row_top(frozen_rows + 1);
        let scroll_top = row_top(first_scrollable_row);
        let required = Vec2::new(
            frozen_width + scroll_width,
            if range.bottom <= frozen_rows {
                // The grid keeps space for at least one scrolling row below the frozen area.
                bottom + ROW
            } else {
                frozen_height + bottom - scroll_top
            },
        );
        let scale = |zoom| f32::from(zoom) / f32::from(book::DEFAULT_ZOOM);
        let room = |zoom| (size - grid_heading_size(scale(zoom), headings)) / scale(zoom);
        let zoom = (book::MIN_ZOOM..=book::MAX_ZOOM)
            .rev()
            .find(|&zoom| {
                let available = room(zoom);
                required.x <= available.x && required.y <= available.y
            })
            .unwrap_or(book::MIN_ZOOM);
        let spare = (room(zoom) - required).max(Vec2::ZERO) / 2.;
        let mut first_col = left;
        let mut remaining = spare.x;
        if scroll_width > 0. {
            for column in (frozen_columns + 1..left).rev() {
                let width = column_width(column);
                if width > remaining {
                    break;
                }
                remaining -= width;
                first_col = column;
            }
            first_col = (first_col..=range.right)
                .find(|&column| column_width(column) > 0.)
                .unwrap_or(left);
        }
        let grid_lines = worksheet.show_grid_lines;
        self.change_sheet_view(zoom, grid_lines);
        if scroll_width > 0. {
            self.first_col = first_col;
            self.restore_column = None;
        }
        if bottom > scroll_top {
            let target = (scroll_top - spare.y).max(frozen_height);
            let row = self
                .row_heights
                .index_at(target, self.visible_row_count(), ROW);
            let top = self.row_heights.top(row, ROW);
            // Start on a whole row so zoom changes and saving preserve the fitted position.
            let first = row + usize::from(top < target);
            self.scroll = Some(self.row_heights.top(first, ROW).next_up());
        }
        self.status = format!("Zoom na seleção · {zoom}%");
    }

    fn toggle_sheet_formulas(&mut self) {
        let Some(book) = &mut self.model else { return };
        let show = !book.sheet_shows_formulas(self.sheet);
        let mut edit = SheetEdit::ShowFormulas {
            sheet: self.sheet,
            show,
        };
        match edit.swap(book) {
            Ok(()) => {
                if self.limitations.is_empty() {
                    self.history.record(Some(edit));
                }
                self.refresh_formula_view();
                self.status = if show {
                    "Mostrando fórmulas na aba."
                } else {
                    "Mostrando resultados na aba."
                }
                .into();
            }
            Err(error) => self.status = error,
        }
    }

    fn refresh_formula_view(&mut self) {
        self.header_resize = None;
        if (self.first_col..=self.last_drawn_column).contains(&self.active.1) {
            self.restore_column = Some(self.active.1);
        }
    }

    fn change_sheet_headings(&mut self, visible: bool) {
        let Some(book) = &mut self.model else { return };
        if book.sheet_headings(self.sheet) == visible {
            return;
        }
        let mut edit = SheetEdit::Headings {
            sheet: self.sheet,
            visible,
        };
        match edit.swap(book) {
            Ok(()) => {
                self.keep_scroll_position();
                self.history.record(Some(edit));
                self.status = if visible {
                    "Títulos visíveis."
                } else {
                    "Títulos ocultos."
                }
                .into();
            }
            Err(error) => self.status = error,
        }
    }

    fn change_print_area(&mut self, area: Option<GridRange>) {
        if area.is_some() && !self.require_single_area() {
            return;
        }
        let Some(book) = &mut self.model else { return };
        if !self.limitations.is_empty() {
            return;
        }
        match book.edit_print_area(self.sheet, area) {
            Ok(Some(edit)) => {
                self.history.record(Some(SheetEdit::PrintRanges(edit)));
                self.status = if area.is_some() {
                    "Área de impressão definida."
                } else {
                    "Área de impressão limpa."
                }
                .into();
            }
            Ok(None) => {}
            Err(error) => self.status = error,
        }
    }

    fn open_page_setup(&mut self, tab: page_setup_ui::Tab) {
        let Some(book) = &self.model else { return };
        self.page_setup = Some(page_setup_ui::Dialog::new(
            self.sheet,
            book.page_settings(self.sheet),
            book.print_header_footer(self.sheet),
            tab,
        ));
    }

    fn show_page_setup(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.page_setup else {
            return;
        };
        if self.pending_transition.is_some() {
            return;
        }
        match dialog.show(ctx) {
            Some(page_setup_ui::Action::Apply(settings)) => {
                let Some(book) = &mut self.model else { return };
                match book.edit_print_configuration(
                    dialog.sheet,
                    settings,
                    dialog.header_footer_settings(),
                ) {
                    Ok(edit) => {
                        if let Some(edit) = edit {
                            self.history.record(Some(SheetEdit::PageSettings(edit)));
                            self.status = "Configuração de página atualizada.".into();
                        }
                        self.page_setup = None;
                    }
                    Err(error) => dialog.error = Some(error),
                }
            }
            Some(page_setup_ui::Action::Cancel) => self.page_setup = None,
            None => {}
        }
    }

    fn open_print_titles(&mut self) {
        let Some(book) = &self.model else { return };
        self.print_titles = Some(print_titles_ui::Dialog::new(
            self.sheet,
            book.print_title_references(self.sheet),
        ));
    }

    fn show_print_titles(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.print_titles else {
            return;
        };
        if dialog.picking() || self.pending_transition.is_some() {
            return;
        }
        match dialog.show(ctx) {
            Some(print_titles_ui::Action::Apply) => {
                let Some(book) = &mut self.model else { return };
                match book.edit_print_titles(dialog.sheet, &dialog.rows, &dialog.columns) {
                    Ok(edit) => {
                        if let Some(edit) = edit {
                            self.history.record(Some(SheetEdit::PrintRanges(edit)));
                            self.status = "Títulos de impressão atualizados.".into();
                        }
                        self.print_titles = None;
                    }
                    Err(error) => dialog.error = Some(error),
                }
            }
            Some(print_titles_ui::Action::Cancel) => self.print_titles = None,
            None => {}
        }
    }

    fn page_break_view_enabled(&self) -> bool {
        self.model
            .as_ref()
            .is_some_and(|model| model.sheet_in_page_break_preview(self.sheet))
    }

    fn set_page_break_view(&mut self, enabled: bool) {
        if self.cell_editor.is_some() || self.page_break_view_enabled() == enabled {
            return;
        }
        let Some(book) = &mut self.model else { return };
        let mut edit = SheetEdit::PageBreakView {
            sheet: self.sheet,
            enabled,
        };
        match edit.swap(book) {
            Ok(()) => {
                if self.limitations.is_empty() {
                    self.history.record(Some(edit));
                }
                self.status = if enabled {
                    "Visualização da Quebra de Página."
                } else {
                    "Modo Normal."
                }
                .into();
            }
            Err(error) => self.status = error,
        }
    }

    fn move_page_break(&mut self, action: page_break_ui::Move) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(book) = &mut self.model else { return };
        match book.move_page_break(
            self.sheet,
            action.direction,
            action.area,
            action.before,
            action.manual_at,
            action.destination,
        ) {
            Ok(Some(edit)) => {
                self.history.record(Some(SheetEdit::PageBreaks(edit)));
                self.status = if action.destination.is_some() {
                    "Quebra de página movida."
                } else {
                    "Quebra de página removida."
                }
                .into();
            }
            Err(error) => self.status = error,
            Ok(None) => {}
        }
    }

    fn change_page_breaks(&mut self, action: PageBreakAction) {
        if !self.limitations.is_empty()
            || (!matches!(action, PageBreakAction::Reset) && !self.require_single_area())
        {
            return;
        }
        let selection = self.selection();
        let Some(book) = &mut self.model else { return };
        match book.edit_page_breaks(self.sheet, selection, action) {
            Ok(Some(edit)) => {
                self.history.record(Some(SheetEdit::PageBreaks(edit)));
                self.status = match action {
                    PageBreakAction::Insert => "Quebra de página inserida.",
                    PageBreakAction::Remove => "Quebra de página removida.",
                    PageBreakAction::Reset => "Quebras manuais removidas da planilha.",
                }
                .into();
            }
            Ok(None) if matches!(action, PageBreakAction::Insert) => {
                self.status =
                    "Escolha uma posição de quebra ainda livre dentro da planilha.".into();
            }
            Ok(None) => self.status = "Nenhuma quebra manual na posição selecionada.".into(),
            Err(error) => self.status = error,
        }
    }

    fn frozen_panes(&self) -> (i32, i32) {
        self.model
            .as_ref()
            .and_then(|book| book.workbook.worksheets.get(self.sheet as usize))
            .map_or((0, 0), |worksheet| {
                (
                    worksheet.frozen_rows.clamp(0, 1_048_575),
                    worksheet.frozen_columns.clamp(0, 16_383),
                )
            })
    }

    fn select_cell(&mut self, location: (i32, i32), extend: bool) {
        if self.selection_areas.take().is_some() {
            self.selection_summary = None;
        }
        if !extend {
            let anchor = self.merge_anchor(location);
            self.active = anchor;
            self.selection_anchor = None;
            self.selection_end = anchor;
        } else {
            self.selection_anchor = None;
            self.selection_end = location;
        }
    }

    fn single_selection(&self) -> bool {
        self.selection_areas.is_none()
            && self.selection_anchor.is_none()
            && self.active == self.selection_end
    }

    fn require_single_area(&mut self) -> bool {
        if self.selection_areas.is_some() {
            self.status = "Este comando exige uma seleção contínua.".into();
            false
        } else {
            true
        }
    }

    fn selection(&self) -> GridRange {
        let mut range = GridRange::between(
            self.selection_anchor.unwrap_or(self.active),
            self.selection_end,
        );
        loop {
            let before = range;
            for merge in self.merged_cells() {
                if merge.intersects(
                    range.top,
                    range.left,
                    range.right - range.left + 1,
                    range.bottom - range.top + 1,
                ) {
                    range.top = range.top.min(merge.row);
                    range.left = range.left.min(merge.column);
                    range.bottom = range.bottom.max(merge.last_row());
                    range.right = range.right.max(merge.last_column());
                }
            }
            if range == before {
                return range;
            }
        }
    }

    fn selection_metrics(
        &mut self,
        ctx: &egui::Context,
        range: GridRange,
    ) -> (Vec<selection_summary::Metric>, bool) {
        let Some(book) = self.model.as_ref() else {
            return (Vec::new(), false);
        };
        if self.task.is_some()
            || !self.preferences.status_metrics.contains(&true)
            || (range.top == range.bottom && range.left == range.right)
            || self.dragging_selection && ctx.input(|input| input.pointer.primary_down())
        {
            return (Vec::new(), false);
        }
        let sheet = &book.workbook.worksheets[self.sheet as usize];
        let key = (self.sheet, range);
        if self
            .selection_summary
            .as_ref()
            .is_none_or(|(cached, _)| *cached != key)
        {
            let mut scan = selection_summary::SummaryScan::new(sheet, range);
            scan.areas = self.selection_areas.clone();
            self.selection_summary = Some((key, scan));
        }
        let (_, scan) = self.selection_summary.as_mut().unwrap();
        if !scan.advance(sheet, &self.hidden_rows) {
            ctx.request_repaint();
            return (Vec::new(), true);
        }
        let metrics = ironcalc::base::locale::get_locale(&book.workbook.settings.locale)
            .map(|locale| scan.metrics(&self.preferences.status_metrics, locale))
            .unwrap_or_default();
        (metrics, false)
    }

    fn merged_cells(&self) -> &[ironcalc::base::types::MergedCell] {
        self.model
            .as_ref()
            .and_then(|book| book.workbook.worksheets.get(self.sheet as usize))
            .map_or(&[], |sheet| sheet.merged_cells.as_slice())
    }

    fn merge_anchor(&self, location: (i32, i32)) -> (i32, i32) {
        self.merged_cells()
            .iter()
            .find(|merge| merge.contains(location.0, location.1))
            .map_or(location, |merge| (merge.row, merge.column))
    }

    fn go_to(&mut self, address: &str) -> book::Result<()> {
        let Some(book) = self.model.as_ref() else {
            return Err("Abra uma pasta de trabalho primeiro.".into());
        };
        let target = go_to::resolve(book, self.sheet, address)?;
        self.go_to_target(target)
    }

    fn go_to_target(&mut self, go_to::Target { sheet, range }: go_to::Target) -> book::Result<()> {
        if sheet != self.sheet {
            self.remember_sheet_position();
            self.model.as_mut().unwrap().activate_tab(sheet)?;
            self.show_tab(sheet);
        }
        let start = (range.top, range.left);
        self.select_cell(start, false);
        if start != (range.bottom, range.right) {
            self.select_cell((range.bottom, range.right), true);
        }
        self.dragging_selection = false;
        self.reveal_cell(self.active);
        self.load_active();
        Ok(())
    }

    fn go_to_special(&mut self, selection: book::SpecialSelection) -> book::Result<()> {
        let Some(book) = &self.model else {
            return Err("Abra uma pasta de trabalho primeiro.".into());
        };
        let range = book.special_selection(self.sheet, self.active, selection)?;
        if self.selection_areas.take().is_some() {
            self.selection_summary = None;
        }
        if selection == book::SpecialSelection::LastCell {
            return self.go_to_target(go_to::Target {
                sheet: self.sheet,
                range,
            });
        }
        let start = (range.top, range.left);
        self.selection_anchor = (self.active != start).then_some(start);
        self.selection_end = (range.bottom, range.right);
        self.dragging_selection = false;
        self.reveal_cell(self.active);
        self.load_active();
        Ok(())
    }

    fn select_areas(&mut self, areas: book::CellAreas, keep_active: bool) {
        let count = areas.count();
        let range = areas.first_range();
        let previous = self.active;
        let keep_active = keep_active && areas.contains(previous.0, previous.1);
        self.select_cell((range.top, range.left), false);
        if range.top != range.bottom || range.left != range.right {
            self.select_cell((range.bottom, range.right), true);
        }
        if keep_active && self.active != previous {
            self.selection_anchor = Some((range.top, range.left));
            self.active = previous;
        }
        let needs_areas = areas.rectangle().is_none_or(|rectangle| {
            self.merged_cells().iter().any(|merge| {
                merge.intersects(
                    rectangle.top,
                    rectangle.left,
                    rectangle.right - rectangle.left + 1,
                    rectangle.bottom - rectangle.top + 1,
                ) && (merge.row < rectangle.top
                    || merge.column < rectangle.left
                    || merge.last_row() > rectangle.bottom
                    || merge.last_column() > rectangle.right)
            })
        });
        if needs_areas {
            self.selection_areas = Some(Arc::new(areas));
        }
        self.selection_summary = None;
        self.dragging_selection = false;
        self.reveal_cell(self.active);
        self.load_active();
        self.status = if count == 1 {
            "1 célula encontrada".to_owned()
        } else {
            format!("{count} células encontradas")
        };
    }

    fn show_address_box(&mut self, ui: &mut egui::Ui, display: String, enabled: bool) {
        let editing_address = self.address_draft.is_some();
        let mut draft = self.address_draft.take().unwrap_or_else(|| display.clone());
        let width = if ui.ctx().content_rect().width() >= 900. {
            72.
        } else {
            47.
        };
        let response = ui
            .add_enabled(
                enabled,
                TextEdit::singleline(&mut draft)
                    .id(egui::Id::new("selection_reference"))
                    .desired_width(width)
                    .font(egui::FontId::proportional(12.))
                    .margin(egui::Margin::symmetric(4, 2))
                    .min_size(Vec2::new(0., 20.))
                    .frame(false),
            )
            .on_hover_text(format!(
                "{display}\n{}",
                if self.limitations.is_empty() {
                    "Digite uma referência ou dê um nome à seleção."
                } else {
                    "Digite uma referência ou um nome definido."
                }
            ));
        if !enabled {
            return;
        }
        if response.gained_focus() {
            go_to::select_text(&response, &draft);
        }
        if editing_address && ui.input(|i| i.key_pressed(Key::Escape)) {
            response.surrender_focus();
        } else if (response.has_focus() || editing_address && response.lost_focus())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter))
        {
            response.surrender_focus();
            self.submit_address_box(ui.ctx(), draft);
        } else if response.has_focus() {
            self.address_draft = Some(draft);
        }
    }

    fn submit_address_box(&mut self, ctx: &egui::Context, draft: String) {
        if let Err(error) = self.go_to(&draft) {
            let name = draft.trim();
            if self.limitations.is_empty()
                && self.selection_areas.is_none()
                && self
                    .model
                    .as_ref()
                    .is_some_and(|book| go_to::can_name_selection(book, self.sheet, name))
            {
                self.start_name_change(
                    ctx,
                    book::NameChange::Create {
                        name: name.to_owned(),
                        scope: None,
                    },
                    Some((self.sheet, self.selection())),
                    "Nome definido",
                    None,
                );
            } else {
                self.go_to_dialog = Some(go_to::Dialog::new(draft, Some(error)));
            }
        }
    }

    fn show_name_menu(&mut self, ui: &egui::Ui, arrow: &egui::Response, anchor: egui::Rect) {
        if !arrow.enabled() {
            egui::Popup::close_id(ui.ctx(), egui::Popup::default_response_id(arrow));
            return;
        }
        let mut target = None;
        let mut dialog = false;
        egui::Popup::menu(arrow).anchor(anchor).show(|ui| {
            ui.set_width(220.);
            let entries = self
                .model
                .as_ref()
                .map_or_else(Vec::new, |book| go_to::named_targets(book, self.sheet));
            if entries.is_empty() {
                ui.label("Nenhum intervalo nomeado");
            } else {
                let current = go_to::Target {
                    sheet: self.sheet,
                    range: self.selection(),
                };
                ScrollArea::vertical().max_height(215.).show_rows(
                    ui,
                    ui.spacing().interact_size.y,
                    entries.len(),
                    |ui, rows| {
                        for item in &entries[rows] {
                            let response = ui
                                .add(
                                    egui::Button::selectable(item.target == current, item.name)
                                        .truncate(),
                                )
                                .on_hover_text(item.name);
                            if response.clicked() {
                                target = Some(item.target);
                                ui.close();
                            }
                        }
                    },
                );
            }
            ui.separator();
            if ui.button("Ir para…").on_hover_text("Ctrl+G").clicked() {
                dialog = true;
                ui.close();
            }
        });
        if let Some(target) = target {
            self.address_draft = None;
            if let Err(error) = self.go_to_target(target) {
                self.status = error;
            }
        } else if dialog {
            self.address_draft = None;
            self.go_to_dialog = Some(go_to::Dialog::new(String::new(), None));
        }
    }

    fn show_go_to_dialog(&mut self, ctx: &egui::Context) {
        match self
            .go_to_dialog
            .as_mut()
            .and_then(|dialog| dialog.show(ctx))
        {
            Some(go_to::Action::Apply(address)) => {
                self.go_to_dialog = self
                    .go_to(&address)
                    .err()
                    .map(|error| go_to::Dialog::new(address, Some(error)));
            }
            Some(go_to::Action::ApplySpecial(options)) => {
                self.go_to_dialog = None;
                match options.mode {
                    go_to::SpecialMode::Range(selection) => {
                        if let Err(error) = self.go_to_special(selection) {
                            self.go_to_dialog =
                                Some(go_to::Dialog::special_with(options, Some(error)));
                        }
                    }
                    go_to::SpecialMode::ByType(_)
                    | go_to::SpecialMode::Blanks
                    | go_to::SpecialMode::Differences(_)
                    | go_to::SpecialMode::Visible => {
                        self.start_special_search(ctx, options);
                    }
                }
            }
            Some(go_to::Action::Close) => self.go_to_dialog = None,
            None => {}
        }
    }

    fn start_special_search(&mut self, ctx: &egui::Context, options: go_to::SpecialOptions) {
        let sheet = self.sheet;
        let active = self.active;
        let range = self.selection();
        let search_sheet = self.single_selection()
            && matches!(
                options.mode,
                go_to::SpecialMode::ByType(_) | go_to::SpecialMode::Blanks
            );
        let areas = self.selection_areas.clone();
        let Some(mut model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Localizando células…", move || {
            use book::CellScope;
            let scope = if let Some(areas) = &areas {
                CellScope::Areas(areas)
            } else if search_sheet {
                CellScope::Sheet
            } else {
                CellScope::Range(range)
            };
            let result = match options.mode {
                go_to::SpecialMode::ByType(criteria) => {
                    model.select_by_type(sheet, scope, criteria, options.kinds)
                }
                go_to::SpecialMode::Blanks => model.select_blank_cells(sheet, scope),
                go_to::SpecialMode::Differences(axis) => {
                    model.select_differences(sheet, scope, active, axis)
                }
                go_to::SpecialMode::Visible => model.select_visible_cells(sheet, scope),
                go_to::SpecialMode::Range(_) => unreachable!(),
            };
            Finished::SpecialSelected(model, result, options)
        });
    }

    fn copy_cells(&mut self, ctx: &egui::Context, range: GridRange, visible_only: bool) {
        let Some(model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        let areas = self.selection_areas.clone();
        self.start(ctx.clone(), "Copiando seleção…", move || {
            let result = if let Some(areas) = &areas {
                model.copy_cell_areas(sheet, areas, visible_only)
            } else if visible_only {
                model.copy_visible_grid(sheet, range)
            } else {
                model.copy_grid(sheet, range)
            };
            Finished::Copied(model, result)
        });
    }

    fn paste_from_system(&mut self, ctx: &egui::Context, formatted: bool) {
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
            Ok(text) => self.paste(ctx, text, formatted),
            Err(err) => {
                self.status =
                    format!("Não foi possível ler o texto da área de transferência. {err}")
            }
        }
    }

    fn paste(&mut self, ctx: &egui::Context, text: String, formatted: bool) {
        let internal = self.current_clipboard_block().filter(|block| {
            formatted && (text == block.text || text == block.text.replace("\r\n", "\n"))
        });
        let source = match internal {
            Some(block) => PasteSource::Cells(
                Arc::clone(block),
                PasteChoice::All,
                book::PasteOptions::default(),
            ),
            None => PasteSource::Text(text),
        };
        self.start_paste(ctx, source);
    }

    fn current_clipboard_block(&self) -> Option<&Arc<ClipboardBlock>> {
        self.clipboard.as_ref().and_then(|(sequence, block)| {
            (clipboard_sequence() == Some(*sequence)).then_some(block)
        })
    }

    fn open_paste_special(&mut self) {
        if !self.require_single_area() {
            return;
        }
        if self.current_clipboard_block().is_some() {
            self.paste_special = Some(PasteSpecial {
                choice: PasteChoice::All,
                options: book::PasteOptions::default(),
                operation: None,
            });
        } else {
            self.status = "Copie células no RUSTCEL para usar Colar especial.".into();
        }
    }

    fn paste_copied_cells(&mut self, ctx: &egui::Context, choice: PasteChoice) {
        self.paste_copied_cells_with(ctx, choice, book::PasteOptions::default(), None);
    }

    fn paste_copied_cells_with(
        &mut self,
        ctx: &egui::Context,
        choice: PasteChoice,
        options: book::PasteOptions,
        operation: Option<book::PasteOperation>,
    ) {
        if let Some(block) = self.current_clipboard_block().cloned() {
            let source = match (choice.arithmetic_content(), operation) {
                (Some(content), Some(operation)) => {
                    PasteSource::Arithmetic(block, content, options, operation)
                }
                _ => PasteSource::Cells(block, choice, options),
            };
            self.start_paste(ctx, source);
        } else {
            self.status = "Copie células no RUSTCEL para usar Colar especial.".into();
        }
    }

    fn show_paste_special(&mut self, ctx: &egui::Context) {
        let Some(PasteSpecial {
            choice,
            options,
            operation,
        }) = &mut self.paste_special
        else {
            return;
        };
        let modal = egui::Modal::new("paste_special".into()).show(ctx, |ui| {
            ui.set_width(260.);
            ui.heading("Colar especial");
            ui.separator();
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::V)) {
                *choice = PasteChoice::Values;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::F)) {
                *choice = PasteChoice::Formulas;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::T)) {
                *choice = PasteChoice::Formats;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::N)) {
                *choice = PasteChoice::Validation;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::W)) {
                *choice = PasteChoice::ColumnWidths;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::L)) {
                *choice = PasteChoice::FormulasAndNumberFormats;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::U)) {
                *choice = PasteChoice::ValuesAndNumberFormats;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::X)) {
                *choice = PasteChoice::AllExceptBorders;
            }
            ui.radio_value(choice, PasteChoice::All, "Tudo");
            ui.radio_value(choice, PasteChoice::Formulas, "Fórmulas")
                .on_hover_text("Colar fórmulas escalares e dados com a formatação do destino · F");
            ui.radio_value(choice, PasteChoice::Values, "Valores")
                .on_hover_text("Colar os valores calculados com a formatação do destino · V");
            ui.radio_value(choice, PasteChoice::Formats, "Formatos")
                .on_hover_text("Aplicar a formatação de origem às células selecionadas · T");
            ui.radio_value(choice, PasteChoice::Validation, "Validação")
                .on_hover_text("Colar as regras de lista suspensa · N");
            ui.radio_value(choice, PasteChoice::ColumnWidths, "Larguras de coluna")
                .on_hover_text("Colar somente as larguras das colunas · W");
            ui.radio_value(choice, PasteChoice::AllExceptBorders, "Tudo, exceto bordas")
                .on_hover_text("Colar conteúdo e formatação preservando as bordas do destino · X");
            ui.radio_value(
                choice,
                PasteChoice::FormulasAndNumberFormats,
                "Fórmulas e formatos de número",
            )
            .on_hover_text("Colar fórmulas escalares e formatos numéricos · L");
            ui.radio_value(
                choice,
                PasteChoice::ValuesAndNumberFormats,
                "Valores e formatos de número",
            )
            .on_hover_text("Colar os resultados calculados e os formatos numéricos · U");
            ui.separator();
            ui.add_enabled_ui(choice.arithmetic_content().is_some(), |ui| {
                ui.label("Operação");
                ui.horizontal_wrapped(|ui| {
                    use book::PasteOperation;
                    for (value, label) in [
                        (None, "Nenhuma"),
                        (Some(PasteOperation::Add), "Somar"),
                        (Some(PasteOperation::Subtract), "Subtrair"),
                        (Some(PasteOperation::Multiply), "Multiplicar"),
                        (Some(PasteOperation::Divide), "Dividir"),
                    ] {
                        ui.radio_value(operation, value, label);
                    }
                });
            });
            ui.separator();
            ui.add_enabled(
                *choice != PasteChoice::ColumnWidths,
                egui::Checkbox::new(&mut options.skip_blanks, "Ignorar em branco"),
            );
            ui.add_enabled(
                *choice != PasteChoice::ColumnWidths,
                egui::Checkbox::new(&mut options.transpose, "Transpor"),
            );
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let apply =
                    ui.button("OK").clicked() || ui.input(|input| input.key_pressed(Key::Enter));
                let cancel = ui.button("Cancelar").clicked();
                let link = ui.button("Colar vínculo").clicked();
                (apply, cancel, link)
            })
            .inner
        });
        if modal.inner.1 || modal.should_close() {
            self.paste_special = None;
        } else if modal.inner.2 {
            self.paste_special = None;
            self.paste_copied_cells(ctx, PasteChoice::Link);
        } else if modal.inner.0 {
            let options = self.paste_special.take().unwrap();
            self.paste_copied_cells_with(ctx, options.choice, options.options, options.operation);
        }
    }

    fn start_paste(&mut self, ctx: &egui::Context, source: PasteSource) {
        if !self.limitations.is_empty() || !self.require_single_area() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let range = self.selection();
        let (sheet, origin) = (self.sheet, (range.top, range.left));
        self.start(ctx.clone(), "Colando células…", move || {
            let (result, message) = match source {
                PasteSource::Cells(block, choice, options) => {
                    use book::PasteContent;
                    let (content, message) = match choice {
                        PasteChoice::All if options.transpose => {
                            (PasteContent::All, "Seleção transposta")
                        }
                        PasteChoice::All => (PasteContent::All, "Seleção colada"),
                        PasteChoice::AllExceptBorders => (
                            PasteContent::AllExceptBorders,
                            "Seleção colada com as bordas do destino",
                        ),
                        PasteChoice::Values => (PasteContent::Values, "Valores colados"),
                        PasteChoice::Formulas => (PasteContent::Formulas, "Fórmulas coladas"),
                        PasteChoice::ValuesAndNumberFormats => (
                            PasteContent::ValuesAndNumberFormats,
                            "Valores e formatos numéricos colados",
                        ),
                        PasteChoice::FormulasAndNumberFormats => (
                            PasteContent::FormulasAndNumberFormats,
                            "Fórmulas e formatos numéricos colados",
                        ),
                        PasteChoice::Formats => {
                            let result = model
                                .paste_formats_with(sheet, origin, &block, options)
                                .map(|(edit, range)| (edit, Some(range)));
                            return Finished::Styled(model, result);
                        }
                        PasteChoice::Validation => {
                            let result = model.paste_validation_with(sheet, range, &block, options);
                            return Finished::ValidationPasted(model, result);
                        }
                        PasteChoice::ColumnWidths => {
                            let result = model.paste_column_widths(sheet, range, &block);
                            return Finished::ColumnWidthsPasted(model, result);
                        }
                        PasteChoice::Link => {
                            let result = model.paste_link(sheet, origin, &block);
                            return Finished::BlockEdited(
                                model,
                                result.map(|(edit, range)| (edit, Some(range))),
                                "Vínculos colados",
                            );
                        }
                    };
                    (
                        model.paste_cell_contents(sheet, origin, &block, content, options),
                        message,
                    )
                }
                PasteSource::Arithmetic(block, content, options, operation) => (
                    model.paste_arithmetic(sheet, range, &block, content, options, operation),
                    "Operação de colagem aplicada",
                ),
                PasteSource::Text(text) => {
                    (model.paste_text(sheet, origin, &text), "Seleção colada")
                }
            };
            Finished::BlockEdited(
                model,
                result.map(|(edit, range)| (edit, Some(range))),
                message,
            )
        });
    }

    fn fill_selection(&mut self, ctx: &egui::Context, direction: FillDirection) {
        if !self.limitations.is_empty() || !self.require_single_area() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (sheet, selection) = (self.sheet, self.selection());
        self.start(ctx.clone(), "Preenchendo seleção…", move || {
            let result = model
                .fill_grid(sheet, selection, direction)
                .map(|edit| (edit, None));
            Finished::BlockEdited(model, result, "Seleção preenchida")
        });
    }

    fn open_series_dialog(&mut self) {
        if !self.limitations.is_empty() || !self.require_single_area() {
            return;
        }
        let Some(model) = &self.model else { return };
        let range = self.selection();
        match model.series_starts_with_date(self.sheet, range.top, range.left) {
            Ok(date) => self.series_dialog = Some(SeriesDialog::new(range, date)),
            Err(error) => self.status = error,
        }
    }

    fn show_series_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.series_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.is_none()) {
            Some(SeriesAction::Close) => self.series_dialog = None,
            Some(SeriesAction::Fill(options)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                let selection = dialog.selection;
                dialog.error = None;
                let sheet = self.sheet;
                self.start(ctx.clone(), "Preenchendo série…", move || {
                    let result = model.fill_series(sheet, selection, options);
                    Finished::SeriesFilled(model, result)
                });
            }
            None => {}
        }
    }

    fn autosum(&mut self, ctx: &egui::Context) {
        if !self.limitations.is_empty()
            || self.cell_editor.is_some()
            || self.task.is_some()
            || !self.require_single_area()
        {
            return;
        }
        let Some(model) = &self.model else { return };
        let range = self.selection();
        let sheet = self.sheet;
        if range.top == range.bottom && range.left == range.right {
            match model.autosum_preview(sheet, self.active) {
                Ok((formula, source)) => {
                    self.begin_cell_editor(ctx, EditorStart::Typed(formula));
                    if let Some(source) = source
                        && let Some(editor) = &mut self.cell_editor
                    {
                        editor.complete_suggested_reference(ctx, source);
                    }
                }
                Err(error) => self.status = error,
            }
        } else if let Some(mut model) = self.model.take() {
            self.start(ctx.clone(), "Aplicando AutoSoma…", move || {
                let result = model
                    .autosum_selection(sheet, range)
                    .map(|edit| (edit, None));
                Finished::BlockEdited(model, result, "AutoSoma aplicada")
            });
        }
    }

    fn clear_selection(&mut self, ctx: &egui::Context) {
        if !self.limitations.is_empty() {
            return;
        }
        let range = self.selection();
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        if let Some(areas) = self.selection_areas.clone() {
            self.start(ctx.clone(), "Limpando seleção…", move || {
                let result = model
                    .clear_cell_areas(sheet, &areas)
                    .map(|edit| (edit, None));
                Finished::BlockEdited(model, result, "Seleção limpa")
            });
            return;
        }
        if range.top == range.bottom
            && range.left == range.right
            && model
                .data_table_at(sheet, (range.top, range.left))
                .is_none()
            && model.workbook.worksheets[sheet as usize]
                .cell(range.top, range.left)
                .is_some_and(|cell| {
                    matches!(
                        cell.as_ref(),
                        ironcalc::base::types::Cell::ArrayFormula { .. }
                            | ironcalc::base::types::Cell::SpillCell { .. }
                    )
                })
        {
            self.model = Some(model);
            self.edit_cell(String::new());
            return;
        }
        self.start(ctx.clone(), "Limpando seleção…", move || {
            let result = model
                .clear_grid(sheet, range)
                .map(|edit| (edit, Some(range)));
            Finished::BlockEdited(model, result, "Seleção limpa")
        });
    }

    fn choose_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Pasta de trabalho do Excel", &["xlsx"])
            .pick_file()
        {
            self.replace_book(ctx, BookSource::File(path));
        }
    }

    fn replace_book(&mut self, ctx: &egui::Context, source: BookSource) {
        self.request_transition(ctx, WorkbookTransition::Replace(source));
    }

    fn request_transition(&mut self, ctx: &egui::Context, transition: WorkbookTransition) {
        if self.task.is_some() {
            return;
        }
        if self.needs_close_confirmation() {
            if self.ribbon == Ribbon::Temporary {
                self.ribbon = Ribbon::Collapsed;
            }
            self.pending_transition = Some(transition);
        } else {
            self.apply_transition(ctx, transition);
        }
    }

    fn apply_transition(&mut self, ctx: &egui::Context, transition: WorkbookTransition) {
        match transition {
            WorkbookTransition::Close => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            WorkbookTransition::Replace(source) => {
                self.cell_editor = None;
                self.validation_confirmation = None;
                self.open_book_source(ctx, source);
            }
        }
    }

    fn show_transition_dialog(&mut self, ctx: &egui::Context) {
        let Some(transition) = &self.pending_transition else {
            return;
        };
        let action = match transition {
            WorkbookTransition::Close => "fechar a janela",
            WorkbookTransition::Replace(_) => "abrir outra pasta de trabalho",
        };
        let can_save = self.model.is_some() && self.limitations.is_empty();
        let (mut save, mut discard, mut cancel) = (false, false, false);
        let modal = egui::Modal::new(egui::Id::new("alteracoes_pendentes")).show(ctx, |ui| {
            ui.set_min_width(310.);
            ui.set_max_width(410.);
            ui.heading("Alterações pendentes");
            ui.label(format!(
                "Salvar as alterações em {} antes de {action}?",
                self.title
            ));
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                save = ui
                    .add_enabled(
                        can_save,
                        egui::Button::new(RichText::new("Salvar").color(Color32::WHITE))
                            .fill(ACCENT),
                    )
                    .clicked();
                discard = ui.button("Descartar alterações").clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if save {
            let transition = self.pending_transition.take().unwrap();
            self.save_before_transition(ctx, transition);
        } else if discard {
            let transition = self.pending_transition.take().unwrap();
            self.apply_transition(ctx, transition);
        } else if cancel || modal.should_close() {
            self.pending_transition = None;
            if self.cell_editor.is_some() {
                ctx.memory_mut(|memory| memory.request_focus(CellEditor::id()));
            }
        }
    }

    fn open_book_source(&mut self, ctx: &egui::Context, source: BookSource) {
        match source {
            BookSource::File(path) => self.open(ctx.clone(), path),
            BookSource::Blank => {
                self.load(blank_workspace(), "Pasta nova".into());
                self.status = "Pronto".into();
            }
            BookSource::Example => match book::demo() {
                Ok(model) => {
                    self.load(model, "Exemplo de dados".into());
                    self.filter_text = "Excluir".into();
                    self.status =
                        "Exemplo local · filtre a coluna Status para testar a exclusão.".into();
                }
                Err(error) => self.status = error,
            },
        }
    }

    fn needs_close_confirmation(&self) -> bool {
        self.history.is_dirty()
            || self.task.is_some()
            || self
                .cell_editor
                .as_ref()
                .is_some_and(|editor| editor.draft != editor.original)
            || self.validation_confirmation.is_some()
    }

    fn request_window_close(&mut self, ctx: &egui::Context) {
        self.request_transition(ctx, WorkbookTransition::Close);
    }

    fn save_current(&mut self, ctx: &egui::Context) {
        self.save_workbook(ctx, false, None);
    }

    fn save_as(&mut self, ctx: &egui::Context) {
        self.save_workbook(ctx, true, None);
    }

    fn save_before_transition(&mut self, ctx: &egui::Context, transition: WorkbookTransition) {
        self.finish_cell_editor(ctx, EditorCommand::Commit(AfterEdit::Stay));
        if self.cell_editor.is_some() {
            return;
        }
        if let Some(pending) = &mut self.validation_confirmation {
            pending.transition = Some(transition);
        } else {
            self.save_workbook(ctx, false, Some(transition));
        }
    }

    fn save_workbook(
        &mut self,
        ctx: &egui::Context,
        save_as: bool,
        transition: Option<WorkbookTransition>,
    ) {
        if !self.limitations.is_empty() || self.model.is_none() {
            return;
        }
        if !save_as && let Some(path) = self.file.clone() {
            if let Some(revision) = self.file_revision {
                self.start_save(ctx, path, Some(revision), transition);
            } else {
                self.status = "O arquivo original não pôde ser conferido. Use Salvar como (F12) para gravar uma cópia.".into();
            }
            return;
        }
        let name = if self.title.ends_with(".xlsx") {
            self.title.clone()
        } else {
            format!("{}.xlsx", self.title)
        };
        let directory = self.file.as_deref().and_then(std::path::Path::parent);
        match save_dialog::select(&name, directory) {
            Ok(Some(path)) => self.start_save(ctx, path, None, transition),
            Ok(None) => {}
            Err(error) => self.status = error,
        }
    }

    #[cfg(test)]
    fn save_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.start_save(ctx, path, None, None);
    }

    fn change_calculation_options(
        &mut self,
        ctx: &egui::Context,
        mut options: book::CalculationOptions,
    ) {
        if self
            .model
            .as_ref()
            .is_none_or(|book| book.calculation_options() == options)
        {
            return;
        }
        let mut book = self.model.take().unwrap();
        self.start(
            ctx.clone(),
            "Atualizando opções de cálculo…",
            move || {
                book.swap_calculation_options(&mut options);
                Finished::CalculationChanged(book, options)
            },
        );
    }

    fn calculate_now(&mut self, ctx: &egui::Context, sheet: Option<u32>) {
        let Some(mut book) = self.model.take() else {
            return;
        };
        let has_formulas = book
            .workbook
            .worksheets
            .iter()
            .enumerate()
            .any(|(index, tab)| {
                sheet.is_none_or(|sheet| sheet as usize == index) && !tab.shared_formulas.is_empty()
            });
        self.start(ctx.clone(), "Recalculando fórmulas…", move || {
            let result = book.calculate_now(sheet);
            Finished::Calculated(book, sheet, has_formulas, result)
        });
    }

    fn finish_calculation(&mut self, status: &str) {
        self.formula_checker = None;
        self.formula_evaluation = None;
        self.selection_summary = None;
        self.load_active();
        self.status = status.into();
    }

    fn start_save(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        revision: Option<FileRevision>,
        transition: Option<WorkbookTransition>,
    ) {
        self.remember_sheet_position();
        let mut model = self.model.take().unwrap();
        model.set_tab_strip_view(self.tab_strip_view);
        let stage = if model.calculation_required_on_save() {
            book::SaveProgress::Recalculating
        } else {
            book::SaveProgress::Preparing
        };
        let saving = WorkbookProgress::new(&path, stage);
        let progress = Arc::clone(&saving.progress);
        self.saving_workbook = Some(saving);
        let repaint = ctx.clone();
        self.start(ctx.clone(), "Salvando…", move || {
            let result = model.prepare_calculation_for_save().and_then(|()| {
                book::save_with_revision(&model, &path, revision, |next| {
                    if let Ok(mut current) = progress.lock() {
                        *current = next;
                    }
                    repaint.request_repaint();
                })
            });
            Finished::Saved(model, path, result, transition)
        });
    }

    fn edit_cell(&mut self, value: String) -> bool {
        let Some(book) = self.model.as_mut() else {
            return false;
        };
        if !self.limitations.is_empty() {
            return false;
        }
        match book.prepare_calculated_value_entry(self.sheet, self.active.0, self.active.1, value) {
            Ok(ValueEntry::Unchanged) => {
                self.status = "O valor da célula foi mantido.".into();
                self.load_active();
                true
            }
            Ok(ValueEntry::Applied(edit)) => {
                self.finish_value_entry(edit);
                true
            }
            Ok(ValueEntry::Confirm(confirmation)) => {
                self.validation_confirmation = Some(PendingValidation {
                    confirmation,
                    inline: None,
                    transition: None,
                });
                false
            }
            Err(error) => {
                self.status = error;
                false
            }
        }
    }

    fn editor_selection(&self) -> Option<EditorSelection> {
        (!self.single_selection()).then(|| EditorSelection {
            range: self.selection(),
            areas: self.selection_areas.clone(),
            anchor: self.selection_anchor,
            end: self.selection_end,
        })
    }

    fn begin_cell_editor(&mut self, ctx: &egui::Context, start: EditorStart) {
        self.load_active();
        let origin = EditorOrigin {
            sheet: self.sheet,
            cell: self.active,
        };
        self.cell_editor = Some(CellEditor::new(
            origin,
            self.input.clone(),
            start,
            self.editor_selection(),
        ));
        self.reveal_cell(self.active);
        self.status = "Editando célula · Enter para confirmar · Esc para cancelar".into();
        ctx.request_repaint();
    }

    fn reveal_cell(&mut self, (row, column): (i32, i32)) {
        let (frozen_rows, frozen_columns) = self.frozen_panes();
        let index = self.row_index(row);
        if row > frozen_rows && !self.drawn_rows.contains(&index) {
            self.scroll = Some(self.row_heights.top(index, ROW));
        }
        if column > frozen_columns && !(self.first_col..=self.last_drawn_column).contains(&column) {
            self.first_col = column;
        }
    }

    fn point_to_range(&mut self, ctx: &egui::Context, anchor: (i32, i32), end: (i32, i32)) -> bool {
        let Some(editor) = &mut self.cell_editor else {
            return false;
        };
        let Some(book) = &self.model else {
            return false;
        };
        let selection = SelectedReference {
            sheet: self.sheet,
            anchor,
            end,
        };
        let name = (self.sheet != editor.origin.sheet)
            .then(|| book.workbook.worksheets[self.sheet as usize].name.as_str());
        editor.pick_reference(ctx, selection, name)
    }

    fn step_formula_reference(
        &mut self,
        ctx: &egui::Context,
        rows: i32,
        columns: i32,
        extend: bool,
    ) {
        let selected = self
            .cell_editor
            .as_ref()
            .and_then(CellEditor::selected_reference)
            .filter(|reference| reference.sheet == self.sheet);
        let from = selected.map_or(self.active, |reference| reference.end);
        let end = self.merge_anchor(self.step_grid_cell(from, rows, columns));
        let anchor = selected
            .filter(|_| extend)
            .map_or(end, |reference| reference.anchor);
        if self.point_to_range(ctx, anchor, end) {
            self.reveal_cell(end);
        }
    }

    fn cycle_formula_reference(&mut self, ctx: &egui::Context) {
        let Some(editor) = &mut self.cell_editor else {
            return;
        };
        let Some(reference) = editor.selected_reference() else {
            return;
        };
        let name = self.model.as_ref().and_then(|book| {
            (reference.sheet != editor.origin.sheet).then(|| {
                book.workbook.worksheets[reference.sheet as usize]
                    .name
                    .as_str()
            })
        });
        editor.cycle_reference(ctx, name);
    }

    fn formula_editor_in_bar(&self) -> bool {
        self.cell_editor.as_ref().is_some_and(|editor| {
            let (row, col) = editor.origin.cell;
            let index = self.row_index(row);
            editor.from_bar
                || editor.origin.sheet != self.sheet
                || (index >= self.drawn_frozen_rows && !self.drawn_rows.contains(&index))
                || (col > self.last_drawn_frozen_column
                    && !(self.first_col..=self.last_drawn_column).contains(&col))
        })
    }

    fn finish_cell_editor(&mut self, ctx: &egui::Context, command: EditorCommand) {
        match command {
            EditorCommand::Point {
                rows,
                columns,
                extend,
            } => {
                self.step_formula_reference(ctx, rows, columns, extend);
                return;
            }
            EditorCommand::CycleReference => {
                self.cycle_formula_reference(ctx);
                return;
            }
            _ => {}
        }
        let Some(mut editor) = self.cell_editor.take() else {
            return;
        };
        let command = match command {
            EditorCommand::FillSelection if editor.selection.is_none() => {
                EditorCommand::Commit(AfterEdit::Stay)
            }
            command => command,
        };
        ctx.memory_mut(|memory| memory.surrender_focus(CellEditor::id()));
        if self.sheet != editor.origin.sheet {
            self.tab_request(ctx, TabRequest::Select(editor.origin.sheet));
            self.select_cell(editor.origin.cell, false);
            self.reveal_cell(editor.origin.cell);
        }
        match command {
            EditorCommand::Cancel => {
                self.status = "Edição cancelada.".into();
                self.load_active();
            }
            EditorCommand::Commit(after) => {
                if editor.draft == editor.original {
                    self.status = "O valor da célula foi mantido.".into();
                    self.after_cell_edit(after);
                } else if self.edit_cell(editor.draft.clone()) {
                    self.after_cell_edit(after);
                } else if let Some(pending) = &mut self.validation_confirmation {
                    pending.inline = Some(after);
                } else {
                    editor.error = Some(self.status.clone());
                    self.cell_editor = Some(editor);
                    ctx.memory_mut(|memory| memory.request_focus(CellEditor::id()));
                }
            }
            EditorCommand::FillSelection => {
                self.enter_selection(ctx, editor);
            }
            EditorCommand::Point { .. } | EditorCommand::CycleReference => unreachable!(),
        }
        ctx.request_repaint();
    }

    fn enter_selection(&mut self, ctx: &egui::Context, editor: CellEditor) {
        let Some(selection) = editor.selection.as_ref() else {
            return;
        };
        if !self.limitations.is_empty() {
            return;
        }
        self.active = editor.origin.cell;
        self.selection_anchor = selection.anchor;
        self.selection_end = selection.end;
        self.selection_areas = selection.areas.clone();
        self.selection_summary = None;
        self.reveal_cell(self.active);
        let Some(mut model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Preenchendo seleção…", move || {
            use book::CellScope;
            let selection = editor.selection.as_ref().expect("selection snapshot");
            let scope = selection
                .areas
                .as_deref()
                .map_or(CellScope::Range(selection.range), CellScope::Areas);
            let result = model.prepare_selection_entry(
                editor.origin.sheet,
                editor.origin.cell,
                scope,
                &editor.draft,
            );
            Finished::SelectionEntry(model, result, editor)
        });
    }

    fn finish_block_edit(&mut self, edit: BlockEdit, range: Option<GridRange>, action: &str) {
        if edit.is_empty() {
            self.status = "Nenhuma célula foi alterada.".into();
            return;
        }
        self.status = format!("{action} · {} células · Ctrl+Z para desfazer", edit.len());
        if edit.changed_table_view() {
            self.filter = self.model.as_ref().unwrap().saved_view(self.sheet);
        }
        self.history.record(Some(SheetEdit::Cells(edit)));
        if let Some(range) = range {
            self.select_cell((range.top, range.left), false);
            self.select_cell((range.bottom, range.right), true);
        }
        self.load_active();
    }

    fn after_cell_edit(&mut self, after: AfterEdit) {
        match after {
            AfterEdit::Stay => {}
            AfterEdit::Step(rows, columns) => self.move_active(rows, columns, false, false),
            AfterEdit::Tab(direction) => self.move_by_tab(direction),
            AfterEdit::Select(location, extend) => {
                self.select_cell(location, extend);
                self.load_active();
            }
        }
    }

    fn finish_value_entry(&mut self, edit: Option<BlockEdit>) {
        self.selection_summary = None;
        let book = self.model.as_ref().expect("editable workbook");
        if let Some(edit) = &edit {
            if edit.changed_table_view() {
                self.filter = book.saved_view(self.sheet);
            }
            self.status = if edit.resized_table() {
                "Tabela ampliada · Ctrl+Z para desfazer".into()
            } else if edit.len() > 1 {
                format!("{} células atualizadas · Ctrl+Z para desfazer", edit.len())
            } else {
                "Célula atualizada · Ctrl+Z para desfazer".into()
            };
        } else {
            self.status = "Célula atualizada.".into();
        }
        self.history.record(edit.map(SheetEdit::Cells));
        self.load_active();
    }

    fn open_validation_choices(&mut self) {
        let Some(book) = &self.model else { return };
        if !book.has_list_choices(self.sheet, self.active.0, self.active.1) {
            return;
        }
        match ValidationPicker::new(book, self.sheet, self.active) {
            Ok(list) => {
                self.validation_choices = Some(list);
                self.reveal_cell(self.active);
            }
            Err(error) => self.status = error,
        }
    }

    fn open_validation_setup(&mut self) {
        if !self.limitations.is_empty() || !self.require_single_area() {
            return;
        }
        if let Some(book) = &self.model {
            let area = self.selection();
            self.validation_setup = Some(ValidationDialog::new(
                area,
                book.validation_settings(self.sheet, area),
                book.validation_messages(self.sheet, area)
                    .unwrap_or_default(),
                book.has_validation_in_area(self.sheet, area),
            ));
        }
    }

    fn validation_sheet_id(&self) -> Option<u32> {
        Some(
            self.model
                .as_ref()?
                .workbook
                .worksheet(self.sheet)
                .ok()?
                .sheet_id,
        )
    }

    fn start_validation_check(&mut self, ctx: &egui::Context, requested: bool) {
        if self.task.is_some() {
            return;
        }
        let Some(id) = self.validation_sheet_id() else {
            return;
        };
        let Some(mut book) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        self.start(ctx.clone(), "Verificando dados inválidos…", move || {
            let result = book.invalid_validation_cells(sheet);
            Finished::ValidationChecked(book, id, requested, result)
        });
    }

    fn clear_validation_circles(&mut self) {
        if let Some(id) = self.validation_sheet_id() {
            self.validation_circles.remove(&id);
            self.status = "Círculos de validação limpos.".into();
        }
    }

    fn refresh_validation_circles(&mut self, ctx: &egui::Context) {
        if self.task.is_none()
            && self.pending_transition.is_none()
            && self.cell_editor.is_none()
            && self.validation_confirmation.is_none()
            && self.validation_setup.is_none()
            && self
                .validation_sheet_id()
                .and_then(|id| self.validation_circles.get(&id))
                .is_some_and(|audit| audit.revision != Some(self.history.current))
        {
            self.start_validation_check(ctx, false);
        }
    }

    fn open_text_columns(&mut self) {
        if !self.require_single_area() {
            return;
        }
        let source = self.selection();
        if source.left != source.right {
            self.status = "Selecione os dados de uma única coluna.".into();
            return;
        }
        let Some(book) = &self.model else { return };
        match book.text_columns_sample(self.sheet, source) {
            Ok(sample) if !sample.is_empty() => {
                self.text_columns = Some(SplitDialog::new(source, sample));
            }
            Ok(_) => self.status = "A seleção está vazia.".into(),
            Err(error) => self.status = error,
        }
    }

    fn open_duplicates_dialog(&mut self, ctx: &egui::Context) {
        if !self.limitations.is_empty() || !self.require_single_area() {
            return;
        }
        let selection = self.selection();
        let (sheet, active) = (self.sheet, self.active);
        let Some(model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Identificando as colunas…", move || {
            let result = model
                .sort_target(sheet, selection, active)
                .map(|target| DuplicatesDialog::new(&model, sheet, target));
            Finished::DuplicateOptions(model, result)
        });
    }

    fn show_duplicates_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.duplicates_dialog else {
            return;
        };
        match dialog.show(ctx, self.model.is_none()) {
            Some(DuplicatesAction::Close) => self.duplicates_dialog = None,
            Some(DuplicatesAction::Apply(columns)) => {
                let Some(mut model) = self.model.take() else {
                    return;
                };
                dialog.error = None;
                let target = dialog.target.clone();
                self.start(ctx.clone(), "Removendo duplicatas…", move || {
                    let result = model.remove_duplicates(target, &columns);
                    Finished::DuplicatesRemoved(model, result)
                });
            }
            None => {}
        }
    }

    fn show_text_columns(&mut self, ctx: &egui::Context) {
        if self.task.is_some() {
            return;
        }
        if let Some(plan) = &self.text_columns_review {
            let modal =
                egui::Modal::new(egui::Id::new("confirmar_texto_para_colunas")).show(ctx, |ui| {
                    ui.set_width(355.);
                    ui.heading("Substituir dados no destino?");
                    ui.label(if plan.overwrites == 1 {
                        "O destino tem uma célula preenchida que será substituída.".into()
                    } else {
                        format!(
                            "O destino tem {} células preenchidas que serão substituídas.",
                            plan.overwrites
                        )
                    });
                    ui.horizontal(|ui| {
                        (
                            ui.button("Voltar").clicked(),
                            ui.button("Substituir dados").clicked(),
                        )
                    })
                    .inner
                });
            if modal.inner.1 {
                let plan = self.text_columns_review.take().unwrap();
                self.apply_text_columns(ctx, plan);
            } else if modal.inner.0 || modal.should_close() {
                self.text_columns_review = None;
            }
            return;
        }
        let Some(dialog) = &mut self.text_columns else {
            return;
        };
        match dialog.show(ctx) {
            Some(SplitAction::Close) => self.text_columns = None,
            Some(SplitAction::Prepare(split, destination, formats)) => {
                let selection = dialog.source;
                let Some(model) = self.model.take() else {
                    return;
                };
                let sheet = self.sheet;
                self.start(ctx.clone(), "Conferindo destino…", move || {
                    let result =
                        model.plan_text_columns(sheet, selection, destination, &split, &formats);
                    Finished::TextColumns(model, result)
                });
            }
            None => {}
        }
    }

    fn apply_text_columns(&mut self, ctx: &egui::Context, plan: TextColumnsPlan) {
        self.text_columns = None;
        let mut model = self.model.take().expect("workbook for text conversion");
        self.start(ctx.clone(), "Separando texto em colunas…", move || {
            let result = model
                .apply_text_columns(plan)
                .map(|(edit, area)| (edit, Some(area)));
            Finished::BlockEdited(model, result, "Texto separado em colunas")
        });
    }

    fn show_validation_setup(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.validation_setup else {
            return;
        };
        let Some(action) = dialog.show(ctx) else {
            return;
        };
        let (settings, description) = match action {
            ValidationAction::Apply(settings) => (Some(settings), "Validação aplicada."),
            ValidationAction::Remove => (None, "Validação da seleção removida."),
            ValidationAction::Close => {
                self.validation_setup = None;
                return;
            }
        };
        let Some(book) = &mut self.model else { return };
        match book.edit_validation_with_messages(
            self.sheet,
            dialog.area,
            settings,
            Some(&dialog.messages),
        ) {
            Ok(edit) => {
                if let Some(edit) = edit {
                    self.history.record(Some(SheetEdit::Validation(edit)));
                    self.status = format!("{description} · Ctrl+Z para desfazer");
                } else {
                    self.status = "A validação foi mantida.".into();
                }
                self.validation_setup = None;
            }
            Err(error) => dialog.error = Some(error),
        }
    }

    fn show_validation_choices(&mut self, ctx: &egui::Context, anchor: Option<ChoiceAnchor>) {
        let Some(picker) = &mut self.validation_choices else {
            return;
        };
        let action = match (anchor, &self.model) {
            (Some(anchor), Some(book))
                if (picker.sheet, picker.cell) == (self.sheet, self.active)
                    && self.cell_editor.is_none()
                    && self.pending_transition.is_none() =>
            {
                picker.show(ctx, book, anchor)
            }
            _ => ChoiceAction::Close,
        };
        if !matches!(action, ChoiceAction::KeepOpen) {
            self.validation_choices = None;
        }
        match action {
            ChoiceAction::Select(Ok(input)) => {
                self.edit_cell(input);
            }
            ChoiceAction::Select(Err(error)) => self.status = error,
            _ => {}
        }
    }

    fn show_validation_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(pending) = &self.validation_confirmation {
            let confirmation = &pending.confirmation;
            let mut accept = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("confirmar_validacao")).show(ctx, |ui| {
                ui.heading(&confirmation.title);
                ui.label(&confirmation.message);
                ui.horizontal(|ui| {
                    cancel = ui.button("Cancelar").clicked();
                    accept = ui
                        .button(if confirmation.warning {
                            "Manter valor"
                        } else {
                            "OK"
                        })
                        .clicked();
                });
            });
            if accept {
                let pending = self.validation_confirmation.take().unwrap();
                let book = self.model.as_mut().expect("editable workbook");
                let edit = pending.confirmation.accept(book);
                book.evaluate();
                self.finish_value_entry(Some(edit));
                if let Some(after) = pending.inline {
                    self.after_cell_edit(after);
                }
                if let Some(transition) = pending.transition {
                    self.save_workbook(ctx, false, Some(transition));
                }
            } else if cancel || modal.should_close() {
                self.validation_confirmation = None;
                self.load_active();
            }
        }
    }

    fn load_filter_values(&mut self, ctx: &egui::Context, from_header: bool) {
        let Some(model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        self.start(ctx.clone(), "Lendo valores da coluna…", move || {
            let result = model.filter_target(sheet, row, column).and_then(|target| {
                let had_criterion = model.has_filter_criterion(&target)?;
                let (values, choices) = model.list_filter_choices(&target)?;
                let header_label = if from_header {
                    model
                        .get_formatted_cell_value(sheet, row, column)
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                Ok(FilterPane {
                    picker: FilterPicker::new(target, values, choices, had_criterion),
                    keyboard: filter_ui::PickerKeyboard::default(),
                    header: from_header.then_some((row, column)),
                    header_label,
                    was_anchored: false,
                })
            });
            Finished::FilterValues(model, result)
        });
    }

    fn filter_by_cell(&mut self, ctx: &egui::Context, row: i32, column: i32) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        self.start(
            ctx.clone(),
            "Filtrando pelo valor da célula…",
            move || {
                let result = model.edit_filter_by_cell(sheet, row, column);
                Finished::Filtered(model, result)
            },
        );
    }

    fn toggle_auto_filter(&mut self, ctx: &egui::Context) {
        if !self.require_single_area() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        let selected = self.selection();
        self.start(ctx.clone(), "Atualizando AutoFiltro…", move || {
            let result = model.edit_toggle_auto_filter(sheet, selected);
            Finished::AutoFilter(model, result)
        });
    }

    fn reapply_filter(&mut self, ctx: &egui::Context) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        self.start(ctx.clone(), "Reaplicando filtro…", move || {
            let result = model.edit_reapply_filter(sheet, row, column);
            Finished::Filtered(model, result)
        });
    }

    fn apply_exact_filter(&mut self, ctx: &egui::Context) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        let value = self.filter_text.clone();
        self.start(ctx.clone(), "Aplicando filtro…", move || {
            let result = model
                .filter_target(sheet, row, column)
                .and_then(|target| model.edit_filter_values(target, vec![value]));
            Finished::Filtered(model, result)
        });
    }

    fn apply_filter(
        &mut self,
        ctx: &egui::Context,
        target: FilterTarget,
        choices: FilterSelection,
    ) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Aplicando filtro…", move || {
            let result = model.edit_filter_selection(target, choices);
            Finished::Filtered(model, result)
        });
    }

    fn open_condition_dialog(&mut self) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let (row, col) = self.active;
        let selected = model
            .filter_target(self.sheet, row, col)
            .and_then(|target| {
                let had_criterion = model.has_filter_criterion(&target)?;
                let text = model.text_filter(&target)?;
                let rank = model.rank_filter(&target)?;
                let dynamic = model.dynamic_filter(&target)?;
                let (text_operator, first) = text
                    .map(TextCondition::first_input)
                    .unwrap_or((TextFilterOperator::Equal, String::new()));
                let second_input = text.and_then(TextCondition::second_input);
                let use_second_text = second_input.is_some();
                let (second_text_operator, second) =
                    second_input.unwrap_or((TextFilterOperator::Equal, String::new()));
                let mode = if dynamic.is_some() {
                    ConditionMode::Dynamic
                } else if rank.is_some() {
                    ConditionMode::Rank
                } else if text.is_some() {
                    ConditionMode::Text
                } else {
                    ConditionMode::Comparison(FilterData::Number)
                };
                let rank = rank.unwrap_or(RankFilter {
                    top: true,
                    percent: false,
                    amount: 10.,
                });
                Ok(ConditionDialog {
                    target,
                    had_criterion,
                    mode,
                    operator: FilterOperator::Greater,
                    dynamic: dynamic.unwrap_or_default(),
                    rank,
                    rank_amount: rank.amount.to_string().replace('.', ","),
                    text_operator,
                    second_text_operator,
                    use_second_text,
                    and: text.is_none_or(TextCondition::requires_both),
                    first,
                    second,
                    error: None,
                    focus_first: true,
                })
            });
        match selected {
            Ok(dialog) => self.conditions = Some(dialog),
            Err(err) => self.status = err,
        }
    }

    fn show_condition_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.conditions else {
            return;
        };
        let mut apply = None;
        let mut clear = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("filter_condition")).show(ctx, |ui| {
            let col = number_to_column(dialog.target.column).unwrap();
            ui.set_min_width(352.);
            ui.heading(format!("Filtrar coluna {col} por condição"));
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (ConditionMode::Comparison(FilterData::Number), "Número"),
                    (ConditionMode::Comparison(FilterData::Date), "Data"),
                    (ConditionMode::Text, "Texto"),
                    (ConditionMode::Rank, "Maiores/menores"),
                    (ConditionMode::Dynamic, "Dinâmico"),
                ] {
                    if ui.radio(dialog.mode == mode, label).clicked() && dialog.mode != mode {
                        dialog.mode = mode;
                        dialog.focus_first = true;
                        dialog.error = None;
                    }
                }
            });
            let data = match dialog.mode {
                ConditionMode::Comparison(data) => data,
                _ => FilterData::Number,
            };
            let submit = if dialog.mode == ConditionMode::Dynamic {
                egui::ComboBox::from_id_salt("dynamic_filter_preset")
                    .width(338.)
                    .selected_text(dialog.dynamic.label())
                    .show_ui(ui, |ui| {
                        for (i, &(preset, _, label)) in DynamicFilter::OPTIONS.iter().enumerate() {
                            if matches!(i, 2 | 18 | 22) {
                                ui.separator();
                            }
                            ui.selectable_value(&mut dialog.dynamic, preset, label);
                        }
                    });
                false
            } else if dialog.mode == ConditionMode::Rank {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut dialog.rank.top, true, "Maiores");
                    ui.radio_value(&mut dialog.rank.top, false, "Menores");
                    ui.separator();
                    ui.radio_value(&mut dialog.rank.percent, false, "Itens");
                    ui.radio_value(&mut dialog.rank.percent, true, "Percentual");
                });
                let hint = if dialog.rank.percent {
                    "1 a 100"
                } else {
                    "1 a 500"
                };
                let field = ui.add(
                    TextEdit::singleline(&mut dialog.rank_amount)
                        .id(egui::Id::new("rank_filter_amount"))
                        .hint_text(hint),
                );
                if ui.is_visible() && std::mem::take(&mut dialog.focus_first) {
                    field.request_focus();
                }
                field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
            } else {
                let text_operator = |ui: &mut egui::Ui, id, selected: &mut TextFilterOperator| {
                    egui::ComboBox::from_id_salt(id)
                        .selected_text(selected.label())
                        .show_ui(ui, |ui| {
                            for op in TextFilterOperator::ALL {
                                ui.selectable_value(selected, op, op.label());
                            }
                        });
                };
                if dialog.mode == ConditionMode::Text {
                    text_operator(ui, "filter_text_first", &mut dialog.text_operator);
                } else {
                    egui::ComboBox::from_id_salt("filter_comparison")
                        .selected_text(comparison_label(data, dialog.operator))
                        .show_ui(ui, |ui| {
                            use FilterOperator::*;
                            for op in [Greater, AtLeast, Less, AtMost, Between] {
                                ui.selectable_value(
                                    &mut dialog.operator,
                                    op,
                                    comparison_label(data, op),
                                );
                            }
                        });
                }
                let hint = if dialog.mode == ConditionMode::Text {
                    "Ex.: Ana*"
                } else if data == FilterData::Date {
                    "DD/MM/AAAA"
                } else {
                    "Ex.: 125,50"
                };
                let between = dialog.mode != ConditionMode::Text
                    && dialog.operator == FilterOperator::Between;
                if between {
                    ui.label("Início");
                }
                let first = ui.add(
                    TextEdit::singleline(&mut dialog.first)
                        .id(egui::Id::new("filter_condition_first"))
                        .hint_text(hint),
                );
                if ui.is_visible() && std::mem::take(&mut dialog.focus_first) {
                    first.request_focus();
                }
                let second = if dialog.mode == ConditionMode::Text {
                    ui.checkbox(&mut dialog.use_second_text, "Adicionar segunda condição");
                    dialog.use_second_text.then(|| {
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut dialog.and, true, "E");
                            ui.radio_value(&mut dialog.and, false, "OU");
                        });
                        text_operator(ui, "filter_text_second", &mut dialog.second_text_operator);
                        ui.add(TextEdit::singleline(&mut dialog.second).hint_text(hint))
                    })
                } else if between {
                    ui.label("Fim");
                    Some(ui.add(TextEdit::singleline(&mut dialog.second).hint_text(hint)))
                } else {
                    None
                };
                (first.lost_focus() || second.is_some_and(|field| field.lost_focus()))
                    && ui.input(|input| input.key_pressed(Key::Enter))
            };
            if let Some(error) = &dialog.error {
                ui.colored_label(Color32::DARK_RED, error);
            }
            ui.separator();
            if dialog.had_criterion {
                clear = ui.button("Limpar filtro desta coluna").clicked();
            }
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new("Aplicar filtro").strong())
                    .clicked()
                    || submit
                {
                    let condition = if dialog.mode == ConditionMode::Dynamic {
                        Ok(ConditionSelection::Dynamic(dialog.dynamic))
                    } else if dialog.mode == ConditionMode::Rank {
                        dialog
                            .rank_amount
                            .trim()
                            .replace(',', ".")
                            .parse::<f64>()
                            .map_err(|_| "Digite um número válido.".to_owned())
                            .and_then(|amount| {
                                RankFilter {
                                    amount,
                                    ..dialog.rank
                                }
                                .validate()
                            })
                            .map(ConditionSelection::Rank)
                    } else if dialog.mode == ConditionMode::Text {
                        let second = dialog
                            .use_second_text
                            .then_some((dialog.second_text_operator, dialog.second.as_str()));
                        TextCondition::from_input(
                            dialog.text_operator,
                            &dialog.first,
                            second,
                            dialog.and,
                        )
                        .map(ConditionSelection::Text)
                    } else {
                        FilterCondition::from_input(
                            data,
                            dialog.operator,
                            &dialog.first,
                            &dialog.second,
                        )
                        .map(ConditionSelection::Numeric)
                    };
                    match condition {
                        Ok(condition) => apply = Some(condition),
                        Err(error) => dialog.error = Some(error),
                    }
                }
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if clear {
            let target = self.conditions.take().unwrap().target;
            self.apply_filter(ctx, target, FilterSelection::default());
        } else if let Some(condition) = apply {
            let target = self.conditions.take().unwrap().target;
            let Some(mut model) = self.model.take() else {
                return;
            };
            self.start(ctx.clone(), "Aplicando filtro…", move || {
                let result = match condition {
                    ConditionSelection::Numeric(condition) => {
                        model.edit_filter_condition(target, condition)
                    }
                    ConditionSelection::Text(condition) => {
                        model.edit_text_filter(target, condition)
                    }
                    ConditionSelection::Rank(rank) => model.edit_rank_filter(target, rank),
                    ConditionSelection::Dynamic(preset) => {
                        model.edit_dynamic_filter(target, preset)
                    }
                };
                Finished::Filtered(model, result)
            });
        } else if cancel || modal.should_close() {
            self.conditions = None;
        }
    }

    fn open_sort_dialog(&mut self, ctx: &egui::Context) {
        if !self.require_single_area() {
            return;
        }
        let Some(model) = self.model.take() else {
            return;
        };
        let (sheet, active, selected) = (self.sheet, self.active, self.selection());
        self.start(ctx.clone(), "Identificando intervalo…", move || {
            let result = model
                .sort_target(sheet, selected, active)
                .map(|mut target| {
                    let columns = (target.area.left..=target.area.right)
                        .map(|column| {
                            let letter = number_to_column(column).unwrap();
                            let name = model
                                .get_formatted_cell_value(sheet, target.area.top, column)
                                .unwrap_or_default();
                            let label = if name.is_empty() {
                                letter
                            } else {
                                format!("{letter} · {name}")
                            };
                            (column, label)
                        })
                        .collect();
                    let saved = model.saved_sort_levels(&mut target);
                    SortDialog::new(target, columns, active, saved)
                });
            Finished::SortOptions(model, result)
        });
    }

    fn show_sort_dialog(&mut self, ctx: &egui::Context) {
        let (Some(dialog), Some(_)) = (&mut self.sort_dialog, &self.model) else {
            return;
        };
        match dialog.show(ctx) {
            Some(sort_ui::Action::Cancel) => self.sort_dialog = None,
            Some(sort_ui::Action::Apply(levels)) => {
                let dialog = self.sort_dialog.take().unwrap();
                self.apply_sort(ctx, dialog.target, levels);
            }
            Some(sort_ui::Action::Load(key)) => {
                let target = dialog.target.clone();
                let model = self.model.take().unwrap();
                self.start(ctx.clone(), "Lendo cores e ícones…", move || {
                    let appearance = model.sort_appearance(&target, key.0);
                    Finished::SortAppearance(model, key, appearance)
                });
            }
            None => {}
        }
    }

    fn apply_sort(&mut self, ctx: &egui::Context, target: SortTarget, levels: Vec<SortLevel>) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        let started = Instant::now();
        let label = if target.orientation == book::SortOrientation::Columns {
            "Classificando colunas…"
        } else {
            "Classificando linhas…"
        };
        self.start(ctx.clone(), label, move || {
            let result = model
                .plan_sort_levels(target, &levels)
                .and_then(|mut edit| {
                    if edit.changed() {
                        edit.swap(&mut model)?;
                    }
                    Ok(edit)
                });
            Finished::Sorted(model, result, started)
        });
    }

    fn open_table_dialog(&mut self, ctx: &egui::Context) {
        if !self.require_single_area() {
            return;
        }
        let Some(model) = self.model.take() else {
            return;
        };
        let selection = self.selection();
        let sheet = self.sheet;
        self.start(ctx.clone(), "Identificando intervalo…", move || {
            let result = model
                .table_selection(sheet, selection)
                .map(|range| TableDialog {
                    range,
                    name: model.suggested_table_name(),
                    has_headers: true,
                });
            Finished::TableOptions(model, result)
        });
    }

    fn show_table_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.table_dialog else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("create_table")).show(ctx, |ui| {
            ui.set_min_width(300.);
            ui.heading("Criar tabela");
            let GridRange { top, left, bottom, right } = dialog.range;
            let start = number_to_column(left).unwrap();
            let end = number_to_column(right).unwrap();
            ui.label(format!("Intervalo selecionado · {start}{top}:{end}{bottom}"));
            ui.horizontal(|ui| {
                ui.label("Nome");
                ui.add(TextEdit::singleline(&mut dialog.name).desired_width(200.));
            });
            ui.checkbox(&mut dialog.has_headers, "O intervalo já tem cabeçalhos");
            if !dialog.has_headers {
                ui.label("Os cabeçalhos serão criados na primeira linha. Os dados da área descem uma linha.");
            }
            ui.separator();
            ui.horizontal(|ui| {
                apply = ui.add_enabled(!dialog.name.trim().is_empty(), egui::Button::new(RichText::new("Criar tabela").strong())).clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if apply {
            let dialog = self.table_dialog.take().unwrap();
            let Some(mut model) = self.model.take() else {
                return;
            };
            let sheet = self.sheet;
            self.start(ctx.clone(), "Criando tabela…", move || {
                let result =
                    model.create_table(sheet, dialog.range, dialog.name.trim(), dialog.has_headers);
                Finished::TableCreated(model, result)
            });
        } else if cancel || modal.should_close() {
            self.table_dialog = None;
        }
    }

    fn open_find_dialog(&mut self, replace: bool) {
        if !self.require_single_area() {
            return;
        }
        if let Some(dialog) = &mut self.find_dialog {
            dialog.change_mode(replace);
        } else {
            self.find_dialog = Some(FindDialog::new(self.sheet, self.selection(), replace));
        }
    }

    fn show_find_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.find_dialog else {
            return;
        };
        let ready = self.task.is_none() && self.model.is_some();
        let editable = ready && self.limitations.is_empty();
        match dialog.show(ctx, self.model.as_ref(), ready, editable) {
            Some(SearchAction::Close) => self.find_dialog = None,
            Some(SearchAction::GoTo(address)) => self.jump_to_result(address),
            Some(SearchAction::ReplaceAll) => self.start_replace(ctx, None),
            Some(SearchAction::Find(intent)) if dialog.results.is_some() => {
                self.use_find_results(ctx, intent)
            }
            Some(SearchAction::Find(intent)) => {
                let Some(model) = self.model.take() else {
                    return;
                };
                let scope = dialog.scope();
                let query = dialog.query.clone();
                let replacing = dialog.replacing;
                dialog.status = "Localizando células…".into();
                self.start(ctx.clone(), "Localizando células…", move || {
                    let result = if replacing {
                        model.find_replaceable_cells(scope, &query)
                    } else {
                        model.find_cells(scope, &query)
                    };
                    Finished::Found(model, result, intent)
                });
            }
            None => {}
        }
    }

    fn use_find_results(&mut self, ctx: &egui::Context, intent: SearchIntent) {
        let Some(dialog) = &self.find_dialog else {
            return;
        };
        let (row, column) = self.active;
        let active = SearchAddress {
            sheet: self.sheet,
            row,
            column,
        };
        let address = match intent {
            SearchIntent::List => None,
            SearchIntent::Next => dialog.next(active, false),
            SearchIntent::Previous => dialog.next(active, true),
            SearchIntent::ReplaceOne => dialog.selected.or_else(|| dialog.next(active, false)),
        };
        if let Some(address) = address {
            self.jump_to_result(address);
            if matches!(intent, SearchIntent::ReplaceOne) {
                self.start_replace(ctx, Some(address));
            }
        }
    }

    fn jump_to_result(&mut self, address: SearchAddress) {
        if address.sheet != self.sheet {
            self.remember_sheet_position();
            let Some(book) = &mut self.model else { return };
            if book.activate_tab(address.sheet).is_err() {
                return;
            }
            self.show_tab(address.sheet);
        }
        let (frozen_rows, frozen_columns) = self.frozen_panes();
        if address.column > frozen_columns
            && !(self.first_col..=self.last_drawn_column).contains(&address.column)
        {
            self.first_col = address.column;
        }
        self.select_cell((address.row, address.column), false);
        if address.row > frozen_rows {
            self.scroll = Some(self.row_heights.top(self.row_index(address.row), ROW));
        }
        self.load_active();
        if let Some(dialog) = &mut self.find_dialog {
            dialog.selected = Some(address);
            let hidden_row = self.hidden_rows.binary_search(&address.row).is_ok();
            let hidden_column = self
                .model
                .as_ref()
                .and_then(|book| book.is_column_hidden(address.sheet, address.column).ok())
                .unwrap_or(false);
            let count = dialog.results.as_ref().map_or(0, |rows| rows.len());
            dialog.status = if hidden_row || hidden_column {
                format!("{count} células encontradas · resultado em linha ou coluna oculta")
            } else {
                format!("{count} células encontradas.")
            };
        }
    }

    fn start_replace(&mut self, ctx: &egui::Context, only: Option<SearchAddress>) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(dialog) = &mut self.find_dialog else {
            return;
        };
        let Some(mut model) = self.model.take() else {
            return;
        };
        let scope = dialog.scope();
        let query = dialog.query.clone();
        let replacement = dialog.replacement.clone();
        dialog.status = "Substituindo ocorrências…".into();
        self.start(ctx.clone(), "Substituindo ocorrências…", move || {
            let result = model.replace_cells(scope, &query, &replacement, only);
            Finished::Replaced(model, result)
        });
    }

    fn open_format_dialog(&mut self) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let (row, column) = self.active;
        match model.get_style_for_cell(self.sheet, row, column) {
            Ok(style) => {
                let theme = &model.workbook.theme;
                let fill = grid_style::resolve_color(
                    &style.fill.color,
                    theme,
                    Color32::from_rgb(255, 241, 189),
                );
                let text = grid_style::resolve_color(&style.font.color, theme, INK);
                self.format_dialog = Some(FormatDialog::new(self.selection(), style, fill, text));
            }
            Err(err) => self.status = err,
        }
    }

    fn show_format_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.format_dialog else {
            return;
        };
        if let Some(action) = dialog.show(ctx) {
            let range = dialog.range;
            self.format_dialog = None;
            if let FormatAction::Apply(patch) = action {
                self.format_selection(ctx, range, patch);
            }
        }
    }

    fn show_conditional_dialog(&mut self, ctx: &egui::Context) {
        let (Some(dialog), Some(book)) = (&mut self.conditional_dialog, &self.model) else {
            return;
        };
        let editable = self.limitations.is_empty();
        let Some(action) = dialog.show(ctx, book, self.sheet, editable) else {
            return;
        };
        if let ConditionalAction::OpenEdit(index) = action {
            if editable && let Some(rule) = book.highlight_rule(self.sheet, index) {
                self.conditional_dialog = Some(ConditionalDialog::edit(index, rule));
            }
            return;
        }
        let next = match (&action, dialog) {
            (ConditionalAction::Save(index, ..) | ConditionalAction::Move(index, _), _) => {
                Some(ConditionalDialog::manage(Some(*index)))
            }
            (ConditionalAction::Remove(_), _) => Some(ConditionalDialog::manage(None)),
            (ConditionalAction::Close, ConditionalDialog::Edit { index, .. }) => {
                Some(ConditionalDialog::manage(Some(*index)))
            }
            _ => None,
        };
        let previous = std::mem::replace(&mut self.conditional_dialog, next);
        if !editable || matches!(action, ConditionalAction::Close) {
            return;
        }
        let draft = matches!(
            action,
            ConditionalAction::Apply(..) | ConditionalAction::Save(..)
        )
        .then_some(previous)
        .flatten();
        let mut book = self.model.take().unwrap();
        let sheet = self.sheet;
        self.start(
            ctx.clone(),
            "Atualizando formatação condicional…",
            move || {
                let (result, description) = match action {
                    ConditionalAction::Apply(rule, colors) => (
                        book.add_highlight_rule(sheet, rule, colors),
                        "Regra de formatação aplicada.",
                    ),
                    ConditionalAction::Save(index, rule, colors) => (
                        book.edit_highlight_rule(sheet, index, rule, colors),
                        "Regra de formatação atualizada.",
                    ),
                    ConditionalAction::Move(index, up) => (
                        book.move_conditional_rule(sheet, index, up),
                        "Prioridade da regra atualizada.",
                    ),
                    ConditionalAction::Remove(index) => (
                        book.remove_conditional_rule(sheet, index),
                        "Regra de formatação excluída.",
                    ),
                    ConditionalAction::OpenEdit(_) | ConditionalAction::Close => unreachable!(),
                };
                Finished::Conditional(book, result, description, draft)
            },
        );
    }

    fn open_dimension_dialog(&mut self, first: Dimension, last: i32) {
        if !self.require_single_area() {
            return;
        }
        let Some(worksheet) = self
            .model
            .as_ref()
            .and_then(|book| book.workbook.worksheet(self.sheet).ok())
        else {
            return;
        };
        let value = match first {
            Dimension::Row(row) => worksheet
                .rows
                .iter()
                .find(|item| item.r == row && item.custom_height)
                .map_or(f64::from(ROW) * 0.75, |item| item.height),
            Dimension::Column(column) => {
                let Ok(pixels) = worksheet.get_actual_column_width(column) else {
                    return;
                };
                pixels / ironcalc::base::COLUMN_WIDTH_FACTOR
            }
        };
        let initial_text = format!("{value:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .replace('.', ",");
        self.dimension_dialog = Some(DimensionDialog {
            first,
            last,
            initial_size: value,
            draft: initial_text.clone(),
            initial_text,
            focus: true,
        });
    }

    fn show_dimension_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dimension_dialog else {
            return;
        };
        let (title, unit, first, last) = match dialog.first {
            Dimension::Row(first) => (
                "Altura da linha",
                "Altura em pontos",
                first.to_string(),
                dialog.last.to_string(),
            ),
            Dimension::Column(first) => (
                "Largura da coluna",
                "Largura em caracteres do XLSX",
                number_to_column(first).unwrap(),
                number_to_column(dialog.last).unwrap(),
            ),
        };
        let mut apply = None;
        let mut cancel = false;
        let modal = egui::Modal::new("dimension_dialog".into()).show(ctx, |ui| {
            ui.set_min_width(250.);
            ui.heading(title);
            if first == last {
                ui.label(format!("Seleção {first}"));
            } else {
                ui.label(format!("Seleção de {first} a {last}"));
            }
            let label = ui.label(unit);
            let field = ui
                .add(TextEdit::singleline(&mut dialog.draft).desired_width(130.))
                .labelled_by(label.id);
            if dialog.focus {
                field.request_focus();
                go_to::select_text(&field, &dialog.draft);
                dialog.focus = false;
            }
            let maximum = dialog.first.maximum();
            let value = if dialog.draft == dialog.initial_text {
                Some(dialog.initial_size)
            } else {
                dialog.draft.trim().replace(',', ".").parse::<f64>().ok()
            }
            .filter(|&value| value > 0. && value <= maximum);
            if value.is_none() {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Digite um valor maior que zero e de até {maximum}."),
                );
            }
            ui.horizontal(|ui| {
                let confirmed = ui
                    .add_enabled(value.is_some(), egui::Button::new("OK"))
                    .clicked()
                    || field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                if confirmed {
                    apply = value;
                }
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if let Some(size) = apply {
            let dialog = self.dimension_dialog.take().unwrap();
            let Some(book) = self.model.as_mut() else {
                return;
            };
            match book.set_dimension_range(self.sheet, dialog.first, dialog.last, size) {
                Ok(edit) => {
                    if edit.changes_row_heights() {
                        self.refresh_row_heights();
                        self.keep_scroll_position();
                    }
                    self.history.record(Some(SheetEdit::Dimension(edit)));
                    self.status = match dialog.first {
                        Dimension::Row(_) => "Altura das linhas ajustada.",
                        Dimension::Column(_) => "Largura das colunas ajustada.",
                    }
                    .into();
                }
                Err(error) => self.status = error,
            }
        } else if cancel || modal.should_close() {
            self.dimension_dialog = None;
        }
    }

    fn format_selection(
        &mut self,
        ctx: &egui::Context,
        range: GridRange,
        patch: book::FormatPatch,
    ) {
        if let Some(mut model) = self.model.take() {
            let sheet = self.sheet;
            let areas = self.selection_areas.clone();
            self.start(ctx.clone(), "Formatando células…", move || {
                let result = if let Some(areas) = &areas {
                    model.format_cell_areas(sheet, areas, &patch)
                } else {
                    model.format_grid(sheet, range, &patch)
                }
                .map(|edit| (edit, None));
                Finished::Styled(model, result)
            });
        }
    }

    fn merge_selection(&mut self, ctx: &egui::Context, action: MergeAction) {
        self.edit_merge(ctx, self.selection(), action, false);
    }

    fn edit_merge(
        &mut self,
        ctx: &egui::Context,
        range: GridRange,
        action: MergeAction,
        confirmed: bool,
    ) {
        if !self.limitations.is_empty()
            || self.task.is_some()
            || self.cell_editor.is_some()
            || !self.require_single_area()
        {
            return;
        }
        if let Some(mut model) = self.model.take() {
            let sheet = self.sheet;
            self.start(ctx.clone(), "Ajustando mesclagens…", move || {
                let result = model.edit_merge(sheet, range, action, confirmed);
                Finished::Merged(model, result, range, action)
            });
        }
    }

    fn show_merge_confirmation(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.merge_confirmation else {
            return;
        };
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("confirmar_mesclagem")).show(ctx, |ui| {
            ui.set_width(360.);
            ui.heading("Mesclar células?");
            ui.label(match pending.discarded {
                1 => "O conteúdo de uma célula será apagado.".to_owned(),
                count => format!("O conteúdo de {count} células será apagado."),
            });
            ui.label("Onde houver várias células preenchidas, será mantido apenas o conteúdo do canto superior esquerdo.");
            ui.horizontal(|ui| {
                if ui.button("Cancelar").clicked() {
                    ui.close();
                }
                confirm = ui.button("Mesclar").clicked();
            });
        });
        if confirm {
            let pending = self.merge_confirmation.take().unwrap();
            self.edit_merge(ctx, pending.range, pending.action, true);
        } else if modal.should_close() {
            self.merge_confirmation = None;
        }
    }

    fn show_structure_dialog(&mut self, ctx: &egui::Context) {
        let Some((axis, first, last)) = self.structure_dialog else {
            return;
        };
        let mut action = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("edit_structure")).show(ctx, |ui| {
            ui.set_min_width(300.);
            let title = match axis {
                StructureAxis::Rows => "Editar linhas inteiras",
                StructureAxis::Columns => "Editar colunas inteiras",
            };
            ui.heading(title);
            ui.label(axis.span_label(first, last));
            if axis == StructureAxis::Rows && self.filter.is_some() {
                ui.label("A exclusão preserva as linhas ocultas pelo AutoFiltro.");
            }
            ui.horizontal(|ui| {
                let (insert, delete) = axis.structure_labels(first == last);
                if ui.button(insert).clicked() {
                    action = Some(StructureAction::Insert);
                }
                if ui.button(delete).clicked() {
                    action = Some(StructureAction::Delete);
                }
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if let Some(action) = action {
            self.structure_dialog = None;
            self.edit_structure(ctx, axis, first, last, action);
        } else if cancel || modal.should_close() {
            self.structure_dialog = None;
        }
    }

    fn edit_structure(
        &mut self,
        ctx: &egui::Context,
        axis: StructureAxis,
        first: i32,
        last: i32,
        action: StructureAction,
    ) {
        if !self.require_single_area() {
            return;
        }
        let Some(mut model) = self.model.take() else {
            return;
        };
        let sheet = self.sheet;
        let started = Instant::now();
        let label = match (axis, action) {
            (StructureAxis::Rows, StructureAction::Insert) => "Inserindo linhas…",
            (StructureAxis::Rows, StructureAction::Delete) => "Excluindo linhas…",
            (StructureAxis::Columns, StructureAction::Insert) => "Inserindo colunas…",
            (StructureAxis::Columns, StructureAction::Delete) => "Excluindo colunas…",
        };
        self.start(ctx.clone(), label, move || {
            let count = (last - first + 1) as usize;
            let prepared = match (axis, action) {
                (StructureAxis::Rows, StructureAction::Insert) => {
                    book::insertion(&model, sheet, first, last)
                        .map(|edit| (SheetEdit::Rows(edit), count))
                }
                (StructureAxis::Rows, StructureAction::Delete) => {
                    book::selected_row_deletion(&model, sheet, first, last)
                        .map(|(edit, count)| (SheetEdit::Rows(edit), count))
                }
                (StructureAxis::Columns, _) => book::column_edit(
                    &model,
                    sheet,
                    first,
                    last,
                    matches!(action, StructureAction::Insert),
                )
                .map(|edit| (SheetEdit::Columns(edit), count)),
            };
            let result = prepared.and_then(|(mut edit, count)| {
                edit.swap(&mut model)?;
                Ok(StructureResult {
                    edit,
                    count,
                    view: model.saved_view(sheet),
                })
            });
            Finished::SheetStructure(model, result, axis, action, first, started)
        });
    }

    fn default_delete_scope(&self) -> Scope {
        if self
            .model
            .as_ref()
            .zip(self.filter.as_ref())
            .is_some_and(|(book, (filter, _))| book.filter_is_table(filter))
        {
            Scope::Table
        } else {
            Scope::Sheet
        }
    }

    fn filter_at_selection(&self) -> Option<Filter> {
        self.model
            .as_ref()?
            .filter_at(self.sheet, self.active.0, self.active.1)
    }

    fn filter_visible_count(&self, filter: &Filter) -> usize {
        let start = self.hidden_rows.partition_point(|&row| row < filter.first);
        let end = self.hidden_rows.partition_point(|&row| row <= filter.last);
        ((filter.last - filter.first + 1).max(0) as usize).saturating_sub(end.saturating_sub(start))
    }

    fn open_delete_dialog(&mut self) {
        let Some(target) = self.filter_at_selection() else {
            return;
        };
        if self
            .filter
            .as_ref()
            .is_none_or(|(current, _)| *current != target)
        {
            let rows = self.model.as_ref().unwrap().visible_filter_rows(&target);
            self.filter = Some((target, rows));
        }
        let Some((filter, rows)) = &self.filter else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let span = self.selection();
        let selected = if let Some(areas) = &self.selection_areas {
            let rows = self
                .model
                .as_ref()
                .unwrap()
                .visible_filter_rows_in_areas(filter, rows, areas);
            DeletionRows::Exact(rows)
        } else {
            DeletionRows::Span(book::visible_row_span(rows, span.top, span.bottom))
        };
        let selection_only = !self.single_selection();
        self.delete_dialog = Some(DeleteDialog {
            selected,
            selection_only,
            scope: self.default_delete_scope(),
            keep_filter: selection_only,
        });
    }

    fn show_delete_dialog(&mut self, ctx: &egui::Context) {
        let table_allowed = self.default_delete_scope() == Scope::Table;
        let Some(dialog) = &mut self.delete_dialog else {
            return;
        };
        let (Some(book), Some((filter, rows))) = (&self.model, &self.filter) else {
            self.delete_dialog = None;
            return;
        };
        let total = rows.len();
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("excluir_linhas_visiveis")).show(ctx, |ui| {
            ui.set_min_width(320.);
            ui.set_max_width(430.);
            ui.heading("Excluir linhas visíveis");
            if let Some(area) = book
                .active_filter_areas(filter.sheet)
                .into_iter()
                .find(|area| {
                    area.range.top == filter.first - 1
                        && area.range.bottom == filter.last
                        && area.active_column == filter.column
                })
            {
                ui.label(workspace_ui::filter_area_label(
                    area.table.unwrap_or("AutoFiltro"),
                    area.range,
                ));
            }
            let selected_rows = dialog.selected.as_slice(rows);
            let selected = selected_rows.len();
            if ui
                .radio_value(
                    &mut dialog.selection_only,
                    true,
                    format!("Na seleção ({selected})"),
                )
                .changed()
            {
                dialog.keep_filter = true;
            }
            if ui
                .radio_value(
                    &mut dialog.selection_only,
                    false,
                    format!("Em todo o filtro ({total})"),
                )
                .changed()
            {
                dialog.keep_filter = false;
            }
            if table_allowed {
                ui.separator();
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Table,
                    "Apenas registros da tabela",
                );
                ui.radio_value(
                    &mut dialog.scope,
                    Scope::Sheet,
                    "Linhas inteiras da planilha",
                );
            }
            ui.checkbox(
                &mut dialog.keep_filter,
                "Manter filtro aplicado após excluir",
            );
            let chosen = if dialog.selection_only {
                selected_rows
            } else {
                rows.as_slice()
            };
            let allowed = if chosen.is_empty() {
                ui.label("A seleção está fora das linhas visíveis do filtro.");
                false
            } else {
                match book.preview_visible_deletion(filter, chosen, dialog.scope) {
                    Ok(impact) => {
                        if !impact.displaced.is_empty() {
                            ui.separator();
                            ui.label("Áreas que serão deslocadas");
                            ScrollArea::vertical().max_height(102.).show(ui, |ui| {
                                for area in impact.displaced {
                                    ui.label(format!(
                                        "{} · {} → {}",
                                        area.name,
                                        workspace_ui::filter_range_address(area.before),
                                        workspace_ui::filter_range_address(area.after),
                                    ));
                                }
                            });
                        }
                        true
                    }
                    Err(error) => {
                        ui.colored_label(Color32::DARK_RED, error);
                        false
                    }
                }
            };
            ui.horizontal(|ui| {
                cancel = ui.button("Cancelar").clicked();
                confirm = ui
                    .add_enabled(
                        allowed,
                        egui::Button::new(RichText::new("Excluir").strong()),
                    )
                    .clicked();
            });
        });
        if cancel || modal.should_close() {
            self.delete_dialog = None;
        } else if confirm {
            let dialog = self.delete_dialog.take().unwrap();
            self.delete(
                ctx,
                dialog.scope,
                dialog.selection_only.then_some(dialog.selected),
                dialog.keep_filter,
            );
        }
    }

    fn delete(
        &mut self,
        ctx: &egui::Context,
        scope: Scope,
        selected: Option<DeletionRows>,
        keep_filter: bool,
    ) {
        let started = Instant::now();
        let Some((filter, visible)) = &self.filter else {
            return;
        };
        let rows = selected
            .as_ref()
            .map_or(visible.as_slice(), |selected| selected.as_slice(visible));
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let anchor = if selected.is_some() {
            (rows[0], self.active.1)
        } else {
            (filter.first - 1, filter.column)
        };
        let Some(mut model) = self.model.take() else {
            return;
        };
        let (filter, visible) = self.filter.take().unwrap();
        self.start(ctx.clone(), "Excluindo linhas visíveis…", move || {
            let rows = selected
                .as_ref()
                .map_or(visible.as_slice(), |selected| selected.as_slice(&visible));
            let result = book::deletion_with_filter(&model, &filter, rows, scope, keep_filter)
                .and_then(|mut edit| {
                    edit.swap(&mut model)?;
                    let view = keep_filter
                        .then(|| model.saved_view_at(filter.sheet, filter.first - 1, filter.column))
                        .flatten();
                    Ok(DeletedResult { edit, view, anchor })
                });
            Finished::Deleted(model, result, count, started)
        });
    }

    fn history(&mut self, ctx: &egui::Context, redo: bool) {
        if self.model.is_none() || !self.limitations.is_empty() {
            return;
        }
        let Some(mut entry) = self.history.take(redo) else {
            return;
        };
        if matches!(entry.edit, SheetEdit::Tabs(_) | SheetEdit::TextImported(_)) {
            self.remember_sheet_position();
        }
        let mut model = self.model.take().unwrap();
        let (sheet, (row, column)) = (self.sheet, self.active);
        let previous_id = model.workbook.worksheets[sheet as usize].sheet_id;
        let status = if redo {
            "Refazendo alteração…"
        } else {
            "Desfazendo alteração…"
        };
        self.start(ctx.clone(), status, move || {
            let edit = &mut entry.edit;
            let result = edit.swap(&mut model);
            let view = matches!(
                edit,
                SheetEdit::Rows(_)
                    | SheetEdit::Columns(_)
                    | SheetEdit::Table(_)
                    | SheetEdit::Filter(_)
                    | SheetEdit::Subtotals(_)
            ) || matches!(edit, SheetEdit::Cells(cells) if cells.changed_table_view())
                || matches!(edit, SheetEdit::Scenario(changes) if changes.changed_table_view());
            let view = view
                .then(|| {
                    model
                        .saved_view_at(sheet, row, column)
                        .or_else(|| model.saved_view(sheet))
                })
                .flatten();
            Finished::History(model, entry, redo, view, previous_id, result)
        });
    }

    fn finish_tab_change(&mut self, previous_id: u32) {
        let book = self.model.as_ref().unwrap();
        let next = book.active_tab();
        if book.workbook.worksheets[next as usize].sheet_id != previous_id {
            self.show_tab(next);
            return;
        }
        if self.sheet != next {
            self.sheet = next;
            if let Some((filter, _)) = &mut self.filter {
                filter.sheet = next;
            }
            self.keep_scroll_position();
        }
        self.load_active();
    }

    fn show_tab(&mut self, sheet: u32) {
        self.sheet = sheet;
        self.header_resize = None;
        self.tab_drag = None;
        self.select_cell((1, 1), false);
        self.first_col = 1;
        self.last_drawn_column = 0;
        self.last_drawn_frozen_column = 0;
        self.drawn_rows = 0..0;
        self.drawn_frozen_rows = 0;
        self.grid_viewport = GridViewport::default();
        self.scroll = Some(0.);
        self.dragging_selection = false;
        self.restore_sheet_position();
        self.load_active();
    }

    fn tab_request(&mut self, ctx: &egui::Context, request: TabRequest) {
        if matches!(request, TabRequest::Select(sheet) if sheet == self.sheet) {
            self.revealed_tab = None;
            ctx.request_repaint();
            return;
        }
        if matches!(request, TabRequest::Select(_) | TabRequest::Add) {
            self.remember_sheet_position();
        }
        let Some(book) = &mut self.model else { return };
        match request {
            TabRequest::Select(sheet) => {
                if book.activate_tab(sheet).is_ok() {
                    self.show_tab(sheet);
                }
            }
            TabRequest::Add => {
                let mut index = book.workbook.worksheets.len() + 1;
                let name = loop {
                    let name = format!("Planilha{index}");
                    if book
                        .workbook
                        .worksheets
                        .iter()
                        .all(|s| !s.name.eq_ignore_ascii_case(&name))
                    {
                        break name;
                    }
                    index += 1;
                };
                if let Err(err) = book.add_sheet(&name) {
                    self.status = err;
                    return;
                }
                let sheet = (book.workbook.worksheets.len() - 1) as u32;
                book.activate_tab(sheet).expect("new sheet is visible");
                self.history.record(None);
                self.show_tab(sheet);
            }
            TabRequest::Rename(sheet) => {
                let name = book.workbook.worksheets[sheet as usize].name.clone();
                self.tab_dialog = Some(TabDialog::Rename {
                    sheet,
                    name,
                    focus: true,
                    error: None,
                });
            }
            TabRequest::Move(sheet) => {
                self.tab_dialog = Some(TabDialog::Move {
                    sheet,
                    before: None,
                });
            }
            TabRequest::MoveBefore { sheet, before } => {
                let to = before - u32::from(before > sheet);
                self.edit_tab(ctx, TabAction::Move { sheet, to });
            }
            TabRequest::Duplicate(sheet) => self.edit_tab(ctx, TabAction::Duplicate { sheet }),
            TabRequest::Color(sheet, color) => {
                self.edit_tab(ctx, TabAction::SetColor { sheet, color });
            }
            TabRequest::CustomColor(sheet) => {
                let current = &book.workbook.worksheets[sheet as usize].color;
                let color = grid_style::resolve_color(current, &book.workbook.theme, ACCENT);
                self.tab_dialog = Some(TabDialog::CustomColor {
                    sheet,
                    rgb: [color.r(), color.g(), color.b()],
                });
            }
            TabRequest::Hide(sheet) => self.edit_tab(ctx, TabAction::Hide { sheet }),
            TabRequest::Unhide => {
                if let Some(sheet) = book
                    .workbook
                    .worksheets
                    .iter()
                    .position(|s| s.state == SheetState::Hidden)
                {
                    self.tab_dialog = Some(TabDialog::Unhide {
                        sheet: sheet as u32,
                    });
                }
            }
        }
    }

    fn edit_tab(&mut self, ctx: &egui::Context, action: TabAction) {
        if !self.limitations.is_empty() {
            return;
        }
        self.remember_sheet_position();
        let Some(mut book) = self.model.take() else {
            return;
        };
        let previous_id = book.workbook.worksheets[self.sheet as usize].sheet_id;
        self.start(ctx.clone(), "Atualizando abas…", move || {
            let result = book.edit_tab(action);
            Finished::Tabs(book, result, previous_id)
        });
    }

    fn show_tab_dialog(&mut self, ctx: &egui::Context) {
        let (Some(dialog), Some(book)) = (&mut self.tab_dialog, &self.model) else {
            return;
        };
        let sheets = &book.workbook.worksheets;
        let mut action = None;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("edit_tab")).show(ctx, |ui| {
            ui.set_min_width(270.);
            match dialog {
                TabDialog::Rename {
                    sheet,
                    name,
                    focus,
                    error,
                } => {
                    ui.heading("Renomear planilha");
                    let input = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY));
                    if *focus {
                        input.request_focus();
                        *focus = false;
                    }
                    if input.changed() {
                        *error = None;
                    }
                    if let Some(error) = error {
                        ui.label(RichText::new(error.as_str()).color(Color32::DARK_RED));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Renomear").clicked()
                            || (input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            action = Some(TabAction::Rename {
                                sheet: *sheet,
                                name: name.clone(),
                            });
                        }
                        cancel = ui.button("Cancelar").clicked();
                    });
                }
                TabDialog::Move { sheet, before } => {
                    ui.heading(format!("Mover {}", sheets[*sheet as usize].name));
                    ui.label("Posição na pasta de trabalho");
                    let label = |index| {
                        sheets.get(index as usize).map_or_else(
                            || "No final".to_string(),
                            |s| format!("Antes de {}", s.name),
                        )
                    };
                    egui::ComboBox::from_id_salt("tab_move_before")
                        .selected_text(before.map_or_else(|| "Escolher posição".into(), label))
                        .show_ui(ui, |ui| {
                            for (index, item) in sheets.iter().enumerate() {
                                let index = index as u32;
                                if index != *sheet && item.state == SheetState::Visible {
                                    ui.selectable_value(before, Some(index), label(index));
                                }
                            }
                            ui.selectable_value(before, Some(sheets.len() as u32), "No final");
                        });
                    ui.horizontal(|ui| {
                        if let Some(before) = before
                            && ui.button("Mover").clicked()
                        {
                            let to = *before - u32::from(*before > *sheet);
                            action = Some(TabAction::Move { sheet: *sheet, to });
                        } else if before.is_none() {
                            ui.add_enabled(false, egui::Button::new("Mover"));
                        }
                        cancel = ui.button("Cancelar").clicked();
                    });
                }
                TabDialog::CustomColor { sheet, rgb } => {
                    ui.heading("Cor personalizada da guia");
                    ui.horizontal(|ui| {
                        ui.label("Cor");
                        ui.color_edit_button_srgb(rgb)
                            .on_hover_text("Escolher cor RGB");
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Aplicar").clicked() {
                            let [r, g, b] = *rgb;
                            action = Some(TabAction::SetColor {
                                sheet: *sheet,
                                color: Color::Rgb(format!("#{r:02X}{g:02X}{b:02X}")),
                            });
                        }
                        cancel = ui.button("Cancelar").clicked();
                    });
                }
                TabDialog::Unhide { sheet } => {
                    ui.heading("Reexibir planilha");
                    egui::ScrollArea::vertical()
                        .max_height(200.)
                        .show(ui, |ui| {
                            for (index, item) in sheets
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| s.state == SheetState::Hidden)
                            {
                                ui.selectable_value(sheet, index as u32, &item.name);
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Reexibir").clicked() {
                            action = Some(TabAction::Unhide { sheet: *sheet });
                        }
                        cancel = ui.button("Cancelar").clicked();
                    });
                }
            }
        });
        if let Some(action) = action {
            self.edit_tab(ctx, action);
        } else if cancel || response.should_close() {
            self.tab_dialog = None;
        }
    }

    fn sync_hidden_rows(&mut self) {
        self.hidden_rows.clear();
        self.row_styles.clear();
        self.row_heights = RowHeights::default();
        if let Some(book) = &self.model
            && let Some(sheet) = book.workbook.worksheets.get(self.sheet as usize)
        {
            self.hidden_rows.extend(
                sheet
                    .rows
                    .iter()
                    .filter(|row| row.hidden && (1..=1_048_576).contains(&row.r))
                    .map(|row| row.r),
            );
            if !sheet.outline.rows.hidden_spans().is_empty() {
                self.hidden_rows
                    .retain(|&row| !sheet.outline.rows.hides(row));
                self.hidden_rows.extend(
                    sheet
                        .outline
                        .rows
                        .hidden_spans()
                        .iter()
                        .flat_map(|&(first, last)| first..=last),
                );
            }
            self.hidden_rows.sort_unstable();
            self.hidden_rows.dedup();
            self.row_styles.extend(
                sheet
                    .rows
                    .iter()
                    .filter(|row| row.custom_format)
                    .map(|row| (row.r, row.s)),
            );
            self.row_heights = RowHeights::new(sheet, &self.hidden_rows, ROW);
        }
    }

    fn visible_row_count(&self) -> usize {
        1_048_576 - self.hidden_rows.len()
    }

    fn row_at(&self, index: usize) -> i32 {
        let rank = index as i32 + 1;
        let mut start = 0;
        let mut end = self.hidden_rows.len();
        while start < end {
            let middle = start + (end - start) / 2;
            // Subtract preceding hidden rows to compare in visible row coordinates.
            if self.hidden_rows[middle] - middle as i32 <= rank {
                start = middle + 1;
            } else {
                end = middle;
            }
        }
        (rank + start as i32).min(1_048_576)
    }

    fn move_row(&self, row: i32, direction: i32) -> i32 {
        let current = self.row_index(row);
        let next = if direction < 0 {
            current.checked_sub(1)
        } else {
            Some(current + usize::from(self.hidden_rows.binary_search(&row).is_err()))
        };
        next.filter(|&index| index < self.visible_row_count())
            .map_or(row, |index| self.row_at(index))
    }

    fn move_column(&self, current: i32, direction: i32) -> i32 {
        let mut column = current + direction;
        let worksheet = self
            .model
            .as_ref()
            .and_then(|book| book.workbook.worksheets.get(self.sheet as usize));
        while (1..=16_384).contains(&column) {
            if worksheet.is_none_or(|sheet| sheet.get_column_width(column).unwrap_or(0.) > 0.) {
                return column;
            }
            column += direction;
        }
        current
    }

    fn row_index(&self, row: i32) -> usize {
        (row - 1) as usize - self.hidden_rows.partition_point(|&hidden| hidden < row)
    }

    fn move_active(&mut self, rows: i32, columns: i32, extend: bool, jump: bool) {
        let from = if extend {
            self.selection_end
        } else {
            self.active
        };
        let next = if jump {
            self.block_edge(from, rows, columns)
        } else {
            self.step_grid_cell(from, rows, columns)
        };
        self.move_selection_to(next, extend);
    }

    fn step_grid_cell(&self, mut from: (i32, i32), rows: i32, columns: i32) -> (i32, i32) {
        if let Some(merge) = self
            .merged_cells()
            .iter()
            .find(|merge| merge.contains(from.0, from.1))
        {
            if rows > 0 {
                from.0 = merge.last_row();
            } else if rows < 0 {
                from.0 = merge.row;
            } else if columns > 0 {
                from.1 = merge.last_column();
            } else {
                from.1 = merge.column;
            }
        }
        if rows != 0 {
            (self.move_row(from.0, rows), from.1)
        } else {
            (from.0, self.move_column(from.1, columns))
        }
    }

    fn move_by_tab(&mut self, direction: i32) {
        let (row, column) = self.active;
        if self.single_selection()
            && let Some(book) = &self.model
            && let Some(table) = book::table_limits(book, self.sheet, row, column)
        {
            let area = table.data_area();
            if (area.top..=area.bottom).contains(&row) {
                let first = self.move_column(area.left - 1, 1);
                let last = self.move_column(area.right + 1, -1);
                if direction < 0 && column == first {
                    let previous = self.move_row(row, -1);
                    let target = if previous < row && previous >= area.top {
                        previous
                    } else {
                        self.move_row(area.bottom + 1, -1)
                    };
                    self.move_selection_to((target, last), false);
                    return;
                }
                if direction > 0 && column == last {
                    let next = self.move_row(row, 1);
                    if next > row && next <= area.bottom {
                        self.move_selection_to((next, first), false);
                        return;
                    }
                    let added_row = area.bottom + 1;
                    if self.limitations.is_empty()
                        && self.hidden_rows.binary_search(&added_row).is_err()
                    {
                        let book = self.model.as_mut().unwrap();
                        match book.append_blank_table_row(self.sheet, (row, column)) {
                            Ok(Some(edit)) => {
                                book.evaluate();
                                self.finish_value_entry(Some(edit));
                                self.move_selection_to((added_row, first), false);
                                return;
                            }
                            Ok(None) => {}
                            Err(error) => {
                                self.status = error;
                                return;
                            }
                        }
                    }
                }
            }
        }
        self.move_active(0, direction, false, false);
    }

    fn move_selection_to(&mut self, cell: (i32, i32), extend: bool) {
        self.select_cell(cell, extend);
        self.reveal_cell(if extend { cell } else { self.active });
        self.load_active();
    }

    fn move_by_page(&mut self, forward: bool, horizontal: bool, extend: bool) {
        let from = if extend {
            self.selection_end
        } else {
            self.active
        };
        let direction = if forward { 1 } else { -1 };
        if horizontal {
            self.move_horizontal_page(from, direction, extend);
        } else {
            self.move_vertical_page(from, direction, extend);
        }
    }

    fn move_vertical_page(&mut self, from: (i32, i32), direction: i32, extend: bool) {
        let minimum = self.row_index(self.frozen_panes().0 + 1);
        let total = self.visible_row_count();
        if minimum >= total {
            return;
        }
        let index = self.row_index(from.0).clamp(minimum, total - 1);
        let top = self.row_heights.top(index, ROW);
        let height = self.grid_viewport.height.max(ROW);
        let offset = if self.drawn_rows.contains(&index) {
            (top - self.grid_viewport.row_start).clamp(0., height)
        } else {
            0.
        };
        let mut target = self
            .row_heights
            .index_at(top + direction as f32 * height, total, ROW)
            .clamp(minimum, total - 1);
        // A row can be taller than the viewport. Page Down must still advance.
        if direction > 0 && target == index {
            target = (index + 1).min(total - 1);
        }
        self.move_selection_to((self.row_at(target), from.1), extend);
        let row = if extend {
            self.selection_end.0
        } else {
            self.active.0
        };
        let top = self.row_heights.top(self.row_index(row), ROW);
        self.scroll = Some((top - offset).max(self.row_heights.top(minimum, ROW)));
    }

    fn move_horizontal_page(&mut self, from: (i32, i32), direction: i32, extend: bool) {
        let Some(book) = &self.model else { return };
        let worksheet = &book.workbook.worksheets[self.sheet as usize];
        let frozen = self.frozen_panes().1;
        let minimum = self.move_column(frozen, 1);
        if minimum <= frozen {
            return;
        }
        let left = self.first_col.max(minimum);
        let following = self.move_column(left - 1, 1);
        let first = if following >= left {
            following
        } else {
            self.move_column(left, -1)
        };
        let width = self.grid_viewport.width.max(COL);
        let column_scale = grid_style::formula_column_scale(book.sheet_shows_formulas(self.sheet));
        let page_from = |start: i32| {
            let mut column = start;
            let mut remaining = width;
            loop {
                let next = self.move_column(column, direction);
                if next == column || next < minimum {
                    break;
                }
                let crossed = if direction > 0 { column } else { next };
                let size = grid_column_width(worksheet, crossed, column_scale);
                if size > remaining && column != start {
                    break;
                }
                column = next;
                remaining -= size;
            }
            column
        };
        let source = if from.1 <= frozen {
            first.max(minimum)
        } else {
            from.1
        };
        let target = page_from(source);
        let start = if (first..=self.last_drawn_column).contains(&source) {
            page_from(first).min(target)
        } else {
            target
        };
        self.move_selection_to((from.0, target), extend);
        let column = if extend {
            self.selection_end.1
        } else {
            self.active.1
        };
        if column >= minimum {
            self.first_col = start.min(column);
            // Variable widths can place the target beyond the new right edge.
            self.restore_column = Some(column);
        }
    }

    fn block_edge(&self, from: (i32, i32), rows: i32, columns: i32) -> (i32, i32) {
        let Some(worksheet) = self
            .model
            .as_ref()
            .and_then(|book| book.workbook.worksheets.get(self.sheet as usize))
        else {
            return from;
        };
        let direction = match (rows, columns) {
            (-1, _) => NavigationDirection::Up,
            (1, _) => NavigationDirection::Down,
            (_, -1) => NavigationDirection::Left,
            _ => NavigationDirection::Right,
        };
        let mut remaining_hidden = None;
        worksheet
            .navigate_to_visible_edge(from.0, from.1, direction, |(row, column)| {
                if rows == 0 {
                    let next = self.move_column(column, columns);
                    return (next != column).then_some((row, next));
                }
                // Seek into the sorted hidden rows once and walk them alongside the data.
                let hidden = remaining_hidden.get_or_insert_with(|| {
                    if rows > 0 {
                        &self.hidden_rows[self.hidden_rows.partition_point(|&r| r <= row)..]
                    } else {
                        &self.hidden_rows[..self.hidden_rows.partition_point(|&r| r < row)]
                    }
                });
                let mut next = row + rows;
                while let Some((&number, rest)) = if rows > 0 {
                    hidden.split_first()
                } else {
                    hidden.split_last()
                } {
                    if number != next {
                        break;
                    }
                    next += rows;
                    *hidden = rest;
                }
                (1..=1_048_576).contains(&next).then_some((next, column))
            })
            .unwrap_or(from)
    }

    fn move_to_boundary(&mut self, key: Key, control: bool, extend: bool) {
        let at = if key == Key::End {
            let Some(book) = &self.model else { return };
            let dimension = book.workbook.worksheets[self.sheet as usize].dimension();
            (dimension.max_row, dimension.max_column)
        } else {
            let from = if extend {
                self.selection_end
            } else {
                self.active
            };
            let (rows, columns) = self.frozen_panes();
            let row = if control {
                self.scroll = Some(0.);
                self.row_at(
                    self.row_index(rows + 1)
                        .min(self.visible_row_count().saturating_sub(1)),
                )
            } else {
                from.0
            };
            let first = self.move_column(columns, 1);
            let column = if first > columns {
                first
            } else {
                self.move_column(0, 1).max(1)
            };
            (row, column)
        };
        self.move_selection_to(at, extend);
    }

    fn move_to_adjacent_tab(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(book) = &self.model else { return };
        let sheets = &book.workbook.worksheets;
        let current = self.sheet as usize;
        let is_visible =
            |sheet: &ironcalc::base::types::Worksheet| sheet.state == SheetState::Visible;
        let next = if forward {
            sheets[current + 1..]
                .iter()
                .position(is_visible)
                .map(|index| current + 1 + index)
        } else {
            sheets[..current].iter().rposition(is_visible)
        };
        if let Some(next) = next {
            self.tab_request(ctx, TabRequest::Select(next as u32));
        }
    }
}

impl App {
    fn update_view(&mut self, ctx: &egui::Context) {
        self.receive(ctx);
        self.formula_audit.sync(self.history.current);
        if self.header_resize.is_some()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            self.header_resize = None;
        }
        if let Some((_, started)) = &mut self.measure_delete
            && !*started
            && self.task.is_none()
        {
            *started = true;
            if self
                .filter
                .as_ref()
                .is_some_and(|(_, rows)| !rows.is_empty())
                && self.limitations.is_empty()
            {
                self.delete(ctx, self.default_delete_scope(), None, false);
            } else {
                self.measurement = Some(serde_json::json!({
                    "status":"error", "error":"A medição exige um arquivo de teste com filtro ativo."
                }));
            }
        }
        let picking_print_titles = self
            .print_titles
            .as_ref()
            .is_some_and(|dialog| dialog.picking());
        let ready = self.task.is_none() && self.model.is_some() && !picking_print_titles;
        let editable = ready && self.limitations.is_empty();
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.needs_close_confirmation()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_window_close(ctx);
        }
        if ready
            && self.cell_editor.is_none()
            && self.go_to_dialog.is_none()
            && self.names_dialog.is_none()
            && self.formula_names.is_none()
            && !self.adding_watch()
            && self.selection_names_dialog.is_none()
            && self.delete_dialog.is_none()
            && self.merge_confirmation.is_none()
            && self.validation_choices.is_none()
            && self.validation_confirmation.is_none()
            && self.validation_setup.is_none()
            && self.text_columns.is_none()
            && self.picker.is_none()
            && self.color_filter.is_none()
            && self.conditions.is_none()
            && self.sort_dialog.is_none()
            && self.advanced_filter_dialog.is_none()
            && self.consolidate_dialog.is_none()
            && self.goal_seek_dialog.is_none()
            && self.data_table_dialog.is_none()
            && self.text_import_dialog.is_none()
            && self.text_export_dialog.is_none()
            && self.scenarios_dialog.is_none()
            && self.format_dialog.is_none()
            && self.conditional_dialog.is_none()
            && self.dimension_dialog.is_none()
            && self.zoom_dialog.is_none()
            && self.paste_special.is_none()
            && self.table_dialog.is_none()
            && self.totals_dialog.is_none()
            && self.subtotal_dialog.is_none()
            && self.print_titles.is_none()
            && self.page_setup.is_none()
            && self.print_preview.is_none()
            && self.tab_dialog.is_none()
            && self.structure_dialog.is_none()
            && self.pending_transition.is_none()
        {
            if self.find_dialog.is_none()
                && !ctx.wants_keyboard_input()
                && self.model.as_ref().is_some_and(|book| {
                    book.validation_input_message(self.sheet, self.active.0, self.active.1)
                        .is_some()
                })
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
            {
                self.validation_prompt_dismissed = Some((self.sheet, self.active));
            }
            if self.find_dialog.is_none() {
                let calculation = ctx.input_mut(|input| {
                    if input.consume_key(egui::Modifiers::SHIFT, Key::F9) {
                        Some(Some(self.sheet))
                    } else if input.consume_key(egui::Modifiers::NONE, Key::F9) {
                        Some(None)
                    } else {
                        None
                    }
                });
                if let Some(sheet) = calculation {
                    self.calculate_now(ctx, sheet);
                }
                if ctx.input_mut(take_show_formulas_shortcut) {
                    self.toggle_sheet_formulas();
                }
                if ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::F3)
                }) {
                    if editable {
                        self.open_selection_names();
                    }
                } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::F3)) {
                    self.open_names(false);
                }
            }
            if self.find_dialog.is_none()
                && ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::CTRL, Key::G)
                        || i.consume_key(egui::Modifiers::NONE, Key::F5)
                })
            {
                self.address_draft = None;
                self.go_to_dialog = Some(go_to::Dialog::new(String::new(), None));
            } else if self.find_dialog.is_none()
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::ALT, Key::Semicolon))
            {
                self.start_special_search(
                    ctx,
                    go_to::SpecialOptions {
                        mode: go_to::SpecialMode::Visible,
                        kinds: book::CellKinds::default(),
                    },
                );
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::F)) {
                self.open_find_dialog(false);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::H)) {
                self.open_find_dialog(true);
            }
            if self.find_dialog.is_none()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::O))
            {
                self.choose_file(ctx);
            }
            if self.find_dialog.is_none()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::P))
            {
                self.open_print_preview();
            }
            if self.find_dialog.is_none() {
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::S)) {
                    self.save_current(ctx);
                } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F12)) {
                    self.save_as(ctx);
                }
            }
            if self.find_dialog.is_none()
                && self.go_to_dialog.is_none()
                && !ctx.wants_keyboard_input()
            {
                if editable && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F3)) {
                    self.open_formula_names(ctx);
                }
                if editable && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::T)) {
                    self.open_table_dialog(ctx);
                }
                if editable && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Num1)) {
                    self.open_format_dialog();
                }
                if editable {
                    let direction = ctx.input_mut(|i| {
                        if i.consume_key(egui::Modifiers::CTRL, Key::D) {
                            Some(FillDirection::Down)
                        } else if i.consume_key(egui::Modifiers::CTRL, Key::R) {
                            Some(FillDirection::Right)
                        } else {
                            None
                        }
                    });
                    if let Some(direction) = direction {
                        self.fill_selection(ctx, direction);
                    }
                }
                if editable {
                    use egui::Modifiers;
                    if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::L))
                    {
                        self.toggle_auto_filter(ctx);
                    } else if ctx
                        .input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::ALT, Key::L))
                    {
                        self.reapply_filter(ctx);
                    } else if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowDown)) {
                        let (row, column) = self.active;
                        if self
                            .model
                            .as_ref()
                            .is_some_and(|book| book.has_filter_arrow(self.sheet, row, column))
                        {
                            self.load_filter_values(ctx, true);
                        } else {
                            self.open_validation_choices();
                        }
                    }
                }
                let paste_special = editable
                    && ctx.input_mut(|input| {
                        input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, Key::V)
                    });
                if paste_special {
                    self.open_paste_special();
                }
                let clipboard_event = ctx.input_mut(|input| {
                    input
                        .events
                        .iter()
                        .position(|event| {
                            matches!(event, egui::Event::Copy | egui::Event::Paste(_))
                        })
                        .map(|index| input.events.remove(index))
                });
                match clipboard_event {
                    Some(egui::Event::Copy) => self.copy_cells(ctx, self.selection(), false),
                    Some(egui::Event::Paste(text)) if !paste_special => self.paste(ctx, text, true),
                    _ => {}
                }
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Z)) {
                    self.history(ctx, false);
                }
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Y)) {
                    self.history(ctx, true);
                }
                if editable
                    && self.task.is_none()
                    && self.validation_choices.is_none()
                    && !paste_special
                {
                    let sum = ctx.input_mut(|input| {
                        let pressed = input.consume_key(egui::Modifiers::ALT, Key::Equals);
                        if pressed {
                            input.events.retain(
                                |event| !matches!(event, egui::Event::Text(text) if text == "="),
                            );
                        }
                        pressed
                    });
                    if sum {
                        self.autosum(ctx);
                    } else if ctx
                        .input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::F2))
                    {
                        self.begin_cell_editor(ctx, EditorStart::Existing(None));
                    } else if let Some(text) = CellEditor::take_initial_text(ctx) {
                        self.begin_cell_editor(ctx, EditorStart::Typed(text));
                    }
                }
                let pressed = ctx.input(|input| {
                    input.events.iter().find_map(|event| match event {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } if (!modifiers.alt
                            || !modifiers.ctrl && matches!(key, Key::PageUp | Key::PageDown))
                            && (*key != Key::Backspace || modifiers.ctrl && !modifiers.shift)
                            && matches!(
                                key,
                                Key::ArrowUp
                                    | Key::ArrowDown
                                    | Key::ArrowLeft
                                    | Key::ArrowRight
                                    | Key::Home
                                    | Key::End
                                    | Key::PageUp
                                    | Key::PageDown
                                    | Key::Backspace
                                    | Key::Delete
                                    | Key::Enter
                                    | Key::Tab
                            ) =>
                        {
                            Some((*key, *modifiers))
                        }
                        _ => None,
                    })
                });
                if let Some((key, modifiers)) = pressed
                    && self.task.is_none()
                    && self.cell_editor.is_none()
                    && self.validation_choices.is_none()
                {
                    let shift = modifiers.shift;
                    let control = modifiers.ctrl;
                    let direction = if shift { -1 } else { 1 };
                    match key {
                        Key::Delete => self.clear_selection(ctx),
                        Key::ArrowUp => self.move_active(-1, 0, shift, control),
                        Key::ArrowDown => self.move_active(1, 0, shift, control),
                        Key::ArrowLeft => self.move_active(0, -1, shift, control),
                        Key::ArrowRight => self.move_active(0, 1, shift, control),
                        Key::Home => self.move_to_boundary(key, control, shift),
                        Key::End if control => self.move_to_boundary(key, control, shift),
                        Key::PageUp | Key::PageDown if control && !shift => {
                            self.move_to_adjacent_tab(ctx, key == Key::PageDown);
                        }
                        Key::PageUp | Key::PageDown if !control => {
                            ctx.input_mut(|input| input.consume_key(modifiers, key));
                            self.move_by_page(key == Key::PageDown, modifiers.alt, shift);
                        }
                        Key::Backspace if control => {
                            ctx.input_mut(|input| input.consume_key(modifiers, key));
                            self.reveal_cell(self.active);
                        }
                        Key::Enter | Key::Tab if !control && !modifiers.command => {
                            ctx.input_mut(|input| {
                                input.consume_key(modifiers, key);
                            });
                            if key == Key::Enter {
                                self.move_active(direction, 0, false, false);
                            } else {
                                ctx.memory_mut(|memory| {
                                    memory.move_focus(egui::FocusDirection::None);
                                });
                                self.move_by_tab(direction);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if editable
            && self.cell_editor.is_some()
            && self.formula_names.is_none()
            && self.pending_transition.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F3))
        {
            self.open_formula_names(ctx);
        }
        if ready
            && self.pending_transition.is_none()
            && self.formula_names.is_none()
            && ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::U)
            })
        {
            self.preferences.formula_expanded =
                !self.preferences.formula_bar_visible || !self.preferences.formula_expanded;
            self.preferences.formula_bar_visible = true;
        }
        let editing = self.cell_editor.is_some();
        let editing_in_bar = self.formula_editor_in_bar();
        let mut editor_command =
            if self.pending_transition.is_none() && self.formula_names.is_none() {
                self.cell_editor
                    .as_mut()
                    .and_then(|editor| editor.keyboard_command(ctx))
            } else {
                None
            };
        if matches!(
            &editor_command,
            Some(EditorCommand::Commit(AfterEdit::Tab(_)))
        ) {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }

        let ribbon_overlay = self.show_workspace_chrome(ctx, ready, editable, editing);
        let formula_height_limit = (ctx.content_rect().height() * 0.42).max(FORMULA_BAR_MIN_HEIGHT);
        let formula_height = self
            .preferences
            .formula_height
            .clamp(FORMULA_BAR_MIN_HEIGHT, formula_height_limit);

        if self.preferences.formula_bar_visible || editing_in_bar {
            egui::TopBottomPanel::top("formula")
                .frame(band(CHROME, 2).inner_margin(egui::Margin::symmetric(8, 2)))
                .show(ctx, |ui| {
                    ui.spacing_mut().interact_size.y = 22.;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.;
                        let range = self.selection();
                        let address =
                            |row, column| format!("{}{row}", number_to_column(column).unwrap());
                        let top = address(range.top, range.left);
                        let name = if let Some(editor) = &self.cell_editor {
                            address(editor.origin.cell.0, editor.origin.cell.1)
                        } else if self.selection_areas.is_some() {
                            address(self.active.0, self.active.1)
                        } else if let Some(name) = self
                            .model
                            .as_ref()
                            .and_then(|book| go_to::selection_name(book, self.sheet, range))
                        {
                            name.to_owned()
                        } else if self.single_selection() {
                            address(self.active.0, self.active.1)
                        } else {
                            format!("{top}:{}", address(range.bottom, range.right))
                        };
                        let control = Vec2::new(22., 20.);
                        let name_box = egui::Frame::new()
                            .fill(Color32::WHITE)
                            .corner_radius(3.)
                            .stroke(Stroke::new(1_f32, CHROME_LINE))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.;
                                    let enabled = ready && !editing && self.go_to_dialog.is_none();
                                    self.show_address_box(ui, name, enabled);
                                    workspace_ui::flat_icon(
                                        ui,
                                        enabled,
                                        Icon::Down,
                                        "Intervalos nomeados",
                                        Vec2::new(18., 20.),
                                    )
                                })
                                .inner
                            });
                        self.show_name_menu(ui, &name_box.inner, name_box.response.rect);
                        let (cancel, button) = egui::Frame::new()
                            .fill(Color32::WHITE)
                            .corner_radius(3.)
                            .stroke(Stroke::new(1_f32, CHROME_LINE))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.;
                                    ui.spacing_mut().button_padding.y = 0.;
                                    let cancel = workspace_ui::flat_icon(
                                        ui,
                                        editable && editing && self.formula_names.is_none(),
                                        Icon::Cancel,
                                        "Cancelar · Esc",
                                        control,
                                    )
                                    .clicked();
                                    let apply = workspace_ui::flat_icon(
                                        ui,
                                        editable && self.formula_names.is_none(),
                                        Icon::Accept,
                                        "Aplicar · Enter",
                                        control,
                                    )
                                    .clicked();
                                    let insert = ui
                                        .add_enabled(
                                            editable && !editing,
                                            egui::Button::new(
                                                RichText::new("fx")
                                                    .size(15.)
                                                    .color(ACCENT)
                                                    .italics()
                                                    .strong(),
                                            )
                                            .min_size(Vec2::new(27., 20.))
                                            .frame_when_inactive(false),
                                        )
                                        .on_hover_text("Inserir função");
                                    self.show_insert_function_menu(ctx, &insert);
                                    (cancel, apply)
                                })
                                .inner
                            })
                            .inner;
                        let expanded = self.preferences.formula_expanded.then_some(formula_height);
                        let width =
                            (ui.available_width() - control.x - ui.spacing().item_spacing.x)
                                .max(32.);
                        let formula_id = egui::Id::new("formula_bar_input");
                        let origin = self
                            .cell_editor
                            .as_ref()
                            .map_or((self.sheet, self.active), |editor| {
                                (editor.origin.sheet, editor.origin.cell)
                            });
                        let field = ui
                            .push_id(origin, |ui| {
                                if editing_in_bar
                                    && self.pending_transition.is_none()
                                    && self.formula_names.is_none()
                                {
                                    self.cell_editor
                                        .as_mut()
                                        .unwrap()
                                        .draw_bar(ui, width, expanded)
                                } else if editable && !editing && self.formula_names.is_none() {
                                    cell_editor::formula_field(
                                        ui,
                                        formula_id,
                                        &mut self.input,
                                        width,
                                        expanded,
                                        false,
                                    )
                                } else {
                                    let mut text = self
                                        .cell_editor
                                        .as_ref()
                                        .map_or(self.input.as_str(), |editor| {
                                            editor.draft.as_str()
                                        });
                                    ui.add_enabled_ui(
                                        ready && !editing && self.formula_names.is_none(),
                                        |ui| {
                                            cell_editor::formula_field(
                                                ui, formula_id, &mut text, width, expanded, false,
                                            )
                                        },
                                    )
                                    .inner
                                }
                            })
                            .inner;
                        let (icon, label) = if self.preferences.formula_expanded {
                            (Icon::Up, "Recolher barra de fórmulas · Ctrl+Shift+U")
                        } else {
                            (Icon::Down, "Expandir barra de fórmulas · Ctrl+Shift+U")
                        };
                        if workspace_ui::flat_icon(ui, ready, icon, label, control).clicked() {
                            self.preferences.formula_expanded = !self.preferences.formula_expanded;
                            ctx.request_repaint();
                        }
                        let apply = !editing
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter));
                        if cancel {
                            editor_command = Some(EditorCommand::Cancel);
                        } else if apply || button {
                            if self.cell_editor.is_some() {
                                editor_command = Some(EditorCommand::Commit(AfterEdit::Stay));
                            } else {
                                self.edit_cell(self.input.clone());
                            }
                        } else if !editing && editable && field.changed() {
                            let draft = self.input.clone();
                            self.load_active();
                            let origin = EditorOrigin {
                                sheet: self.sheet,
                                cell: self.active,
                            };
                            self.cell_editor = Some(CellEditor::start_in_bar(
                                origin,
                                self.input.clone(),
                                draft,
                                ctx,
                                formula_id,
                                self.editor_selection(),
                            ));
                            self.status =
                                "Editando célula · Enter para confirmar · Esc para cancelar".into();
                            ctx.request_repaint();
                        }
                    });
                    if let Some(error) = self
                        .cell_editor
                        .as_ref()
                        .and_then(|editor| editor.error.as_deref())
                    {
                        ui.colored_label(Color32::DARK_RED, error);
                    }
                    if self.preferences.formula_expanded {
                        let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), 8.));
                        let handle = ui
                            .interact(rect, egui::Id::new("formula_bar_resize"), Sense::drag())
                            .on_hover_cursor(egui::CursorIcon::ResizeVertical)
                            .on_hover_text("Arraste para redimensionar a barra de fórmulas");
                        let center = rect.center();
                        let ink = if handle.hovered() || self.formula_drag.is_some() {
                            MUTED
                        } else {
                            Color32::from_gray(160)
                        };
                        ui.painter().hline(
                            center.x - 14. ..=center.x + 14.,
                            center.y,
                            Stroke::new(1_f32, ink),
                        );
                        let (press, pointer, down) = ctx.input(|input| {
                            (
                                primary_pointer_press(input),
                                input.pointer.interact_pos(),
                                input.pointer.primary_down(),
                            )
                        });
                        if let Some(press) = press.filter(|press| {
                            rect.intersect(ui.clip_rect()).contains(*press)
                                && ctx.layer_id_at(*press) == Some(ui.layer_id())
                        }) {
                            self.formula_drag = Some((press.y, formula_height));
                        }
                        if let Some((origin, initial_height)) = self.formula_drag
                            && let Some(pointer) = pointer
                        {
                            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            self.preferences.formula_height = (initial_height + pointer.y - origin)
                                .clamp(FORMULA_BAR_MIN_HEIGHT, formula_height_limit);
                            ctx.request_repaint();
                        }
                        if !down {
                            self.formula_drag = None;
                        }
                    } else {
                        self.formula_drag = None;
                    }
                });
        } else {
            self.formula_drag = None;
        }

        if picking_print_titles && self.pending_transition.is_none() {
            let selection = self.selection();
            self.print_titles
                .as_mut()
                .unwrap()
                .show_picker(ctx, selection);
        }
        let editing = self.cell_editor.is_some();
        let pointing = self.pending_transition.is_none()
            && self.formula_names.is_none()
            && self
                .cell_editor
                .as_ref()
                .is_some_and(|editor| editor.can_point(ctx));
        let editing_in_bar = self.formula_editor_in_bar();

        egui::TopBottomPanel::bottom("status")
            .frame(band(PAPER, 0))
            .show(ctx, |ui| {
                let (zoom, grid_lines) = self.sheet_view();
                let mut requested_zoom = None;
                let mut requested_view = None;
                let page_break_view = self.page_break_view_enabled();
                let range = self
                    .selection_areas
                    .as_ref()
                    .map_or_else(|| self.selection(), |areas| areas.bounds());
                let (metrics, pending) = self.selection_metrics(ctx, range);
                let busy_status = self.busy_started.map(|started| {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    let seconds = started.elapsed().as_secs();
                    if let Some(progress) = &self.text_file_progress {
                        let percent = progress.load(std::sync::atomic::Ordering::Relaxed);
                        format!("{} {percent}% · {seconds} s", self.busy)
                    } else if seconds > 0 {
                        format!("{} · {seconds} s", self.busy)
                    } else {
                        self.busy.to_owned()
                    }
                });
                let calculation_status = self
                    .model
                    .as_ref()
                    .filter(|book| book.calculation_pending())
                    .map(|_| format!("{} · Cálculo pendente", self.status));
                let status = if let Some(status) = &busy_status {
                    status
                } else if pointing
                    && self
                        .cell_editor
                        .as_ref()
                        .is_some_and(|editor| editor.error.is_none())
                {
                    "Selecione células para a fórmula · F2 para editar o texto"
                } else {
                    calculation_status.as_deref().unwrap_or(&self.status)
                };
                let dimensions = if self.selection_areas.is_some() {
                    (1, 1)
                } else {
                    (range.bottom - range.top + 1, range.right - range.left + 1)
                };
                selection_summary::show(
                    ui,
                    status,
                    &metrics,
                    pending,
                    &mut self.preferences.status_metrics,
                    dimensions,
                    |ui| {
                        requested_view =
                            workspace_ui::status_sheet_view(ui, page_break_view, ready && !editing);
                        requested_zoom =
                            workspace_ui::status_zoom_controls(ui, zoom, editable && !editing);
                    },
                );
                if let Some(enabled) = requested_view {
                    self.set_page_break_view(enabled);
                }
                match requested_zoom {
                    Some(workspace_ui::ZoomAction::Level(zoom)) => {
                        self.change_sheet_view(zoom, grid_lines)
                    }
                    Some(workspace_ui::ZoomAction::Dialog) => self.open_zoom_dialog(),
                    None => {}
                }
            });
        egui::TopBottomPanel::bottom("tabs")
            .frame(band(CHROME, 2).inner_margin(egui::Margin {
                left: 7,
                right: 16,
                top: 2,
                bottom: 3,
            }))
            .show(ctx, |ui| {
                if self.model.is_some() {
                    let capture = busy_view::Capture::begin(ui);
                    ui.add_enabled_ui(!picking_print_titles, |ui| {
                        self.show_sheet_tabs(ui, ctx, editable, editing, pointing);
                    });
                    capture.finish(ui, &mut self.last_tabs);
                } else {
                    self.last_tabs.paint(ui, true);
                }
            });

        self.show_watch_panel(ctx, true);
        let picker_header = self.picker.as_ref().and_then(|pane| pane.header);
        let mut filter_menu_anchor = None;
        let mut validation_anchor = None;
        let mut validation_prompt_anchor = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::WHITE))
            .show(ctx, |ui| {
                if let Some(saving) = &self.saving_workbook {
                    let progress = *saving
                        .progress
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    workspace_ui::show_workbook_saving(
                        ui,
                        &saving.filename,
                        progress,
                        saving.started.elapsed().as_secs(),
                    );
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    return;
                }
                let Some(model) = &self.model else {
                    if !self.last_grid.paint(ui, false) {
                        ui.centered_and_justified(|ui| ui.label(self.busy));
                    }
                    return;
                };
                if let Some(error) =
                    self.page_break_view
                        .prepare(model, self.sheet, self.history.current)
                {
                    self.status = error;
                }
                let capture = busy_view::Capture::begin(ui);
                let mut clicked = None;
                let mut table_filter = None;
                let mut outline_command = None;
                let mut copy_visible_from_menu = None;
                let mut delete_from_menu = None;
                let mut check_error_from_menu = None;
                let mut filter_from_menu = None;
                let mut header_command = None;
                let mut drag_start = None;
                let mut drag_end = None;
                let mut reference_click = None;
                let mut reference_start = None;
                let mut editor_bounds = None;
                let mut header_resize = None;
                let mut fit_column = None;
                let mut fit_row = None;
                let outside_ribbon = |position: &egui::Pos2| {
                    ribbon_overlay.is_none_or(|overlay| !overlay.contains(*position))
                };
                let raw_press = ctx.input(primary_pointer_press);
                let (pointer, down, released, was_click, extend, mouse_press) = ctx.input(|i| {
                    (
                        i.pointer.interact_pos().filter(outside_ribbon),
                        i.pointer.primary_down(),
                        i.pointer.primary_released(),
                        i.pointer.primary_clicked(),
                        i.modifiers.shift,
                        raw_press.filter(outside_ribbon),
                    )
                });
                let range = self.selection();
                let has_validation_list = editable
                    && !editing
                    && model.has_list_choices(self.sheet, self.active.0, self.active.1);
                let worksheet = &model.workbook.worksheets[self.sheet as usize];
                let invalid_cells = self
                    .validation_circles
                    .get(&worksheet.sheet_id)
                    .filter(|audit| audit.revision == Some(self.history.current))
                    .map(|audit| &audit.cells);
                let table_outlines = model.table_outlines(self.sheet);
                let auto_filter = model.range_auto_filter(self.sheet);
                let zoom = f32::from(model.sheet_zoom(self.sheet)) / f32::from(book::DEFAULT_ZOOM);
                let show_formulas = model.sheet_shows_formulas(self.sheet);
                let column_scale = grid_style::formula_column_scale(show_formulas);
                let headings = model.sheet_headings(self.sheet);
                let header_size = grid_heading_size(zoom, headings);
                let row_outline = workspace_ui::OutlineGutter::new(
                    &worksheet.outline,
                    book::OutlineAxis::Rows,
                    headings,
                );
                let column_outline = workspace_ui::OutlineGutter::new(
                    &worksheet.outline,
                    book::OutlineAxis::Columns,
                    headings,
                );
                let row_header_width = header_size.x + row_outline.size();
                let (frozen_rows, frozen_columns) = self.frozen_panes();
                let grid_origin = ui.cursor().min;
                let available_width = (ui.available_width() - row_header_width - 10.).max(30.);
                let mut used_width = 0.;
                let mut frozen_width = 0.;
                self.first_col = self.first_col.max(frozen_columns + 1);
                let column_width = |col| grid_column_width(worksheet, col, column_scale) * zoom;
                if let Some(target) = self
                    .restore_column
                    .take()
                    .filter(|&col| col > frozen_columns)
                {
                    let frozen_space: f32 = (1..=frozen_columns).map(column_width).sum();
                    let space = available_width - frozen_space;
                    let mut width = column_width(target);
                    let mut first = target;
                    for col in (self.first_col..target).rev() {
                        width += column_width(col);
                        if width > space {
                            break;
                        }
                        first = col;
                    }
                    self.first_col = first;
                }
                let mut columns = Vec::new();
                for col in (1..=frozen_columns).chain(self.first_col..=16_384) {
                    let width = column_width(col);
                    if width <= 0. {
                        continue;
                    }
                    let style = worksheet
                        .cols
                        .iter()
                        .find(|item| (item.min..=item.max).contains(&col))
                        .and_then(|item| item.style)
                        .unwrap_or_default();
                    columns.push((col, width, style));
                    used_width += width;
                    if col <= frozen_columns {
                        frozen_width = used_width;
                    }
                    if used_width >= available_width {
                        break;
                    }
                }
                self.last_drawn_column = columns.last().map_or(self.first_col, |column| column.0);
                self.last_drawn_frozen_column = columns
                    .iter()
                    .rfind(|column| column.0 <= frozen_columns)
                    .map_or(0, |column| column.0);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let mut column_bounds = Vec::with_capacity(columns.len());
                if headings {
                    let column_header_height = header_size.y;
                    if column_outline.size() > 0. {
                        ui.horizontal(|ui| {
                            let (corner, _) = ui.allocate_exact_size(
                                Vec2::new(row_header_width, column_outline.size()),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(corner, 0., HEADER);
                            for &(col, width, _) in &columns {
                                if let Some(group) =
                                    column_outline.show(ui, col, width, editable && !editing)
                                {
                                    outline_command = Some((book::OutlineAxis::Columns, group));
                                }
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        draw_header(
                            ui,
                            row_header_width,
                            column_header_height,
                            "",
                            false,
                            false,
                            zoom,
                        );
                        for &(col, width, _) in &columns {
                            let header = draw_header(
                                ui,
                                width,
                                column_header_height,
                                &number_to_column(col).unwrap(),
                                self.selection_areas.as_ref().map_or_else(
                                    || (range.left..=range.right).contains(&col),
                                    |areas| areas.has_column(col),
                                ),
                                false,
                                zoom,
                            );
                            column_bounds.push((col, header.rect.x_range()));
                            if editable && !editing {
                                let (drag, fit) = workspace_ui::HeaderResize::interact(
                                    ui,
                                    header.rect,
                                    Dimension::Column(col),
                                    zoom * column_scale,
                                    mouse_press,
                                );
                                header_resize = drag.or(header_resize);
                                if fit {
                                    fit_column = Some(col);
                                }
                            }
                            if header.clicked() {
                                clicked = Some((self.active.0, col, false));
                            }
                            if editable && !editing {
                                header_command = workspace_ui::header_menu(
                                    &header,
                                    worksheet.sheet_id,
                                    Dimension::Column(col),
                                    range,
                                    |_, _| false,
                                    |first, last| model.columns_to_reveal(self.sheet, first, last),
                                )
                                .or(header_command.take());
                            }
                        }
                    });
                } else {
                    let mut left = grid_origin.x;
                    for &(col, width, _) in &columns {
                        let right = left + width;
                        column_bounds.push((col, egui::Rangef::new(left, right)));
                        left = right;
                    }
                }
                let total = self.visible_row_count();
                let frozen_count = self.row_index(frozen_rows + 1).min(total);
                let frozen_height = self.row_heights.top(frozen_count, ROW) * zoom;
                let mut area = ScrollArea::vertical()
                    .id_salt(("rows", self.sheet, self.filter.is_some()))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .auto_shrink([false; 2]);
                ui.spacing_mut().scroll = egui::style::ScrollStyle {
                    bar_width: 9.,
                    handle_min_length: 88.,
                    foreground_color: false,
                    ..egui::style::ScrollStyle::solid()
                };
                ui.visuals_mut().widgets.inactive.bg_fill = SCROLL_THUMB;
                if editing {
                    area = area.scroll_source(egui::scroll_area::ScrollSource::NONE);
                }
                if let Some(pos) = self.scroll.take() {
                    area = area.vertical_scroll_offset((pos * zoom - frozen_height).max(0.));
                }
                let sheet = self.sheet;
                let draw_audit = self.formula_audit.visible_at(self.history.current) && !editing;
                let breaks = model.page_breaks(sheet);
                let show_manual_breaks = !model.print_fits_to_pages(sheet);
                let page_break_view = self.page_break_view.active(sheet);
                let draw_breaks = page_break_view || !breaks.0.is_empty() || !breaks.1.is_empty();
                let mut visible_rows = Vec::new();
                let formula_reference = self
                    .cell_editor
                    .as_ref()
                    .and_then(CellEditor::highlighted_reference)
                    .filter(|reference| reference.sheet == sheet)
                    .map(SelectedReference::range);
                let mut styles = HashMap::new();
                let has_conditional_formats = !worksheet.conditional_formatting.is_empty();
                let selection_rows = self.row_index(range.top)..self.row_index(range.bottom + 1);
                let mut drawn_rows = 0..0;
                let mut active_corner = None;
                let mut range_corner = None;
                let mut cell_pressed = false;
                let mut cell_clicked = false;
                let track_mascot = !editing && !picking_print_titles;
                let mut inline = self.cell_editor.take();
                let mut editor_cell = None;
                let visible_merges = |rows, top| {
                    VisibleMerges::new(
                        &worksheet.merged_cells,
                        &column_bounds,
                        rows,
                        (frozen_count, frozen_columns),
                        |row| self.row_index(row),
                        |index| top + self.row_heights.top(index, ROW) * zoom,
                    )
                };
                let mut render_row = |ui: &mut egui::Ui, index: usize, merges: &VisibleMerges| {
                    let row = self.row_at(index);
                    let height = self.row_heights.height(index, ROW) * zoom;
                    if draw_audit || draw_breaks {
                        let top = ui.cursor().min.y;
                        let visible = egui::Rangef::new(
                            top.max(ui.clip_rect().top()),
                            (top + height).min(ui.clip_rect().bottom()),
                        );
                        if visible.min < visible.max {
                            visible_rows.push((row, visible));
                        }
                    }
                    let inherited = self.row_styles.get(&row).copied();
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if headings {
                                if row_outline.size() > 0.
                                    && let Some(group) =
                                        row_outline.show(ui, row, height, editable && !editing)
                                {
                                    outline_command = Some((book::OutlineAxis::Rows, group));
                                }
                                let row_header = draw_header(
                                    ui,
                                    header_size.x,
                                    height,
                                    &row.to_string(),
                                    self.selection_areas.as_ref().map_or_else(
                                        || (range.top..=range.bottom).contains(&row),
                                        |areas| areas.has_row(row),
                                    ),
                                    true,
                                    zoom,
                                );
                                if editable && !editing {
                                    let (drag, fit) = workspace_ui::HeaderResize::interact(
                                        ui,
                                        row_header.rect,
                                        Dimension::Row(row),
                                        zoom,
                                        mouse_press,
                                    );
                                    header_resize = drag.or(header_resize);
                                    if fit {
                                        fit_row = Some(row);
                                    }
                                }
                                if row_header.clicked()
                                    && self.header_resize.is_none()
                                    && header_resize.is_none()
                                {
                                    clicked = Some((row, self.active.1, false));
                                }
                                if editable && !editing {
                                    header_command = workspace_ui::header_menu(
                                        &row_header,
                                        worksheet.sheet_id,
                                        Dimension::Row(row),
                                        range,
                                        |first, last| {
                                            model.range_filter_contains_rows(sheet, first, last)
                                        },
                                        |first, last| self.rows_to_reveal(first, last),
                                    )
                                    .or(header_command.take());
                                }
                            }
                            for &(col, width, column_style) in &columns {
                                let fragment = merges.at(index, col);
                                let merge = fragment.map(|(part, _)| part.merge);
                                let anchor =
                                    merge.map_or((row, col), |merge| (merge.row, merge.column));
                                let table = table_outlines.iter().find(|table| {
                                    (table.area.top..=table.area.bottom).contains(&row)
                                        && (table.area.left..=table.area.right).contains(&col)
                                });
                                let header = table
                                    .is_some_and(|table| table.header && table.area.top == row);
                                let range_filter_header = auto_filter.is_some_and(|area| {
                                    area.top == row && (area.left..=area.right).contains(&col)
                                });
                                let show_arrow = (range_filter_header
                                    || header && table.is_some_and(|table| table.filter))
                                    && width >= 30.
                                    && height >= 16.;
                                let table_fill = if header {
                                    Some(TABLE_HEADER)
                                } else if table.is_some_and(|table| {
                                    table.striped && (row - table.area.top) % 2 == 1
                                }) {
                                    Some(TABLE_STRIPE)
                                } else {
                                    None
                                };
                                let in_selection = self.selection_areas.as_ref().map_or_else(
                                    || {
                                        (range.top..=range.bottom).contains(&row)
                                            && (range.left..=range.right).contains(&col)
                                    },
                                    |areas| {
                                        areas.contains(anchor.0, anchor.1)
                                            || areas.contains(row, col)
                                    },
                                );
                                let (slot, response) = ui.allocate_exact_size(
                                    Vec2::new(width, height),
                                    Sense::click_and_drag(),
                                );
                                if track_mascot {
                                    let clip = ui.clip_rect();
                                    if (row, col) == self.active {
                                        let top_clip = egui::Rect::from_min_max(
                                            clip.min - Vec2::new(0., 8.),
                                            clip.max,
                                        );
                                        // The mascot may overlap the edge above the cell, but
                                        // its corner must belong to the visible pane.
                                        if clip.expand(0.5).contains(slot.left_top()) {
                                            active_corner = Some(mascot::Corner {
                                                point: slot.left_top(),
                                                clip: top_clip,
                                            });
                                        }
                                    }
                                    if col == range.right && index + 1 == selection_rows.end {
                                        range_corner = Some(mascot::Corner {
                                            point: slot.right_bottom(),
                                            clip,
                                        });
                                    }
                                }
                                cell_pressed |= mouse_press.is_some_and(|p| {
                                    slot.contains(p)
                                        && ui.clip_rect().contains(p)
                                        && ctx.layer_id_at(p) == Some(ui.layer_id())
                                });
                                let mut formula_error = false;
                                if fragment.is_none_or(|(_, first)| first) {
                                    let rect = fragment.map_or(slot, |(part, _)| part.rect);
                                    let (value_row, value_col) = anchor;
                                    let cell = worksheet.cell(value_row, value_col);
                                    let mut kind = CellKind::of(cell.as_deref());
                                    let (row_style, column_style) = if anchor == (row, col) {
                                        (inherited, column_style)
                                    } else {
                                        (
                                            self.row_styles.get(&value_row).copied(),
                                            worksheet
                                                .cols
                                                .iter()
                                                .find(|item| {
                                                    (item.min..=item.max).contains(&value_col)
                                                })
                                                .and_then(|item| item.style)
                                                .unwrap_or_default(),
                                        )
                                    };
                                    let style_index = cell
                                        .as_deref()
                                        .map(|cell| cell.get_style())
                                        .or(row_style)
                                        .unwrap_or(column_style);
                                    let conditional = has_conditional_formats
                                        .then(|| {
                                            model
                                                .get_conditional_style_for_cell(
                                                    sheet, value_row, value_col,
                                                )
                                                .ok()
                                                .flatten()
                                        })
                                        .flatten();
                                    let appearance = conditional.as_ref().map(|format| {
                                        CellAppearance::from_style(
                                            &format.style,
                                            &model.workbook.theme,
                                            INK,
                                        )
                                    });
                                    let style = appearance.as_ref().unwrap_or_else(|| {
                                        styles.entry(style_index).or_insert_with(|| {
                                            CellAppearance::from_index(
                                                &model.workbook,
                                                style_index,
                                                INK,
                                            )
                                        })
                                    });
                                    let show_value =
                                        fragment.is_none_or(|(part, _)| part.show_value);
                                    formula_error = show_value
                                        && cell
                                            .as_deref()
                                            .and_then(book::evaluated_formula_error)
                                            .is_some()
                                        && !model
                                            .formula_error_is_ignored(sheet, value_row, value_col);
                                    let formula = (show_formulas
                                        && show_value
                                        && cell.as_deref().is_some_and(|cell| cell.has_formula()))
                                    .then(|| model.shown_formula(sheet, value_row, value_col))
                                    .flatten();
                                    let shows_formula = formula.is_some();
                                    let value = formula.unwrap_or_else(|| {
                                        cell.as_deref().filter(|_| show_value).map_or_else(
                                            String::new,
                                            |cell| {
                                                grid_style::formatted_cell_text(
                                                    model,
                                                    sheet,
                                                    value_row,
                                                    value_col,
                                                    cell,
                                                    kind,
                                                    conditional.as_ref(),
                                                )
                                            },
                                        )
                                    });
                                    if shows_formula {
                                        kind = CellKind::Text;
                                    }
                                    let is_active = self.active == anchor;
                                    let filter_inset =
                                        if show_arrow { FILTER_ARROW_SPACE } else { 0. };
                                    let mut validation_inset = 0.;
                                    if is_active
                                        && has_validation_list
                                        && (validation_anchor.is_none() || show_value)
                                    {
                                        let cell = rect.intersect(ui.clip_rect());
                                        if cell.width() >= 4. && cell.height() >= 4. {
                                            let anchor = ChoiceAnchor {
                                                cell,
                                                clip: ui.clip_rect(),
                                                layer: ui.layer_id(),
                                                right_inset: filter_inset,
                                            };
                                            validation_inset = anchor.text_inset();
                                            validation_anchor = Some(anchor);
                                        }
                                    }
                                    let edges = if let Some(areas) = &self.selection_areas {
                                        let (top, left, bottom, right) = merge
                                            .map_or((row, col, row, col), |m| {
                                                (m.row, m.column, m.last_row(), m.last_column())
                                            });
                                        [
                                            !areas.contains(row, left - 1),
                                            !areas.contains(top - 1, col),
                                            !areas.contains(row, right + 1),
                                            !areas.contains(bottom + 1, col),
                                        ]
                                    } else {
                                        merge.map_or(
                                            [
                                                col == range.left,
                                                index == selection_rows.start,
                                                col == range.right,
                                                index + 1 == selection_rows.end,
                                            ],
                                            |merge| {
                                                [
                                                    merge.column == range.left,
                                                    merge.row == range.top,
                                                    merge.last_column() == range.right,
                                                    merge.last_row() == range.bottom,
                                                ]
                                            },
                                        )
                                    };
                                    GridCell {
                                        zoom,
                                        value,
                                        kind,
                                        style,
                                        conditional: conditional
                                            .as_ref()
                                            .filter(|_| show_value && !shows_formula)
                                            .map(|style| (style, &model.workbook.theme)),
                                        in_selection,
                                        selection_edges: edges,
                                        active: is_active,
                                        grid_lines: worksheet.show_grid_lines,
                                        table_fill,
                                        trailing_space: filter_inset + validation_inset,
                                    }
                                    .paint(ui, rect, LINE, ACCENT);
                                    if formula_error {
                                        formula_errors_ui::mark(ui, rect, zoom);
                                    }
                                    if show_value
                                        && invalid_cells.is_some_and(|cells| {
                                            cells.contains(&(value_row, value_col))
                                        })
                                    {
                                        validation_ui::draw_invalid_circle(ui, rect, zoom);
                                    }
                                    if is_active && show_value && ui.is_rect_visible(rect) {
                                        validation_prompt_anchor =
                                            Some((sheet, anchor, rect.intersect(ui.clip_rect())));
                                    }
                                    if is_active
                                        && editing
                                        && !editing_in_bar
                                        && (editor_cell.is_none() || show_value)
                                        && ui.is_rect_visible(rect)
                                    {
                                        editor_cell = Some((rect, ui.clip_rect()));
                                    }
                                    if let Some(picked) = formula_reference {
                                        draw_formula_reference(
                                            ui, rect, picked, value_row, value_col,
                                        );
                                    }
                                }
                                let mut arrow_clicked = false;
                                if show_arrow && ui.is_rect_visible(response.rect) {
                                    let rect = egui::Rect::from_center_size(
                                        egui::pos2(
                                            response.rect.right() - 10.,
                                            response.rect.center().y,
                                        ),
                                        Vec2::splat(17.),
                                    );
                                    if picker_header == Some((row, col))
                                        && ui.clip_rect().contains(rect.center())
                                    {
                                        filter_menu_anchor = Some((rect, ui.layer_id()));
                                    }
                                    let arrow = ui.interact(
                                        rect,
                                        ui.id().with(("table_filter", row, col)),
                                        Sense::click(),
                                    );
                                    arrow_clicked = arrow.clicked() && editable && !editing;
                                    let filtered =
                                        model.filter_target(sheet, row, col).is_ok_and(|target| {
                                            model.has_filter_criterion(&target).unwrap_or(false)
                                        });
                                    let hovered = arrow.hovered() && editable && !editing;
                                    let arrow = arrow.on_hover_text(if filtered {
                                        "Editar filtro ativo"
                                    } else {
                                        "Filtrar esta coluna"
                                    });
                                    arrow.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            editable && !editing,
                                            "Filtrar coluna",
                                        )
                                    });
                                    let painter = ui.painter_at(response.rect);
                                    if hovered || picker_header == Some((row, col)) {
                                        painter.rect_filled(rect, 4., ACCENT_BG);
                                    }
                                    workspace_ui::paint_icon(
                                        &painter,
                                        rect.center(),
                                        if filtered { Icon::Filter } else { Icon::Down },
                                        ACCENT,
                                    );
                                    if arrow_clicked {
                                        table_filter = Some((row, col));
                                    }
                                }
                                if !arrow_clicked && response.clicked() {
                                    cell_clicked = true;
                                    clicked = Some((row, col, response.double_clicked()));
                                    reference_click = Some(anchor);
                                }
                                if editable && !editing {
                                    response.context_menu(|ui| {
                                        if formula_error
                                            && ui.button("Verificar erro de fórmula").clicked()
                                        {
                                            check_error_from_menu = Some(anchor);
                                            ui.close();
                                        }
                                        let can_copy =
                                            in_selection || self.selection_areas.is_none();
                                        if ui
                                            .add_enabled_ui(
                                                can_copy,
                                                workspace_ui::copy_visible_menu_item,
                                            )
                                            .inner
                                            .clicked()
                                        {
                                            copy_visible_from_menu = Some(if in_selection {
                                                range
                                            } else {
                                                let end = merge.map_or(anchor, |merge| {
                                                    (merge.last_row(), merge.last_column())
                                                });
                                                GridRange::between(anchor, end)
                                            });
                                            ui.close();
                                        }
                                        ui.separator();
                                        if workspace_ui::filter_menu_item(
                                            ui,
                                            model.can_filter_by_cell(sheet, anchor.0, anchor.1),
                                        )
                                        .clicked()
                                        {
                                            filter_from_menu = Some(anchor);
                                            ui.close();
                                        }
                                        let anchor =
                                            if in_selection { self.active } else { anchor };
                                        let enabled =
                                            model.filter_at(sheet, anchor.0, anchor.1).is_some_and(
                                                |filter| self.filter_visible_count(&filter) > 0,
                                            );
                                        if workspace_ui::delete_menu_item(ui, enabled).clicked() {
                                            delete_from_menu = Some(anchor);
                                            ui.close();
                                        }
                                    });
                                }
                                if !editing && response.drag_started() {
                                    drag_start = Some((row, col));
                                }
                                if pointing
                                    && mouse_press.is_some_and(|p| {
                                        response.rect.contains(p) && ui.clip_rect().contains(p)
                                    })
                                {
                                    reference_start = Some(anchor);
                                }
                                if ((!editing && down) || (pointing && (down || released)))
                                    && pointer.is_some_and(|p| {
                                        response.rect.contains(p) && ui.clip_rect().contains(p)
                                    })
                                {
                                    drag_end = Some(if pointing { anchor } else { (row, col) });
                                }
                            }
                        },
                    );
                };
                let fixed_height = frozen_height.min((ui.available_height() - ROW * zoom).max(0.));
                let mut fixed_drawn = 0;
                if fixed_height > 0. {
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), fixed_height),
                        Sense::hover(),
                    );
                    let mut fixed =
                        ui.new_child(egui::UiBuilder::new().id_salt("frozen_rows").max_rect(rect));
                    fixed.set_clip_rect(ui.clip_rect().intersect(rect));
                    fixed_drawn =
                        (self
                            .row_heights
                            .index_at(fixed_height / zoom, frozen_count, ROW)
                            + 1)
                        .min(frozen_count);
                    let merges = visible_merges(0..fixed_drawn, fixed.cursor().min.y);
                    for index in 0..fixed_drawn {
                        render_row(&mut fixed, index, &merges);
                    }
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 0.75,
                        Stroke::new(1.5_f32, ACCENT),
                    );
                }
                let body = area
                    .max_height(ui.available_height().max(30.))
                    .show_viewport(ui, |ui, viewport| {
                        ui.set_height(self.row_heights.top(total, ROW) * zoom - frozen_height);
                        let first_visible = self
                            .row_heights
                            .index_at((frozen_height + viewport.top()) / zoom, total, ROW)
                            .max(frozen_count);
                        let last_visible = (self.row_heights.index_at(
                            (frozen_height + viewport.bottom()) / zoom,
                            total,
                            ROW,
                        ) + 1)
                            .min(total);
                        drawn_rows = first_visible..last_visible;
                        let first = first_visible.saturating_sub(1).max(frozen_count);
                        let last = (last_visible + 1).min(total);
                        let top = ui.max_rect().top() - frozen_height;
                        let drawing = egui::Rect::from_x_y_ranges(
                            ui.max_rect().x_range(),
                            top + self.row_heights.top(first, ROW) * zoom
                                ..=top + self.row_heights.top(last, ROW) * zoom,
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(drawing), |ui| {
                            ui.skip_ahead_auto_ids(first);
                            let merges = visible_merges(first..last, top);
                            for index in first..last {
                                render_row(ui, index, &merges);
                            }
                        });
                    });
                if frozen_width > 0. {
                    ui.painter().vline(
                        grid_origin.x + row_header_width + frozen_width,
                        grid_origin.y..=body.inner_rect.bottom(),
                        Stroke::new(1.5_f32, ACCENT),
                    );
                }
                let mut page_drag = (false, None);
                if draw_audit || draw_breaks {
                    let clip = egui::Rect::from_min_max(
                        grid_origin
                            + Vec2::new(row_header_width, header_size.y + column_outline.size()),
                        body.inner_rect.right_bottom(),
                    );
                    if page_break_view {
                        page_drag = self.page_break_view.paint(
                            ui,
                            clip,
                            &visible_rows,
                            &column_bounds,
                            page_break_ui::Pointer {
                                position: pointer,
                                press: mouse_press
                                    .filter(|&p| ctx.layer_id_at(p) == Some(ui.layer_id())),
                                down,
                                released,
                                can_edit: editable && !editing,
                            },
                        );
                    } else if draw_breaks {
                        page_break_ui::draw(
                            ui,
                            clip,
                            breaks,
                            show_manual_breaks,
                            &visible_rows,
                            &column_bounds,
                        );
                    }
                    if draw_audit {
                        self.formula_audit
                            .draw(ui, sheet, clip, &visible_rows, &column_bounds);
                    }
                }
                if let Some(drag) = header_resize {
                    self.header_resize = Some(drag);
                }
                let mut resize = None;
                if let Some(drag) = self.header_resize
                    && let Some(pointer) = pointer
                {
                    let pixels = drag.preview(
                        ui,
                        egui::Rect::from_min_max(grid_origin, body.inner_rect.right_bottom()),
                        pointer,
                    );
                    if released && !was_click && editable && !editing && drag.changed(pixels) {
                        resize = Some((drag.dimension, pixels));
                    }
                }
                if !down || !editable || editing {
                    self.header_resize = None;
                }
                if let Some((cell, clip)) = editor_cell
                    && self.pending_transition.is_none()
                    && self.formula_names.is_none()
                    && let Some(editor) = &mut inline
                {
                    let mut overlay =
                        ui.new_child(egui::UiBuilder::new().id_salt("grid_editor").max_rect(clip));
                    overlay.set_clip_rect(clip);
                    editor_bounds = Some(editor.draw(&mut overlay, cell, INK, zoom));
                }
                self.cell_editor = inline;
                self.drawn_rows = drawn_rows;
                self.drawn_frozen_rows = fixed_drawn;
                self.grid_viewport = GridViewport {
                    row_start: (body.state.offset.y + frozen_height) / zoom,
                    height: body.inner_rect.height() / zoom,
                    width: (available_width - frozen_width).max(0.) / zoom,
                    size: Vec2::new(
                        available_width + row_header_width,
                        body.inner_rect.bottom() - grid_origin.y,
                    ),
                };
                let mut validation_arrow_clicked = false;
                capture.finish(ui, &mut self.last_grid);
                if raw_press.is_some() {
                    self.grid_focused = cell_pressed;
                }
                if cell_clicked && !validation_arrow_clicked {
                    self.grid_focused = true;
                }
                let pinching = down && self.dragging_selection;
                if track_mascot
                    && self.grid_focused
                    && self.selection_areas.is_none()
                    && ctx.input(|input| input.focused)
                    && !ctx.wants_keyboard_input()
                    && !egui::Popup::is_any_open(ctx)
                {
                    let lower_right = pinching || !self.single_selection();
                    if let Some(corner) = if lower_right {
                        range_corner
                    } else {
                        active_corner
                    } {
                        corner.paint(ui.painter(), lower_right, pinching);
                    }
                }
                self.last_grid_zoom = model.sheet_zoom(sheet);
                if let Some(anchor) = validation_anchor {
                    let response = anchor.arrow(ui, self.validation_choices.is_some());
                    validation_arrow_clicked = response.clicked();
                    if response.is_pointer_button_down_on() || validation_arrow_clicked {
                        clicked = None;
                        drag_start = None;
                        drag_end = None;
                    }
                }
                if !down {
                    self.dragging_selection = false;
                }
                if page_drag.0 {
                    self.dragging_selection = false;
                    if let Some(action) = page_drag.1 {
                        self.move_page_break(action);
                        ctx.request_repaint();
                    }
                } else if let Some(command) = editor_command.take() {
                    self.finish_cell_editor(ctx, command);
                } else if editing {
                    if self.formula_names.is_some() {
                        return;
                    }
                    if pointing {
                        if let Some(cell) = reference_start
                            && mouse_press
                                .is_some_and(|p| editor_bounds.is_none_or(|rect| !rect.contains(p)))
                        {
                            let anchor = self
                                .cell_editor
                                .as_ref()
                                .and_then(CellEditor::selected_reference)
                                .filter(|reference| extend && reference.sheet == self.sheet)
                                .map_or(cell, |reference| reference.anchor);
                            if self.point_to_range(ctx, anchor, cell) {
                                self.cell_editor.as_mut().unwrap().dragging_reference = true;
                            }
                        }
                        let editor = self.cell_editor.as_ref().unwrap();
                        if editor.dragging_reference {
                            if let (Some(reference), Some(end)) =
                                (editor.selected_reference(), drag_end)
                                && reference.sheet == self.sheet
                                && reference.end != end
                            {
                                self.point_to_range(ctx, reference.anchor, end);
                            }
                            if !down {
                                self.cell_editor.as_mut().unwrap().dragging_reference = false;
                            }
                        } else if let Some(cell) = reference_click {
                            let anchor = self
                                .cell_editor
                                .as_ref()
                                .and_then(CellEditor::selected_reference)
                                .filter(|reference| extend && reference.sheet == self.sheet)
                                .map_or(cell, |reference| reference.anchor);
                            self.point_to_range(ctx, anchor, cell);
                        }
                    } else if let Some((row, col, _)) = clicked
                        && self.active != self.merge_anchor((row, col))
                        && self.pending_transition.is_none()
                    {
                        let after = if self.cell_editor.as_ref().unwrap().origin.sheet == self.sheet
                        {
                            AfterEdit::Select((row, col), extend)
                        } else {
                            AfterEdit::Stay
                        };
                        self.finish_cell_editor(ctx, EditorCommand::Commit(after));
                    }
                } else if let Some((axis, group)) = outline_command {
                    self.change_outline(ctx, axis, book::OutlineAction::Toggle(group));
                } else if validation_arrow_clicked {
                    if self.validation_choices.take().is_none() {
                        self.open_validation_choices();
                    }
                } else if let Some((dimension, pixels)) = resize {
                    self.resize_dimension(dimension, pixels);
                } else if let Some(row) = fit_row {
                    self.fit_row_selection(ctx, Some(row));
                } else if let Some(column) = fit_column {
                    self.fit_column(ctx, column);
                } else if let Some(anchor) = check_error_from_menu {
                    self.select_cell(anchor, false);
                    self.load_active();
                    self.start_formula_check(ctx, self.sheet);
                } else if let Some(range) = copy_visible_from_menu {
                    self.copy_cells(ctx, range, true);
                } else if let Some((row, column)) = filter_from_menu {
                    self.filter_by_cell(ctx, row, column);
                } else if let Some(anchor) = delete_from_menu {
                    if anchor != self.active {
                        self.select_cell(anchor, false);
                        self.load_active();
                    }
                    self.open_delete_dialog();
                } else if let Some(command) = header_command {
                    match command {
                        HeaderCommand::Edit(axis, first, last, action) => {
                            self.edit_structure(ctx, axis, first, last, action);
                        }
                        HeaderCommand::Dimension(dimension, last) => {
                            self.open_dimension_dialog(dimension, last);
                        }
                        HeaderCommand::FitColumn(col) => self.fit_column(ctx, col),
                        HeaderCommand::FitRows(row) => self.fit_row_selection(ctx, Some(row)),
                        HeaderCommand::Visibility(StructureAxis::Columns, first, last, hidden) => {
                            self.edit_column_visibility(first, last, hidden);
                        }
                        HeaderCommand::Visibility(StructureAxis::Rows, first, last, hidden) => {
                            self.edit_row_visibility(ctx, first, last, hidden);
                        }
                    }
                } else if let Some((row, col)) = table_filter {
                    self.select_cell((row, col), false);
                    self.load_active();
                    self.load_filter_values(ctx, true);
                } else if let Some((r, c, edit)) = clicked {
                    ctx.memory_mut(|memory| {
                        if let Some(id) = memory.focused() {
                            memory.surrender_focus(id);
                        }
                    });
                    self.select_cell((r, c), extend && !edit);
                    self.load_active();
                    ctx.request_repaint();
                    if edit && editable {
                        self.begin_cell_editor(ctx, EditorStart::Existing(pointer));
                    }
                } else {
                    if let Some(location) = drag_start {
                        self.select_cell(location, extend);
                        self.dragging_selection = true;
                        ctx.request_repaint();
                    }
                    if self.dragging_selection
                        && let Some(location) = drag_end
                        && self.selection_end != location
                    {
                        self.select_cell(location, true);
                        self.load_active();
                        ctx.request_repaint();
                    }
                }
            });

        self.show_filter_picker(ctx, filter_menu_anchor);
        self.show_validation_choices(ctx, validation_anchor);
        let current = (self.sheet, self.active);
        if self.validation_prompt_dismissed != Some(current) {
            self.validation_prompt_dismissed = None;
        }
        if self.validation_choices.is_none()
            && self.validation_setup.is_none()
            && self.validation_confirmation.is_none()
            && self.pending_transition.is_none()
            && self.validation_prompt_dismissed.is_none()
            && !editing
            && let Some((sheet, cell, rect)) = validation_prompt_anchor
            && (sheet, cell) == current
            && let Some(message) = self
                .model
                .as_ref()
                .and_then(|book| book.validation_input_message(sheet, cell.0, cell.1))
        {
            validation_ui::draw_input_message(ctx, rect, message);
        }

        self.show_color_filter(ctx);
        self.show_condition_dialog(ctx);
        self.show_tab_dialog(ctx);
        self.show_sort_dialog(ctx);
        self.show_advanced_filter(ctx);
        self.show_consolidation(ctx);
        self.show_goal_seek(ctx);
        self.show_data_table(ctx);
        self.show_text_import(ctx);
        self.show_text_export(ctx);
        self.show_scenarios(ctx);
        self.show_duplicates_dialog(ctx);
        self.show_series_dialog(ctx);
        self.show_format_dialog(ctx);
        self.show_conditional_dialog(ctx);
        self.show_dimension_dialog(ctx);
        self.show_zoom_dialog(ctx);
        self.show_paste_special(ctx);
        self.show_find_dialog(ctx);
        self.show_names(ctx);
        self.show_formula_names(ctx);
        self.show_formula_audit(ctx);
        self.show_formula_checker(ctx);
        self.show_formula_evaluation(ctx);
        self.show_watch_panel(ctx, false);
        self.show_add_watch(ctx);
        self.show_selection_names(ctx);
        self.show_go_to_dialog(ctx);
        self.show_table_dialog(ctx);
        self.show_totals_dialog(ctx);
        self.show_subtotal_dialog(ctx);
        if !picking_print_titles {
            self.show_print_titles(ctx);
        }
        self.show_page_setup(ctx);
        self.show_print_preview(ctx);
        self.show_structure_dialog(ctx);
        self.show_merge_confirmation(ctx);

        self.show_delete_dialog(ctx);
        self.show_validation_setup(ctx);
        self.show_text_columns(ctx);
        if self.pending_transition.is_some() {
            self.show_transition_dialog(ctx);
        } else {
            self.show_validation_dialogs(ctx);
        }
        if let Some(result) = self.measurement.take()
            && let Some((path, _)) = self.measure_delete.take()
        {
            if std::fs::write(&path, result.to_string()).is_ok() {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.status = format!("Não foi possível gravar a medição em {}.", path.display());
            }
        }
        self.refresh_validation_circles(ctx);
        workspace_ui::resize_window_from_border(ctx);
    }
}

fn draw_formula_reference(ui: &egui::Ui, rect: egui::Rect, range: GridRange, row: i32, col: i32) {
    if !(range.top..=range.bottom).contains(&row) || !(range.left..=range.right).contains(&col) {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0., REFERENCE_COLOR.gamma_multiply(0.10));
    let outline = Stroke::new(2_f32, REFERENCE_COLOR);
    for (edge, points) in [
        (row == range.top, [rect.left_top(), rect.right_top()]),
        (
            row == range.bottom,
            [rect.left_bottom(), rect.right_bottom()],
        ),
        (col == range.left, [rect.left_top(), rect.left_bottom()]),
        (col == range.right, [rect.right_top(), rect.right_bottom()]),
    ] {
        if edge {
            painter.line_segment(points, outline);
        }
    }
}

fn take_show_formulas_shortcut(input: &mut egui::InputState) -> bool {
    let mut pressed = false;
    input.events.retain(|event| {
        if let egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } = event
            && modifiers.ctrl
            && !modifiers.alt
            && !modifiers.shift
            && !modifiers.mac_cmd
            && (*key == Key::Backtick || *physical_key == Some(Key::Backtick))
        {
            pressed |= !repeat;
            false
        } else {
            true
        }
    });
    pressed
}

fn primary_pointer_press(input: &egui::InputState) -> Option<egui::Pos2> {
    input.events.iter().rev().find_map(|event| match event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            ..
        } => Some(*pos),
        _ => None,
    })
}

fn draw_header(
    ui: &mut egui::Ui,
    w: f32,
    h: f32,
    value: &str,
    selected: bool,
    row: bool,
    zoom: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let fill = if selected { ACCENT_BG } else { HEADER };
        painter.rect_filled(rect, 0., fill);
        painter.line_segment(
            [rect.right_top(), rect.right_bottom()],
            Stroke::new(1_f32, CHROME_LINE),
        );
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1_f32, CHROME_LINE),
        );
        if selected {
            let edge = if row {
                [rect.right_top(), rect.right_bottom()]
            } else {
                [rect.left_bottom(), rect.right_bottom()]
            };
            painter.line_segment(edge, Stroke::new(1.5_f32, ACCENT));
        }
        if value.is_empty() {
            let marker = (5. * zoom).clamp(3., 8.);
            painter.rect_filled(
                egui::Rect::from_min_size(
                    rect.right_bottom() - Vec2::splat(marker + 2.),
                    Vec2::splat(marker),
                ),
                0.,
                MUTED,
            );
        } else {
            let size = (12. * zoom).max(3.);
            let mut font = if selected {
                grid_style::bold_font(size)
            } else {
                egui::FontId::proportional(size)
            };
            let color = if selected { ACCENT } else { MUTED };
            if row && value.len() >= 6 {
                let label = painter.layout_no_wrap(value.to_owned(), font.clone(), color);
                let width = (rect.width() - 4.).max(1.);
                if label.size().x > width {
                    font.size *= width / label.size().x;
                }
            }
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                value,
                font,
                color,
            );
        }
    }
    response
}

#[cfg(windows)]
fn fit_initial_window(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};

    let mut work_area = RECT::default();
    // SPI_GETWORKAREA writes a RECT in physical pixels and excludes the taskbar.
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work_area).cast(), 0) } == 0 {
        return viewport;
    }

    // Winit has set DPI awareness before calling the window builder hook.
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.;
    let corner = egui::pos2(work_area.left as f32, work_area.top as f32) / scale;
    let area = Vec2::new(
        (work_area.right - work_area.left) as f32,
        (work_area.bottom - work_area.top) as f32,
    ) / scale;
    if area.x <= 0. || area.y <= 0. {
        return viewport;
    }
    let minimum = viewport.min_inner_size.unwrap_or(Vec2::ZERO).min(area);
    let available = (area - Vec2::splat(32.)).max(minimum);
    let size = viewport.inner_size.unwrap_or(available).min(available);
    viewport
        .with_inner_size(size)
        .with_min_inner_size(minimum.min(size))
        .with_position(corner + (area - size) / 2.)
}

fn application_icon() -> &'static Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(
            eframe::icon_data::from_png_bytes(include_bytes!("../assets/rustcel.png"))
                .expect("the embedded RUSTCEL icon must be a PNG"),
        )
    })
}

fn brand_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let icon = application_icon();
    ctx.load_texture(
        "rustcel-brand-icon",
        egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        ),
        egui::TextureOptions::LINEAR,
    )
}

fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().map(PathBuf::from);
    let measurement = if path.is_some() && args.next().is_some_and(|arg| arg == "--measure-delete")
    {
        args.next().map(PathBuf::from)
    } else {
        None
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(startup::SPLASH_SIZE)
            .with_icon(application_icon().clone())
            .with_decorations(!workspace_ui::CUSTOM_WINDOW_CHROME)
            .with_resizable(false),
        #[cfg(windows)]
        window_builder: Some(Box::new(fit_initial_window)),
        ..Default::default()
    };
    eframe::run_native(
        concat!("RUSTCEL ", env!("CARGO_PKG_VERSION")),
        options,
        Box::new(|cc| {
            Ok(Box::new(startup::Startup::new(
                &cc.egui_ctx,
                path,
                measurement,
            )))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        frame_at(app, ctx, Vec2::new(1120., 720.), events)
    }

    fn frame_at(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ctx| app.update_view(ctx),
        )
    }

    #[test]
    fn title_bar_draws_the_embedded_application_icon() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let icon = application_icon();
        assert_eq!([icon.width, icon.height], [256, 256]);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert_eq!(icon.rgba[3], 0);

        let output = frame(&mut app, &ctx, vec![]);
        let texture = app.brand_icon.id();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == texture)
        }));
    }

    #[test]
    fn row_autofit_works_from_ribbon_header_menu_and_double_click() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut sheet = book::blank();
        sheet.set_user_input(0, 1, 1, "Grande".into()).unwrap();
        sheet
            .set_user_input(0, 2, 1, "Título girado".into())
            .unwrap();
        sheet
            .format_grid(
                0,
                GridRange::between((1, 1), (1, 1)),
                &book::FormatPatch {
                    font_size: Some(32),
                    ..Default::default()
                },
            )
            .unwrap();
        sheet
            .format_grid(
                0,
                GridRange::between((2, 1), (2, 1)),
                &book::FormatPatch {
                    orientation: Some(book::TextOrientation::Degrees(90)),
                    ..Default::default()
                },
            )
            .unwrap();
        app.load(sheet, "Autoajuste".into());
        app.go_to("A1:A2").unwrap();
        let selection = app.selection();
        let heights = |app: &App| [0, 1].map(|row| app.row_heights.height(row, ROW));
        let paint = |app: &mut App| {
            frame(app, &ctx, vec![]);
            frame(app, &ctx, vec![])
        };
        let confirm = |app: &mut App| {
            let output = paint(app);
            let item = visible_label(&output, "AutoAjuste da Altura da Linha").unwrap();
            click_position(app, &ctx, item, egui::PointerButton::Primary);
            finish_job(app, &ctx);
        };
        let output = paint(&mut app);
        let format = visible_label(&output, "Formatar").unwrap();
        click_position(&mut app, &ctx, format, egui::PointerButton::Primary);
        confirm(&mut app);
        let fitted = heights(&app);
        assert!(fitted[0] >= 40. && fitted[1] > fitted[0], "{fitted:?}");
        assert_eq!(app.history.undo.len(), 1);
        assert_eq!(app.selection(), selection);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(heights(&app), [ROW, ROW]);

        let output = paint(&mut app);
        let center = visible_label(&output, "1").unwrap();
        click_position(&mut app, &ctx, center, egui::PointerButton::Secondary);
        confirm(&mut app);
        assert_eq!(heights(&app), fitted);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);

        // The ribbon and context-menu clicks happened in simulated time.
        // Start an independent mouse gesture after their multi-click window.
        let next_time = ctx.input(|input| input.time) + 1.;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(1120., 720.),
                )),
                time: Some(next_time),
                ..Default::default()
            },
            |ctx| app.update_view(ctx),
        );
        let output = paint(&mut app);
        let edge = visible_label(&output, "1").unwrap() + Vec2::new(0., ROW / 2. - 2.);
        click_position(&mut app, &ctx, edge, egui::PointerButton::Primary);
        click_position(&mut app, &ctx, edge, egui::PointerButton::Primary);
        if app.task.is_some() {
            finish_job(&mut app, &ctx);
        }
        assert_eq!(heights(&app), fitted, "duplo clique em {edge:?}");
        assert_eq!(app.selection(), selection);
    }

    #[test]
    fn text_orientation_ribbon_rotates_grid_cells_and_undo_restores_them() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .set_user_input(0, 1, 1, "Título norte".into())
            .unwrap();
        model
            .resize_dimension(0, book::Dimension::Row(1), 90.)
            .unwrap();
        app.load(model, "Orientação".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let icon = visible_label(&output, "ab").unwrap();
        click_position(&mut app, &ctx, icon, egui::PointerButton::Primary);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let preset = visible_label(&output, "Inclinar para cima").unwrap();
        click_position(&mut app, &ctx, preset, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let title_angles = |output: egui::FullOutput| {
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == "Título norte" => {
                        Some(text.angle)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let applied = title_angles(frame(&mut app, &ctx, vec![]));
        assert!(
            applied
                .iter()
                .any(|angle| (angle + std::f32::consts::FRAC_PI_4).abs() < 0.001),
            "{applied:?}"
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        let restored = title_angles(frame(&mut app, &ctx, vec![]));
        assert!(!restored.is_empty() && restored.iter().all(|&angle| angle == 0.));
    }

    #[test]
    fn page_break_view_ribbon_drag_updates_the_print_plan_and_preserves_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .set_user_input(0, 2, 2, "Relatório de compras".into())
            .unwrap();
        model
            .edit_print_area(0, Some(GridRange::between((2, 2), (30, 6))))
            .unwrap();
        model
            .edit_page_breaks(
                0,
                GridRange::between((4, 4), (4, 4)),
                PageBreakAction::Insert,
            )
            .unwrap();
        app.load(model, "Paginação".into());
        app.commands = Commands::Exibicao;
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let toggle = visible_label(&output, "Quebra de Página").unwrap();
        click_position(&mut app, &ctx, toggle, egui::PointerButton::Primary);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(app.page_break_view_enabled());
        assert!(visible_label(&output, "Página 1").is_some());
        assert!(visible_label(&output, "Relatório de compras").is_some());

        let x = visible_label(&output, "C").unwrap().x;
        let cell_top = |row| visible_label(&output, row).unwrap().y - ROW / 2.;
        let row_from = egui::pos2(x, cell_top("4"));
        let row_to = egui::pos2(x, cell_top("7"));
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let drag = |app: &mut App, from, to| {
            frame(app, &ctx, vec![egui::Event::PointerMoved(from)]);
            frame(app, &ctx, vec![press(from, true)]);
            frame(app, &ctx, vec![egui::Event::PointerMoved(to)]);
            frame(app, &ctx, vec![press(to, false)]);
        };
        drag(&mut app, row_from, row_to);
        let cut = |app: &App| app.model.as_ref().unwrap().page_breaks(0).0[0].before;
        assert_eq!(cut(&app), 7);
        assert_eq!(app.active, (1, 1));
        let plan = app.model.as_ref().unwrap().print_preview(0).unwrap();
        assert_eq!(plan.page(0).unwrap().body.bottom, 6);

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(cut(&app), 4);
        let heading = |label| visible_label(&output, label).unwrap().x;
        let y = visible_label(&output, "3").unwrap().y;
        let col_from = egui::pos2((heading("C") + heading("D")) / 2., y);
        let col_to = egui::pos2((heading("D") + heading("E")) / 2., y);
        drag(&mut app, col_from, col_to);
        let column = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .page_breaks(0)
                .1
                .first()
                .map(|entry| entry.before)
        };
        assert_eq!(column(&app), Some(5));
        frame(&mut app, &ctx, vec![]);
        drag(&mut app, col_to, egui::pos2(11., y));
        assert_eq!(column(&app), None);
        assert_eq!(app.active, (1, 1));
        let output = frame(&mut app, &ctx, vec![]);
        let normal = visible_label(&output, "Normal").unwrap();
        click_position(&mut app, &ctx, normal, egui::PointerButton::Primary);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(!app.page_break_view_enabled());
        assert!(visible_label(&output, "Página 1").is_none());
        assert_eq!(cut(&app), 4);
    }

    #[test]
    fn worksheet_position_survives_tab_switch_and_xlsx_save() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.add_sheet("Resumo").unwrap();
        let position = SheetPosition {
            active: (42, 15),
            range: GridRange::between((40, 13), (44, 17)),
            top_left: (38, 12),
        };
        model.set_sheet_position(0, position).unwrap();
        model.update_cell_with_number(0, 42, 15, 49.).unwrap();
        model.workbook.worksheet_mut(0).unwrap().frozen_rows = 2;
        model.workbook.worksheet_mut(0).unwrap().frozen_columns = 1;
        app.load(model, "Posições".into());
        for _ in 0..2 {
            frame(&mut app, &ctx, vec![]);
            assert_eq!(app.active, position.active);
            assert_eq!(app.selection(), position.range);
            assert_eq!(app.input, "49");
            assert_eq!(
                (app.row_at(app.drawn_rows.start), app.first_col),
                position.top_left
            );
            app.tab_request(&ctx, TabRequest::Select(1));
            assert_ne!(app.active, position.active);
            app.tab_request(&ctx, TabRequest::Select(0));
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("posicoes.xlsx");
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        let (saved, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(saved.sheet_position(0), Some(position));
        app.load(saved, "Salva".into());
        assert_eq!(app.active, position.active);
        assert_eq!(app.selection(), position.range);
    }

    fn finish_reference_stage(app: &mut App, ctx: &egui::Context) {
        use std::time::Duration;
        assert!(app.task.is_some());
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            frame(app, ctx, vec![]);
            if app.task.is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "grid operation timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires RUSTCEL_DEADLINE_XLSX and an optimized build"]
    fn workbook_edit_latency() {
        use ironcalc::base::cell::CellValue;
        use std::time::Duration;

        let path = std::env::var_os("RUSTCEL_DEADLINE_XLSX").expect("reference workbook path");
        let (mut workbook, limits) = book::open(Path::new(&path)).unwrap();
        assert!(limits.is_empty());
        let sheet = workbook.workbook.worksheets.len() as u32;
        workbook.add_sheet("Latência").unwrap();
        workbook.update_cell_with_number(sheet, 1, 1, 1.).unwrap();
        workbook
            .update_cell_with_formula(sheet, 1, 2, "=A1*2".into())
            .unwrap();
        workbook.update_cell_with_number(sheet, 1, 3, 1.).unwrap();
        for row in 1..=6000 {
            workbook
                .update_cell_with_formula(sheet, row, 4, "=$C$1*3".into())
                .unwrap();
        }
        workbook.evaluate();
        workbook.prepare_scalar_formula_positions();

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load(workbook, "Latência".into());
        app.tab_request(&ctx, TabRequest::Select(sheet));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.sheet, sheet);

        let value = |app: &App, row, column| {
            app.model
                .as_ref()
                .unwrap()
                .get_cell_value_by_index(sheet, row, column)
                .unwrap()
        };
        let number = CellValue::Number;
        let measure = |app: &mut App, event, column, expected: Option<f64>| {
            let start = Instant::now();
            let mut output = frame_at(app, &ctx, Vec2::new(1600., 900.), vec![event]);
            loop {
                if app.task.is_none()
                    && value(app, 1, column) == expected.map_or(CellValue::None, number)
                {
                    let label = app
                        .model
                        .as_ref()
                        .unwrap()
                        .get_formatted_cell_value(sheet, 1, column)
                        .unwrap();
                    let drawn = match expected {
                        Some(_) => visible_label(&output, &label).is_some(),
                        None => visible_label(&output, "87501").is_none(),
                    };
                    if drawn {
                        return start.elapsed().as_secs_f64() * 1000.;
                    }
                }
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "result missing from the frame at column {column}, expected {expected:?}, active {:?}",
                    app.active
                );
                std::thread::sleep(Duration::from_millis(1));
                output = frame_at(app, &ctx, Vec2::new(1600., 900.), vec![]);
            }
        };
        let row = ["87501"; 10].join("\t");
        let text = vec![row.as_str(); 100].join("\n");
        let mut actions = [
            ("Enter", 50., Vec::new()),
            ("Colar uma célula", 50., Vec::new()),
            ("Desfazer uma célula", 50., Vec::new()),
            ("Colar 1.000 células", 200., Vec::new()),
            ("Desfazer 1.000 células", 200., Vec::new()),
            ("Recalcular 6.000 fórmulas", 500., Vec::new()),
        ];
        for i in 0..100 {
            let input = f64::from(1000 + i);
            app.select_cell((1, 1), false);
            app.begin_cell_editor(&ctx, EditorStart::Typed(input.to_string()));
            actions[0].2.push(measure(
                &mut app,
                shortcut(Key::Enter, egui::Modifiers::NONE),
                2,
                Some(2. * input),
            ));

            app.select_cell((1, 1), false);
            actions[1].2.push(measure(
                &mut app,
                egui::Event::Paste((input + 500.).to_string()),
                2,
                Some(2. * (input + 500.)),
            ));
            actions[2].2.push(measure(
                &mut app,
                shortcut(Key::Z, egui::Modifiers::CTRL),
                2,
                Some(2. * input),
            ));

            app.select_cell((1, 5), false);
            actions[3].2.push(measure(
                &mut app,
                egui::Event::Paste(text.clone()),
                5,
                Some(87501.),
            ));
            assert_eq!(value(&app, 100, 14), number(87501.));
            actions[4].2.push(measure(
                &mut app,
                shortcut(Key::Z, egui::Modifiers::CTRL),
                5,
                None,
            ));
            assert_eq!(value(&app, 100, 14), CellValue::None);

            app.select_cell((1, 3), false);
            app.begin_cell_editor(&ctx, EditorStart::Typed(input.to_string()));
            actions[5].2.push(measure(
                &mut app,
                shortcut(Key::Enter, egui::Modifiers::NONE),
                4,
                Some(3. * input),
            ));
            for row in 1..=6000 {
                assert_eq!(value(&app, row, 4), number(3. * input));
            }
        }
        for (operation, limit, mut samples) in actions {
            let first = samples[0];
            samples.sort_by(f64::total_cmp);
            println!(
                "{}",
                serde_json::json!({
                    "operation": operation, "limit_ms": limit,
                    "passed": samples.iter().filter(|&&v| v < limit).count(),
                    "samples": samples.len(), "first_ms": first, "median_ms": samples[50],
                    "p95_ms": samples[94], "max_ms": samples[99]
                })
            );
        }
    }

    #[test]
    #[ignore = "requires RUSTCEL_DEADLINE_XLSX and an optimized build"]
    fn reference_workbook_release_gate() {
        let runs = std::env::var("RUSTCEL_DEADLINE_RUNS")
            .ok()
            .map(|value| value.parse::<usize>().expect("valid run count"))
            .unwrap_or(1);
        assert!(runs > 0, "test needs at least one run");
        let mut filter = Vec::with_capacity(runs);
        let mut delete = Vec::with_capacity(runs);
        for _ in 0..runs {
            let (f, d) = reference_workbook_trial();
            filter.push(f);
            delete.push(d);
        }
        if runs > 1 {
            for (command, measured) in [("filter", &mut filter), ("delete", &mut delete)] {
                measured.sort_by(f64::total_cmp);
                println!(
                    "{}",
                    serde_json::json!({
                        "command": command, "runs": runs, "under_500_ms": measured.iter().filter(|&&x| x < 0.5).count(),
                        "median_ms": measured[runs / 2] * 1000., "worst_ms": measured[runs - 1] * 1000.,
                    })
                );
            }
            if std::env::var_os("RUSTCEL_ENFORCE_500_MS").is_some() {
                assert!(
                    filter[runs - 1] < 0.5 && delete[runs - 1] < 0.5,
                    "500 ms gate exceeded"
                );
            }
        }
    }

    fn reference_workbook_trial() -> (f64, f64) {
        use rustcel::filter_picker::FilterPickerRow;
        let path = std::env::var_os("RUSTCEL_DEADLINE_XLSX").expect("reference workbook path");
        let tab = std::env::var("RUSTCEL_DEADLINE_TAB").unwrap_or_else(|_| "02".into());
        let (sheet, expected) = match tab.as_str() {
            "01" => (2, 385_889),
            "02" => (3, 217_003),
            _ => panic!("RUSTCEL_DEADLINE_TAB must be 01 or 02"),
        };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame(&mut app, &ctx, vec![]);
        let started = Instant::now();
        app.open(ctx.clone(), path.into());
        finish_reference_stage(&mut app, &ctx);
        let open = started.elapsed().as_secs_f64();
        assert!(app.model.is_some(), "workbook did not open");
        assert!(app.limitations.is_empty(), "workbook needs to be editable");
        assert!(app.opening_workbook.is_none());

        let value = "NÃO";
        app.tab_request(&ctx, TabRequest::Select(sheet));
        assert_eq!(app.sheet, sheet);
        let model = app.model.as_ref().unwrap();
        let area = model.range_auto_filter(sheet).unwrap();
        let column = (area.left..=area.right)
            .find(|&column| {
                model
                    .get_formatted_cell_value(sheet, area.top, column)
                    .is_ok_and(|name| name.trim() == "Frente de recuperação")
            })
            .unwrap();
        app.select_cell((area.top, column), false);
        app.reveal_cell((area.top, column));
        frame(&mut app, &ctx, vec![]);

        #[cfg(windows)]
        let filter_start_use = rustcel::process_metrics::resource_use().unwrap();
        let started = Instant::now();
        app.load_filter_values(&ctx, true);
        finish_reference_stage(&mut app, &ctx);
        let mut picker = app.picker.take().expect("filter dropdown opened").picker;
        let (position, index) = picker
            .rows()
            .iter()
            .enumerate()
            .find_map(|(position, row)| match row {
                FilterPickerRow::Value(index) if picker.values[*index].label == value => {
                    Some((position, *index))
                }
                _ => None,
            })
            .expect("reference value in the dropdown");
        assert_eq!(picker.values[index].count, expected);
        picker.set_matches(false);
        picker.set_value(position, index, true);
        let (target, choices) = picker.into_choices();
        assert_eq!(choices.values, [value]);
        let menu_seconds = started.elapsed().as_secs_f64();
        let apply_started = Instant::now();
        app.apply_filter(&ctx, target, choices);
        finish_reference_stage(&mut app, &ctx);
        let filter_apply_seconds = apply_started.elapsed().as_secs_f64();
        let filter = started.elapsed().as_secs_f64();
        #[cfg(windows)]
        let filter_end_use = rustcel::process_metrics::resource_use().unwrap();
        assert_eq!(app.filter.as_ref().unwrap().1.len(), expected);

        let from_header = std::env::var_os("RUSTCEL_DEADLINE_FROM_HEADER").is_some();
        #[cfg(windows)]
        let delete_start_use;
        let started = if from_header {
            let first_visible = app.filter.as_ref().unwrap().1[0];
            app.go_to(&format!("A{first_visible}:A{}", area.bottom))
                .unwrap();
            let output = frame(&mut app, &ctx, vec![]);
            let header = visible_label(&output, &first_visible.to_string()).unwrap();
            click_position(&mut app, &ctx, header, egui::PointerButton::Secondary);
            let menu = frame(&mut app, &ctx, vec![]);
            let delete = visible_label(&menu, "Excluir linhas visíveis").unwrap();
            #[cfg(windows)]
            {
                delete_start_use = rustcel::process_metrics::resource_use().unwrap();
            }
            let started = Instant::now();
            click_position(&mut app, &ctx, delete, egui::PointerButton::Primary);
            started
        } else {
            app.open_delete_dialog();
            let dialog = app.delete_dialog.take().expect("filtered delete dialog");
            assert!(!dialog.selection_only && !dialog.keep_filter);
            #[cfg(windows)]
            {
                delete_start_use = rustcel::process_metrics::resource_use().unwrap();
            }
            let started = Instant::now();
            app.delete(&ctx, dialog.scope, None, dialog.keep_filter);
            started
        };
        finish_reference_stage(&mut app, &ctx);
        let delete = started.elapsed().as_secs_f64();
        #[cfg(windows)]
        let delete_end_use = rustcel::process_metrics::resource_use().unwrap();
        let model = app.model.as_ref().unwrap();
        let remaining = model.range_auto_filter(sheet).unwrap();
        assert_eq!(remaining.top, area.top);
        assert_eq!((area.bottom - remaining.bottom) as usize, expected);
        let target = model.filter_target(sheet, remaining.top, column).unwrap();
        let (options, criteria) = model.list_filter_choices(&target).unwrap();
        let entry = options.iter().find(|option| option.label == value);
        if from_header {
            assert_eq!(criteria.unwrap().values, [value]);
            assert_eq!(entry.map(|option| option.count), Some(0));
            assert!(model.saved_view(sheet).unwrap().1.is_empty());
        } else {
            assert!(entry.is_none());
        }
        let mut measured = serde_json::json!({
            "tab": tab,
            "open_seconds": open,
            "filter_seconds": filter,
            "filter_menu_seconds": menu_seconds,
            "filter_apply_seconds": filter_apply_seconds,
            "delete_seconds": delete,
            "deleted_rows": expected,
            "from_header": from_header,
        });
        #[cfg(windows)]
        {
            measured["resources"] = serde_json::json!({
                "filter": {
                    "cpu_seconds": (filter_end_use.cpu_ms - filter_start_use.cpu_ms) / 1000.,
                    "working_set_mib": filter_end_use.working_set as f64 / 1_048_576.,
                    "peak_mib": filter_end_use.peak_working_set as f64 / 1_048_576.,
                },
                "delete": {
                    "cpu_seconds": (delete_end_use.cpu_ms - delete_start_use.cpu_ms) / 1000.,
                    "working_set_mib": delete_end_use.working_set as f64 / 1_048_576.,
                    "peak_mib": delete_end_use.peak_working_set as f64 / 1_048_576.,
                },
            });
        }
        if let Some(destination) = std::env::var_os("RUSTCEL_DEADLINE_SAVE") {
            let destination = PathBuf::from(destination);
            assert!(!destination.exists(), "use a new destination");
            let started = Instant::now();
            app.save_path(&ctx, destination.clone());
            finish_reference_stage(&mut app, &ctx);
            measured["save_seconds"] = started.elapsed().as_secs_f64().into();
            measured["original_last_row"] = area.bottom.into();
            measured["saved_last_row"] = remaining.bottom.into();
            assert_eq!(app.file.as_ref(), Some(&destination));
            assert!(!app.history.is_dirty());
        }
        println!("{measured}");
        assert!(open < 10. && filter < 5. && delete <= 5.);
        (filter_apply_seconds, delete)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the reference workbook and a fresh XLSX destination"]
    fn reference_workbook_save_copy_measurement() {
        use rustcel::process_metrics::resource_use;
        let source = std::env::var_os("RUSTCEL_DEADLINE_XLSX").expect("reference workbook path");
        let destination = std::env::var_os("RUSTCEL_COPY_PATH").expect("new destination path");
        let destination = PathBuf::from(destination);
        assert!(!destination.exists(), "use a new destination");
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame(&mut app, &ctx, vec![]);
        let before = resource_use().unwrap();
        let started = Instant::now();
        app.open(ctx.clone(), source.into());
        finish_reference_stage(&mut app, &ctx);
        let open_seconds = started.elapsed().as_secs_f64();
        let opened = resource_use().unwrap();
        assert!(app.limitations.is_empty());
        let worksheets = app.model.as_ref().unwrap().workbook.worksheets.len();
        let started = Instant::now();
        app.save_path(&ctx, destination.clone());
        assert!(app.saving_workbook.is_some());
        finish_reference_stage(&mut app, &ctx);
        let save_seconds = started.elapsed().as_secs_f64();
        let saved = resource_use().unwrap();
        assert_eq!(app.file.as_ref(), Some(&destination));
        assert!(app.saving_workbook.is_none());
        println!(
            "{}",
            serde_json::json!({
                "app": "RUSTCEL",
                "open_seconds": open_seconds,
                "save_seconds": save_seconds,
                "open_cpu_seconds": (opened.cpu_ms - before.cpu_ms) / 1000.,
                "save_cpu_seconds": (saved.cpu_ms - opened.cpu_ms) / 1000.,
                "peak_mib": saved.peak_working_set as f64 / 1_048_576.,
                "output_bytes": std::fs::metadata(&destination).unwrap().len(),
                "worksheets": worksheets,
            })
        );
    }

    #[test]
    fn status_summary_uses_visible_cells_and_can_copy_and_change_metrics() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(
            0,
            (1, 1),
            "Valor\tGrupo\tOculto\n2\tNÃO\t100\n10\tSIM\t100\n=3\tNÃO\t100\n\tNÃO\t100",
        )
        .unwrap();
        book.set_column_hidden(0, 3, true).unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        book.apply_filter_values(target, vec!["NÃO".into()])
            .unwrap();
        app.load(book, "Resumo".into());
        app.select_cell((2, 1), false);
        app.select_cell((5, 3), true);

        let output = frame(&mut app, &ctx, vec![]);
        let average = visible_label(&output, "Média  2,5").unwrap();
        let count = visible_label(&output, "Contagem  5").unwrap();
        let sum = visible_label(&output, "Soma  5").unwrap();
        let zoom = visible_label(&output, "100%").unwrap();
        assert!(average.x < count.x && count.x < sum.x && sum.x < zoom.x);
        let click = |pressed| egui::Event::PointerButton {
            pos: sum,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(sum), click(true)],
        );
        let released = frame(&mut app, &ctx, vec![click(false)]);
        assert!(released.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::CopyText(value) if value == "5")
        ));

        click_position(&mut app, &ctx, sum, egui::PointerButton::Secondary);
        frame(&mut app, &ctx, vec![]);
        let popup = frame(&mut app, &ctx, vec![]);
        let maximum = visible_label(&popup, "Máximo").unwrap();
        click_position(&mut app, &ctx, maximum, egui::PointerButton::Primary);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Máximo  3").is_some());
        assert!(visible_label(&output, "Soma  5").is_some());

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        app.select_cell((2, 1), false);
        assert!(app.edit_cell("8".into()));
        app.select_cell((5, 3), true);
        let updated = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&updated, "Soma  11").is_some());
        assert!(visible_label(&updated, "Máximo  8").is_some());

        app.preferences.status_metrics = [true; 6];
        let size = Vec2::new(620., 460.);
        let narrow = frame_at(&mut app, &ctx, size, vec![]);
        let summary = visible_label(&narrow, "Resumo").unwrap();
        assert!(visible_label(&narrow, "100%").is_some());
        for pressed in [true, false] {
            frame_at(
                &mut app,
                &ctx,
                size,
                vec![
                    egui::Event::PointerMoved(summary),
                    egui::Event::PointerButton {
                        pos: summary,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let popup = frame_at(&mut app, &ctx, size, vec![]);
        assert!(visible_label(&popup, "Contagem numérica  2").is_some());
        assert!(visible_label(&popup, "Soma  11").is_some());
    }

    #[test]
    fn compact_workspace_keeps_each_sections_commands_and_the_worksheet_visible() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let size = Vec2::new(620., 460.);
        for (section, command) in [
            (Commands::Planilha, "Formatar"),
            (Commands::Inserir, "Colunas…"),
            (Commands::Pagina, "Impressão salva"),
            (Commands::Formulas, "Editar fórmula"),
            (Commands::Dados, "Excluir linhas visíveis"),
            (Commands::Exibicao, "Congelar Painéis"),
        ] {
            app.commands = section;
            frame_at(&mut app, &ctx, size, vec![]);
            let output = frame_at(&mut app, &ctx, size, vec![]);
            for label in [
                "Arquivo",
                "Página Inicial",
                "Inserir",
                "Layout da Página",
                "Fórmulas",
                "Dados",
                "Exibir",
                command,
                "fx",
                "Planilha1",
            ] {
                assert!(
                    output.shapes.iter().any(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                            text.galley.job.text == label && shape.clip_rect.contains_rect(rect)
                        } else {
                            false
                        }
                    }),
                    "Controle fora da janela compacta: {label}",
                );
            }
        }
    }

    fn visible_label(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(text) = &shape.shape else {
                    return None;
                };
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                (text.galley.job.text == label && shape.clip_rect.contains_rect(rect))
                    .then_some(rect.center())
            })
            .max_by(|a, b| a.y.total_cmp(&b.y))
    }

    fn click_position(
        app: &mut App,
        ctx: &egui::Context,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) {
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn the_mascot_moves_from_cell_to_range_and_leaves_when_the_grid_loses_focus() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame(&mut app, &ctx, vec![]);
        let initial = frame(&mut app, &ctx, vec![]);
        let column = visible_label(&initial, "A").unwrap();
        let row = visible_label(&initial, "1").unwrap();
        let from = egui::pos2(column.x, row.y);
        let to = from + Vec2::new(78. * 2., ROW * 3.);
        let crab = |output: &egui::FullOutput| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == mascot::SHELL => Some(rect.rect.center()),
                _ => None,
            })
        };
        let resting = crab(&initial).expect("mascot on the focused cell");
        assert!(resting.x < from.x && resting.y < from.y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
        let dragging = frame(&mut app, &ctx, vec![]);
        let pinching = crab(&dragging).expect("mascot while dragging");
        assert!(
            pinching.x > to.x && pinching.y > to.y,
            "{pinching:?} {to:?}"
        );
        assert!(app.dragging_selection);
        let released = frame(&mut app, &ctx, vec![button(to, false)]);
        assert_eq!(crab(&released), Some(pinching));
        assert!(!app.dragging_selection);

        let ribbon = visible_label(&initial, "Página Inicial").unwrap();
        click_position(&mut app, &ctx, ribbon, egui::PointerButton::Primary);
        assert!(crab(&frame(&mut app, &ctx, vec![])).is_none());
        assert_eq!(app.selection(), GridRange::between((1, 1), (4, 3)));

        let later = ctx.input(|input| input.time) + 1.;
        let _ = ctx.run(
            egui::RawInput {
                time: Some(later),
                ..Default::default()
            },
            |ctx| app.update_view(ctx),
        );
        let target = to + Vec2::new(78. * 2., ROW * 2.);
        click_position(&mut app, &ctx, target, egui::PointerButton::Primary);
        let focused = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.active, (6, 5));
        assert!(app.grid_focused, "click should restore grid focus");
        assert!(
            app.cell_editor.is_none(),
            "the cell should only be selected"
        );
        let resting = crab(&focused).expect("mascot on the new active cell");
        assert!(resting.x < target.x && resting.y < target.y);
    }

    #[test]
    fn the_first_frame_shows_a_blank_workbook_and_orange_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame_at(&mut app, &ctx, Vec2::new(1536., 908.), vec![]);
        let output = frame_at(&mut app, &ctx, Vec2::new(1536., 908.), vec![]);
        assert_eq!(app.active, (1, 1));
        assert!(app.input.is_empty());
        assert_eq!(app.status, "Pronto");
        let ribbon = visible_label(&output, "Página Inicial").unwrap();
        let formula = visible_label(&output, "fx").unwrap();
        let sheet = visible_label(&output, "Planilha1").unwrap();
        assert!(ribbon.y < formula.y && formula.y < sheet.y);
        let zoom = visible_label(&output, "100%").unwrap();
        let zoom_out = visible_label(&output, "−").unwrap();
        assert!(zoom.x > 1340. && zoom_out.x < zoom.x);
        let column_a = visible_label(&output, "A").unwrap();
        let column_s = visible_label(&output, "S").unwrap();
        let source_group = visible_label(&output, "Fonte").unwrap();
        let number_group = visible_label(&output, "Número").unwrap();
        let cells_group = visible_label(&output, "Células").unwrap();
        let edit_group = visible_label(&output, "Edição").unwrap();
        assert!((formula.y - 197.).abs() < 10.);
        assert!((column_a.y - 220.).abs() < 10.);
        assert!((column_s.x - column_a.x - 18. * 78.).abs() < 2.);
        assert!((source_group.y - edit_group.y).abs() < 2.);
        assert!(number_group.x < cells_group.x && cells_group.x < edit_group.x);
        assert!((cells_group.y - edit_group.y).abs() < 2.);
        assert!(visible_label(&output, "Pasta nova · RUSTCEL").is_some());
        assert_eq!(ctx.style().visuals.selection.stroke.color, ACCENT);
        assert!(ACCENT.r() > ACCENT.g() && ACCENT.g() > ACCENT.b());
        let path = tempfile::tempdir().unwrap();
        let workbook = path.path().join("pasta-nova.xlsx");
        book::save(app.model.as_ref().unwrap(), &workbook).unwrap();
        let (reopened, limitations) = book::open(&workbook).unwrap();
        assert!(limitations.is_empty());
        for column in [1, 19, 16_384] {
            assert!((reopened.get_column_width(0, column).unwrap() - 78.).abs() < 0.01);
        }
    }

    #[test]
    fn autosum_shortcut_previews_and_commits_the_adjacent_values() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "Valores\n2\n3\n5").unwrap();
        app.load(book, "AutoSoma".into());
        app.select_cell((5, 1), false);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::Equals, egui::Modifiers::ALT),
                egui::Event::Text("=".into()),
            ],
        );
        let editor = app.cell_editor.as_ref().unwrap();
        assert_eq!(editor.draft, "=SUM(A2:A4)");
        assert_eq!(
            editor.selected_reference().unwrap().range(),
            GridRange::between((2, 1), (4, 1))
        );
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .get_cell_formula(0, 5, 1)
                .unwrap()
                .is_none()
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        let book = app.model.as_ref().unwrap();
        assert_eq!(
            book.get_cell_formula(0, 5, 1).unwrap().as_deref(),
            Some("=SUM(A2:A4)")
        );
        assert_eq!(book.get_formatted_cell_value(0, 5, 1).unwrap(), "10");
    }

    #[test]
    fn f3_preserves_the_draft_and_replaces_a_selected_operand_with_the_local_name() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.add_sheet("Movimentos").unwrap();
        model.update_cell_with_number(0, 4, 4, 13.).unwrap();
        model.update_cell_with_number(1, 2, 2, 5.).unwrap();
        model.update_cell_with_number(1, 3, 2, 7.).unwrap();
        model
            .new_defined_name("Valores", None, "Movimentos!$B$2:$B$3")
            .unwrap();
        model
            .new_defined_name("Valores", Some(0), "Planilha1!$D$4")
            .unwrap();
        model
            .update_cell_with_formula(0, 1, 1, "=SUM(1)+10".into())
            .unwrap();
        app.load(model, "Fórmulas com nomes".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F2, egui::Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        for _ in 0..4 {
            frame(
                &mut app,
                &ctx,
                vec![shortcut(Key::ArrowLeft, egui::Modifiers::NONE)],
            );
        }
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowLeft, egui::Modifiers::SHIFT)],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F3, egui::Modifiers::NONE)],
        );
        assert!(app.formula_names.is_some());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.formula_names.is_none());
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "=SUM(1)+10");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F3, egui::Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.formula_names.is_none());
        let editor = app.cell_editor.as_ref().unwrap();
        assert_eq!(editor.draft, "=SUM(Valores)+10");
        assert_eq!(
            editor.highlighted_reference().unwrap().range(),
            GridRange::between((4, 4), (4, 4))
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap(),
            "23"
        );
    }

    #[test]
    fn creates_defined_names_from_the_selection_with_the_excel_shortcut() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "Valor líquido\tCliente final\n5\tJoana\n7\tMatheus",
            )
            .unwrap();
        app.load(model, "Cabeçalhos".into());
        app.select_cell((1, 1), false);
        app.select_cell((3, 2), true);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(
                Key::F3,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            )],
        );
        frame(&mut app, &ctx, vec![]);
        let setup = frame(&mut app, &ctx, vec![]);
        assert!(app.names_dialog.is_none());
        click_position(
            &mut app,
            &ctx,
            visible_label(&setup, "Pré-visualizar").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let preview = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&preview, "Aplicar 2 nomes").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        assert!(app.selection_names_dialog.is_none());
        assert_eq!(app.model.as_ref().unwrap().workbook.defined_names.len(), 2);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .workbook
                .defined_names
                .is_empty()
        );
    }

    #[test]
    fn formula_ribbon_names_a_selection_and_manager_navigates_back_to_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Formulas;
        let range = GridRange::between((2, 2), (4, 3));
        app.select_cell((2, 2), false);
        app.select_cell((4, 3), true);
        frame(&mut app, &ctx, vec![]);
        let ribbon = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&ribbon, "Definir Nome").unwrap(),
            egui::PointerButton::Primary,
        );
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("Vendas_AB".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        assert!(app.names_dialog.is_none());
        assert_eq!(
            app.model.as_ref().unwrap().workbook.defined_names[0].formula,
            "Planilha1!$B$2:$C$4"
        );
        app.select_cell((1, 1), false);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F3, egui::Modifiers::CTRL)],
        );
        frame(&mut app, &ctx, vec![]);
        let manager = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&manager, "Vendas_AB").unwrap(),
            egui::PointerButton::Primary,
        );
        let manager = frame(&mut app, &ctx, vec![]);
        assert!(
            app.names_dialog.is_some(),
            "the manager closed on row click"
        );
        click_position(
            &mut app,
            &ctx,
            visible_label(&manager, "Ir para intervalo").unwrap(),
            egui::PointerButton::Primary,
        );
        assert!(app.names_dialog.is_none());
        assert_eq!(app.selection(), range);
    }

    #[test]
    fn page_layout_ribbon_sets_and_clears_the_current_sheet_print_area() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Pagina;
        app.select_cell((2, 2), false);
        app.select_cell((4, 4), true);
        let open_menu = |app: &mut App| {
            frame(app, &ctx, vec![]);
            let page = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&page, "Área de impressão").unwrap(),
                egui::PointerButton::Primary,
            );
            frame(app, &ctx, vec![])
        };
        let menu = open_menu(&mut app);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Definir área de impressão").unwrap(),
            egui::PointerButton::Primary,
        );
        let current = |app: &App| app.model.as_ref().unwrap().print_area_reference(0);
        assert_eq!(current(&app).as_deref(), Some("$B$2:$D$4"));
        let menu = open_menu(&mut app);
        assert!(visible_label(&menu, "$B$2:$D$4").is_some());
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Limpar área de impressão").unwrap(),
            egui::PointerButton::Primary,
        );
        assert_eq!(current(&app), None);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(current(&app).as_deref(), Some("$B$2:$D$4"));
    }

    #[test]
    fn insert_ribbon_edits_the_first_page_footer_and_supports_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Inserir;
        let click = |app: &mut App, label: &str| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Cabeçalho e Rodapé");
        click(&mut app, "Primeira página diferente");
        click(&mut app, "Primeira página");
        click(&mut app, "Rodapé");
        click(&mut app, "Inserir campo");
        click(&mut app, "Página X de Y");
        click(&mut app, "OK");

        let settings = |app: &App| app.model.as_ref().unwrap().print_header_footer(0).unwrap();
        assert!(app.page_setup.is_none());
        let saved = settings(&app);
        assert!(saved.different_first);
        assert_eq!(saved.first.footer.center, "Página &P de &N");
        assert!(saved.regular.footer.center.is_empty());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(!settings(&app).different_first);
        assert!(settings(&app).first.footer.center.is_empty());
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(settings(&app), saved);
    }

    #[test]
    fn page_setup_ribbon_edits_printing_without_hiding_lines_on_screen() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Pagina;
        let click = |app: &mut App, label: &str| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        let print_lines = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .page_settings(0)
                .print_grid_lines
        };
        click(&mut app, "Configurar Página");
        click(&mut app, "Planilha");
        click(&mut app, "Imprimir linhas de grade");
        click(&mut app, "Cancelar");
        assert!(!print_lines(&app));
        click(&mut app, "Configurar Página");
        click(&mut app, "Planilha");
        click(&mut app, "Imprimir linhas de grade");
        click(&mut app, "Preto e branco");
        click(&mut app, "À direita e depois para baixo");
        click(&mut app, "OK");
        assert!(app.page_setup.is_none());
        assert!(print_lines(&app));
        let output = |app: &App| app.model.as_ref().unwrap().page_settings(0);
        assert!(output(&app).black_and_white);
        assert_eq!(output(&app).page_order, book::PrintPageOrder::OverThenDown);
        assert!(app.model.as_ref().unwrap().workbook.worksheets[0].show_grid_lines);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(!print_lines(&app));
        assert!(!output(&app).black_and_white);
        assert_eq!(output(&app).page_order, book::PrintPageOrder::DownThenOver);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert!(print_lines(&app));
        assert!(output(&app).black_and_white);
    }

    #[test]
    fn print_titles_ribbon_picks_from_the_grid_and_commits_one_history_edit() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Pagina;
        let click = |app: &mut App, label: &str| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        let titles = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .print_title_references(0)
                .unwrap()
        };
        click(&mut app, "Imprimir Títulos");
        click(&mut app, "Selecionar linhas");
        click(&mut app, "3");
        click(&mut app, "Confirmar seleção");
        assert_eq!(app.print_titles.as_ref().unwrap().rows, "$3:$3");
        click(&mut app, "Selecionar colunas");
        click(&mut app, "D");
        click(&mut app, "Voltar");
        assert!(app.print_titles.as_ref().unwrap().columns.is_empty());
        assert_eq!(app.sheet, 0);
        assert_eq!(titles(&app), ["", ""]);
        app.print_titles.as_mut().unwrap().columns = "A,C".into();
        click(&mut app, "OK");
        assert!(app.print_titles.as_ref().unwrap().error.is_some());
        assert_eq!(titles(&app), ["", ""]);
        click(&mut app, "Selecionar colunas");
        click(&mut app, "B");
        click(&mut app, "Confirmar seleção");
        assert_eq!(app.print_titles.as_ref().unwrap().columns, "$B:$B");
        click(&mut app, "OK");
        assert!(app.print_titles.is_none());
        assert_eq!(titles(&app), ["$3:$3", "$B:$B"]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(titles(&app), ["", ""]);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(titles(&app), ["$3:$3", "$B:$B"]);
    }

    #[test]
    fn fitting_print_pages_hides_manual_guides_until_percentage_mode_is_restored() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Pagina;
        app.select_cell((4, 3), false);
        app.change_page_breaks(PageBreakAction::Insert);
        let guides = |app: &mut App| {
            frame(app, &ctx, vec![]).shapes.iter().any(|item|
            matches!(&item.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == Color32::from_rgb(83, 104, 124)))
        };
        assert!(guides(&mut app));
        let click = |app: &mut App, label: &str| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Configurar Página");
        click(&mut app, "Ajustar a páginas");
        click(&mut app, "OK");
        assert!(app.model.as_ref().unwrap().print_fits_to_pages(0));
        assert_eq!(app.model.as_ref().unwrap().page_breaks(0).0[0].before, 4);
        assert!(!guides(&mut app));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(guides(&mut app));
        assert!(!app.model.as_ref().unwrap().print_fits_to_pages(0));
    }

    #[test]
    fn page_break_menu_draws_both_axes_and_supports_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Pagina;
        app.select_cell((4, 3), false);
        let click = |app: &mut App, label: &str| {
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
            frame(app, &ctx, vec![])
        };
        frame(&mut app, &ctx, vec![]);
        click(&mut app, "Quebras");
        click(&mut app, "Inserir quebra de página");
        let state = |app: &App| {
            let (rows, cols) = app.model.as_ref().unwrap().page_breaks(0);
            (
                rows.first().map(|r| r.before),
                cols.first().map(|c| c.before),
            )
        };
        assert_eq!(state(&app), (Some(4), Some(3)));
        let output = frame(&mut app, &ctx, vec![]);
        let mut axes = (false, false);
        for item in output.shapes {
            if let egui::Shape::LineSegment { points, stroke } = item.shape
                && stroke.color == Color32::from_rgb(83, 104, 124)
            {
                axes.0 |= points[0].y == points[1].y;
                axes.1 |= points[0].x == points[1].x;
            }
        }
        assert_eq!(axes, (true, true));
        click(&mut app, "Quebras");
        click(&mut app, "Redefinir todas as quebras");
        assert_eq!(state(&app), (None, None));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(state(&app), (Some(4), Some(3)));
    }

    #[test]
    fn interface_profile_restores_controls_without_leaving_a_temporary_ribbon_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferencias.json");
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load_preferences(path.clone());
        frame(&mut app, &ctx, vec![]);
        let before = frame(&mut app, &ctx, vec![]);
        let before_y = visible_label(&before, "fx").unwrap().y;
        app.preferences.quick_actions_below = true;
        let docked = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&docked, "fx").unwrap().y >= before_y + 24.);

        let click = |app: &mut App, output: &egui::FullOutput, label: &str| {
            click_position(
                app,
                &ctx,
                visible_label(output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, &docked, "Recolher faixa");
        let collapsed = frame(&mut app, &ctx, vec![]);
        click(&mut app, &collapsed, "Exibir");
        frame(&mut app, &ctx, vec![]);
        let temporary = frame(&mut app, &ctx, vec![]);
        assert!(app.ribbon == Ribbon::Temporary);
        click(&mut app, &temporary, "Barra de fórmulas");
        app.save_preferences(&ctx);
        assert!(!app.history.is_dirty());

        let reopened_ctx = egui::Context::default();
        let mut reopened = App::new(&reopened_ctx, None, None);
        reopened.load_preferences(path);
        frame(&mut reopened, &reopened_ctx, vec![]);
        let frame = frame(&mut reopened, &reopened_ctx, vec![]);
        assert!(reopened.ribbon == Ribbon::Collapsed);
        assert!(reopened.preferences.quick_actions_below);
        assert!(!reopened.preferences.formula_bar_visible);
        assert!(visible_label(&frame, "fx").is_none());
        assert!(visible_label(&frame, "Mostrar").is_none());
        assert_eq!(reopened.sheet_view(), (100, true));
    }

    #[test]
    fn view_controls_reclaim_grid_space_and_preserve_selection_and_editing() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.paste_text(0, (2, 2), "Amostra da grade").unwrap();
        book.set_frozen_rows(0, 1).unwrap();
        book.set_frozen_columns(0, 1).unwrap();
        book.add_sheet("Resumo").unwrap();
        app.load(book, "Exibição".into());
        app.commands = Commands::Exibicao;
        frame(&mut app, &ctx, vec![]);
        let shown = frame(&mut app, &ctx, vec![]);
        let at = |output, label| visible_label(output, label).unwrap();
        let click = |app: &mut App, output, label| {
            click_position(app, &ctx, at(output, label), egui::PointerButton::Primary);
        };
        let original = at(&shown, "Amostra da grade");
        let original_header = at(&shown, "A");

        click(&mut app, &shown, "Barra de fórmulas");
        let no_bar = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&no_bar, "fx").is_none());
        assert!(at(&no_bar, "A").y < original_header.y);
        assert!(!app.history.is_dirty());

        click(&mut app, &no_bar, "Títulos");
        let no_headings = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&no_headings, "A").is_none());
        assert!(visible_label(&no_headings, "1").is_none());
        let cell = at(&no_headings, "Amostra da grade");
        assert!(cell.x < original.x && cell.y < original.y);
        assert_eq!(app.drawn_frozen_rows, 1);
        assert_eq!(app.last_drawn_frozen_column, 1);
        click_position(&mut app, &ctx, cell, egui::PointerButton::Primary);
        assert_eq!(app.active, (2, 2));
        frame(&mut app, &ctx, vec![egui::Event::Text("Novo valor".into())]);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Novo valor");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());

        app.tab_request(&ctx, TabRequest::Select(1));
        let other = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&other, "A").is_some());
        assert!(visible_label(&other, "fx").is_none());
        app.tab_request(&ctx, TabRequest::Select(0));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        let restored = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&restored, "A").is_some());
        assert_eq!(app.active, (2, 2));

        frame(
            &mut app,
            &ctx,
            vec![shortcut(
                Key::U,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            )],
        );
        let expanded = frame(&mut app, &ctx, vec![]);
        assert!(app.preferences.formula_bar_visible && app.preferences.formula_expanded);
        assert!(visible_label(&expanded, "fx").is_some());
    }

    #[test]
    fn switching_wide_ribbon_tabs_keeps_formula_bar_and_grid_at_the_same_height() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        for size in [Vec2::new(1024., 700.), Vec2::new(1536., 908.)] {
            app.commands = Commands::Planilha;
            frame_at(&mut app, &ctx, size, vec![]);
            let home = frame_at(&mut app, &ctx, size, vec![]);
            let baseline = ["fx", "A"].map(|label| visible_label(&home, label).unwrap().y);
            for (section, tab) in Commands::SECTIONS {
                app.commands = section;
                let output = frame_at(&mut app, &ctx, size, vec![]);
                if section == Commands::Formulas {
                    assert!(visible_label(&output, "Mostrar fórmulas").is_some());
                }
                for (label, expected) in ["fx", "A"].into_iter().zip(baseline) {
                    let actual = visible_label(&output, label).unwrap().y;
                    assert!((actual - expected).abs() < 0.5, "{tab}: {label}");
                }
            }
        }
    }

    #[test]
    fn grouped_sort_and_undo_refresh_the_visible_rows() {
        use book::{OutlineAction, OutlineAxis, SortDirection, SortKey};
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let book = app.model.as_mut().unwrap();
        book.paste_text(0, (1, 1), "Grupo\nZ2\nZ1\nZ\nA1\nA")
            .unwrap();
        for (first, last) in [(2, 3), (5, 5)] {
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(first, last))
                .unwrap();
        }
        let group = book.workbook.worksheets[0].outline.rows.groups()[0];
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Toggle(group))
            .unwrap();
        let mut target = book
            .sort_target(0, GridRange::between((1, 1), (6, 1)), (1, 1))
            .unwrap();
        target.has_header = true;
        app.sync_hidden_rows();
        assert_eq!(app.hidden_rows, [2, 3]);
        app.apply_sort(
            &ctx,
            target,
            vec![
                SortKey {
                    column: 1,
                    direction: SortDirection::Ascending,
                }
                .into(),
            ],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.hidden_rows, [4, 5]);
        assert!(app.status.contains("classificadas em grupos"));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.hidden_rows, [2, 3]);
    }

    #[test]
    fn sort_dialog_accepts_a_single_row_and_can_restore_it_with_undo() {
        use book::{SortDirection, SortLevel, SortOrder, SortOrientation};
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.model
            .as_mut()
            .unwrap()
            .paste_text(0, (1, 1), "Março\tJaneiro\tFevereiro")
            .unwrap();
        app.open_sort_dialog(&ctx);
        finish_job(&mut app, &ctx);
        let dialog = app.sort_dialog.take().unwrap();
        assert_eq!(dialog.target.orientation, SortOrientation::Columns);
        app.apply_sort(
            &ctx,
            dialog.target,
            vec![SortLevel {
                column: 1,
                order: SortOrder::Value(SortDirection::Ascending),
            }],
        );
        finish_job(&mut app, &ctx);
        let label = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap()
        };
        assert_eq!(label(&app), "Fevereiro");
        assert!(app.status.contains("colunas visíveis classificadas"));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(label(&app), "Março");
    }

    #[test]
    fn subtotal_is_one_history_edit_and_refreshes_the_group_controls() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.model
            .as_mut()
            .unwrap()
            .paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")
            .unwrap();
        app.open_subtotal_dialog(&ctx);
        finish_job(&mut app, &ctx);
        assert!(app.subtotal_dialog.take().is_some());
        app.change_subtotals(
            &ctx,
            subtotal_ui::Action::Apply(
                book::SubtotalOptions {
                    area: GridRange::between((1, 1), (4, 2)),
                    group_by: 1,
                    subgroup_by: None,
                    columns: vec![2],
                    function: book::SubtotalFunction::Sum,
                    summary_below: true,
                    page_break_between_groups: false,
                },
                None,
            ),
        );
        finish_job(&mut app, &ctx);
        assert!(app.status.contains("2 subtotais"));
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .outline
                .rows
                .max_depth(),
            2
        );
        app.open_subtotal_dialog(&ctx);
        finish_job(&mut app, &ctx);
        assert!(app.subtotal_dialog.take().is_some());
        let active = app.active;
        let mut replacement = app
            .model
            .as_ref()
            .unwrap()
            .existing_subtotals(0, active)
            .unwrap()
            .unwrap();
        replacement.function = book::SubtotalFunction::Average;
        app.change_subtotals(&ctx, subtotal_ui::Action::Apply(replacement, Some(active)));
        finish_job(&mut app, &ctx);
        assert!(app.status.contains("total geral substituídos"));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 7, 2)
                .unwrap(),
            "40"
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 7, 2)
                .unwrap(),
            "120"
        );
        app.change_subtotals(&ctx, subtotal_ui::Action::Remove(active));
        finish_job(&mut app, &ctx);
        assert!(app.status.contains("total geral removidos"));
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .outline
                .rows
                .max_depth(),
            0
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 7, 2)
                .unwrap(),
            "120"
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.workbook.worksheets[0].outline.rows.max_depth(), 0);
        assert_eq!(model.get_formatted_cell_value(0, 4, 2).unwrap(), "90");
    }

    #[test]
    fn recalculates_long_arithmetic_formulas_in_operand_order() {
        let mut book = book::blank();
        let terms = 900;
        let formula = format!("=1{}", "+2".repeat(terms));
        book.update_cell_with_formula(0, 1, 1, formula.clone())
            .unwrap();
        book.update_cell_with_formula(0, 1, 2, "=12/3/(1+1)-2^3*2".into())
            .unwrap();
        book.update_cell_with_formula(0, 1, 3, "=1+(5-2)".into())
            .unwrap();
        book.evaluate();
        assert_eq!(
            book.get_formatted_cell_value(0, 1, 1).unwrap(),
            (1 + 2 * terms).to_string()
        );
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), "-14");
        assert_eq!(book.get_localized_cell_content(0, 1, 1).unwrap(), formula);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aritmetica-longa.xlsx");
        book::save(&book, &path).unwrap();
        let (reopened, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(
            reopened.get_localized_cell_content(0, 1, 1).unwrap(),
            formula
        );
        assert_eq!(reopened.get_formatted_cell_value(0, 1, 1).unwrap(), "1801");
        assert_eq!(
            reopened.get_localized_cell_content(0, 1, 3).unwrap(),
            "=1+(5-2)"
        );
    }

    #[test]
    fn expanding_the_formula_bar_keeps_the_draft_and_saves_line_breaks() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        let term = format!(r#"LEN("{}")"#, "x".repeat(200));
        let long_formula = format!("=SUM({})", vec![term; 9].join(","));
        book.update_cell_with_formula(0, 1, 1, long_formula.clone())
            .unwrap();
        book.evaluate();
        app.load(book, "Fórmula longa".into());

        let grid_top = |output: &egui::FullOutput| visible_label(output, "A").unwrap().y;
        let toggle = || shortcut(Key::U, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        let collapsed = grid_top(&frame(&mut app, &ctx, vec![]));
        let expanded = frame(&mut app, &ctx, vec![toggle()]);
        assert!(app.preferences.formula_expanded && grid_top(&expanded) >= collapsed + 30.);
        assert_eq!(app.input, long_formula);

        app.select_cell((1, 2), false);
        app.load_active();
        let formula_id = egui::Id::new("formula_bar_input");
        ctx.memory_mut(|memory| memory.request_focus(formula_id));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Primeira linha".into())],
        );
        assert!(app.cell_editor.as_ref().unwrap().from_bar);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::ALT)],
        );
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Segunda linha".into())],
        );
        let expected = "Primeira linha\nSegunda linha";
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, expected);
        let grip = ctx
            .read_response(egui::Id::new("formula_bar_resize"))
            .unwrap()
            .rect
            .center();
        let moved = grip + Vec2::new(0., 58.);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(grip)]);
        frame(&mut app, &ctx, vec![button(grip, true)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(moved)]);
        let taller = frame(&mut app, &ctx, vec![button(moved, false)]);
        let taller_top = grid_top(&taller);
        assert!(
            taller_top >= grid_top(&expanded) + 53.,
            "height {}, grid {} -> {}",
            app.preferences.formula_height,
            grid_top(&expanded),
            taller_top
        );
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, expected);
        let shrunk = frame(&mut app, &ctx, vec![toggle()]);
        assert!(!app.preferences.formula_expanded && (grid_top(&shrunk) - collapsed).abs() < 1.);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, expected);
        let expanded_again = frame(&mut app, &ctx, vec![toggle()]);
        assert!((grid_top(&expanded_again) - taller_top).abs() < 1.);
        frame(&mut app, &ctx, vec![]);
        let grip = ctx
            .read_response(egui::Id::new("formula_bar_resize"))
            .unwrap()
            .rect
            .center();
        let end = grip + Vec2::new(0., 24.);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(grip),
                button(grip, true),
                egui::Event::PointerMoved(end),
                button(end, false),
            ],
        );
        assert_eq!(
            app.preferences.formula_height,
            FORMULA_BAR_DEFAULT_HEIGHT + 58. + 24.
        );
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, expected);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        assert_eq!(app.active, (2, 2));
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), expected);

        ctx.memory_mut(|memory| memory.request_focus(formula_id));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Rascunho temporário".into())],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 2)
                .unwrap(),
            ""
        );
    }

    #[test]
    fn formula_bar_function_button_inserts_a_formula_at_the_active_cell() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.select_cell((4, 6), false);
        app.load_active();
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let function = visible_label(&output, "fx").unwrap();
        click_position(&mut app, &ctx, function, egui::PointerButton::Primary);
        let menu = frame(&mut app, &ctx, vec![]);
        let sum = visible_label(&menu, "Soma").unwrap();
        click_position(&mut app, &ctx, sum, egui::PointerButton::Primary);
        let editor = app.cell_editor.as_ref().unwrap();
        assert_eq!(editor.origin.cell, (4, 6));
        assert_eq!(editor.draft, "=SUM(");
    }

    #[test]
    fn home_font_menu_updates_the_cell_and_undo_restores_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame(&mut app, &ctx, vec![]);
        let home = frame(&mut app, &ctx, vec![]);
        let source = visible_label(&home, "Segoe UI").unwrap();
        click_position(&mut app, &ctx, source, egui::PointerButton::Primary);
        let menu = frame(&mut app, &ctx, vec![]);
        let choice = visible_label(&menu, "Consolas").unwrap();
        click_position(&mut app, &ctx, choice, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let style = app
            .model
            .as_ref()
            .unwrap()
            .get_style_for_cell(0, 1, 1)
            .unwrap();
        assert_eq!(style.font.name, "Consolas");
        assert_eq!(style.font.family, 3);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        let style = app
            .model
            .as_ref()
            .unwrap()
            .get_style_for_cell(0, 1, 1)
            .unwrap();
        assert_eq!(style.font.name, "Segoe UI");
        assert_eq!(style.font.sz, 11);
    }

    #[test]
    fn compact_workspace_scrollbar_moves_the_grid_when_many_tabs_are_present() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        for name in [
            "Acompanhamento mensal",
            "Resumo de operações",
            "Registros por região",
            "Projeções trimestrais",
        ] {
            book.add_sheet(name).unwrap();
        }
        app.load(book, "Planilhas".into());
        let size = Vec2::new(620., 460.);
        frame_at(&mut app, &ctx, size, vec![]);
        let output = frame_at(&mut app, &ctx, size, vec![]);
        let tab = visible_label(&output, "Planilha1").unwrap();
        let pos = egui::pos2(594., tab.y);
        for pressed in [true, false] {
            frame_at(
                &mut app,
                &ctx,
                size,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.first_col > 1);
        assert!(app.last_drawn_column >= app.first_col);
    }

    #[cfg(windows)]
    #[test]
    fn caption_buttons_emit_the_corresponding_window_commands() {
        use egui::ViewportCommand;

        for (inset, maximized, expected) in [
            (120., false, ViewportCommand::Minimized(true)),
            (76., false, ViewportCommand::Maximized(true)),
            (76., true, ViewportCommand::Maximized(false)),
            (32., false, ViewportCommand::Close),
        ] {
            let ctx = egui::Context::default();
            let mut app = App::new(&ctx, None, None);
            let size = Vec2::new(1120., 720.);
            let position = egui::pos2(size.x - inset, 21.);
            let mut frame = |events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .maximized = Some(maximized);
                ctx.run(input, |ctx| app.update_view(ctx))
            };
            frame(vec![]);
            frame(vec![egui::Event::PointerMoved(position)]);
            for pressed in [true, false] {
                let output = frame(vec![egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
                if !pressed {
                    assert!(
                        output.viewport_output[&egui::ViewportId::ROOT]
                            .commands
                            .contains(&expected)
                    );
                }
            }
        }
    }

    #[test]
    fn caption_close_uses_the_workbook_confirmation() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.history.record(None);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            app.request_window_close(ctx)
        });
        assert!(matches!(
            app.pending_transition,
            Some(WorkbookTransition::Close)
        ));
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
    }

    #[test]
    fn closing_with_a_cell_draft_can_cancel_or_save_before_closing() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Rascunho.xlsx");
        book::save(&book::blank(), &path).unwrap();
        app.open(ctx.clone(), path.clone());
        finish_job(&mut app, &ctx);
        app.begin_cell_editor(&ctx, EditorStart::Typed("Rascunho preservado".into()));

        app.request_window_close(&ctx);
        frame(&mut app, &ctx, vec![]);
        let prompt = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&prompt, "Cancelar").unwrap(),
            egui::PointerButton::Primary,
        );
        assert!(!app.allow_close && app.pending_transition.is_none());
        assert_eq!(
            app.cell_editor.as_ref().unwrap().draft,
            "Rascunho preservado"
        );

        app.request_window_close(&ctx);
        frame(&mut app, &ctx, vec![]);
        let prompt = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&prompt, "Salvar").unwrap(),
            egui::PointerButton::Primary,
        );
        assert!(!app.allow_close);
        assert!(app.saving_workbook.is_some());
        finish_job(&mut app, &ctx);
        assert!(app.allow_close);
        assert!(!app.history.is_dirty());
        let reopened = book::open(&path).unwrap().0;
        assert_eq!(
            reopened.get_formatted_cell_value(0, 1, 1).unwrap(),
            "Rascunho preservado"
        );
    }

    #[test]
    fn closing_with_a_validation_warning_requires_a_decision_before_saving() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Validação.xlsx");
        let mut book = book::blank();
        book.edit_validation_list(
            0,
            GridRange::between((1, 1), (1, 1)),
            Some(book::ListSettings {
                origin: book::ListOrigin::Values(vec!["SIM".into(), "NÃO".into()]),
                allow_blank: true,
                show_dropdown: true,
                alert: book::ListAlert::Warning,
            }),
        )
        .unwrap();
        book::save(&book, &path).unwrap();
        app.open(ctx.clone(), path.clone());
        finish_job(&mut app, &ctx);

        for decision in ["Cancelar", "Manter valor"] {
            app.begin_cell_editor(&ctx, EditorStart::Typed("Talvez".into()));
            app.request_window_close(&ctx);
            frame(&mut app, &ctx, vec![]);
            let close = frame(&mut app, &ctx, vec![]);
            click_position(
                &mut app,
                &ctx,
                visible_label(&close, "Salvar").unwrap(),
                egui::PointerButton::Primary,
            );
            assert!(app.validation_confirmation.is_some());
            assert!(!app.allow_close && app.task.is_none());
            frame(&mut app, &ctx, vec![]);
            let warning = frame(&mut app, &ctx, vec![]);
            click_position(
                &mut app,
                &ctx,
                visible_label(&warning, decision).unwrap(),
                egui::PointerButton::Primary,
            );
            let accepted = decision == "Manter valor";
            if accepted {
                finish_job(&mut app, &ctx);
            } else {
                assert!(app.task.is_none() && app.validation_confirmation.is_none());
            }
            assert_eq!(app.allow_close, accepted);
            let saved = book::open(&path).unwrap().0;
            assert_eq!(
                saved.get_formatted_cell_value(0, 1, 1).unwrap(),
                if accepted { "Talvez" } else { "" }
            );
        }
    }

    #[test]
    fn only_successful_file_operations_add_to_recent_workbooks() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("Origem.xlsx");
        let second = dir.path().join("Cópia.xlsx");
        book::save(&book::blank(), &first).unwrap();

        app.open(ctx.clone(), first.clone());
        finish_job(&mut app, &ctx);
        assert_eq!(app.recent_files, [first.clone()]);

        app.open(ctx.clone(), dir.path().join("Ausente.xlsx"));
        finish_job(&mut app, &ctx);
        assert_eq!(app.recent_files, [first.clone()]);
        assert_eq!(app.file.as_ref(), Some(&first));

        app.save_path(&ctx, second.clone());
        finish_job(&mut app, &ctx);
        assert_eq!(app.recent_files, [second, first]);
    }

    #[test]
    fn replacing_the_workbook_waits_for_save_and_keeps_it_open_after_a_conflict() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("Origem.xlsx");
        let second = dir.path().join("Destino.xlsx");
        book::save(&book::blank(), &first).unwrap();
        book::save(&book::blank(), &second).unwrap();
        app.open(ctx.clone(), first.clone());
        finish_job(&mut app, &ctx);

        let save_from_prompt = |app: &mut App, source| {
            app.replace_book(&ctx, source);
            frame(app, &ctx, vec![]);
            let prompt = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&prompt, "Salvar").unwrap(),
                egui::PointerButton::Primary,
            );
        };
        assert!(app.edit_cell("Salvo na primeira pasta".into()));
        save_from_prompt(&mut app, BookSource::File(second.clone()));
        assert_eq!(app.file.as_ref(), Some(&first));
        finish_job(&mut app, &ctx);
        assert_eq!(app.file.as_ref(), Some(&second));
        let get_a1 = |book: &Book| book.get_formatted_cell_value(0, 1, 1).unwrap();
        assert_eq!(
            get_a1(&book::open(&first).unwrap().0),
            "Salvo na primeira pasta"
        );

        let mut changed = book::blank();
        changed.paste_text(0, (1, 1), "Alteração externa").unwrap();
        book::save(&changed, &second).unwrap();
        assert!(app.edit_cell("Edição local pendente".into()));
        save_from_prompt(&mut app, BookSource::Blank);
        finish_job(&mut app, &ctx);
        assert_eq!(app.file.as_ref(), Some(&second));
        assert!(app.pending_transition.is_none() && app.history.is_dirty());
        assert!(app.status.contains("Salvar como (F12)"));
        assert_eq!(get_a1(app.model.as_ref().unwrap()), "Edição local pendente");
        assert_eq!(get_a1(&book::open(&second).unwrap().0), "Alteração externa");
    }

    #[test]
    fn advanced_filter_ribbon_opens_the_dialog_and_filters_the_grid() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (5, 1), "Nome\tValor\nAna\t40\nBia\t80\nCaio\t120")
            .unwrap();
        model.paste_text(0, (1, 5), "Valor\n>=80").unwrap();
        app.load(model, "Exemplo".into());
        app.go_to("A5").unwrap();
        for label in ["Dados", "Filtrar", "Filtro Avançado…"] {
            let output = frame(&mut app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(&mut app, &ctx, pos, egui::PointerButton::Primary);
        }
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("advanced_filter_criteria")));
        let output = frame(&mut app, &ctx, vec![egui::Event::Text("E1:E2".into())]);
        let apply = visible_label(&output, "Aplicar filtro avançado").unwrap();
        click_position(&mut app, &ctx, apply, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.saved_view(0).unwrap().1, [7, 8]);
        assert!(model.is_row_hidden(0, 6).unwrap());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(!app.model.as_ref().unwrap().is_row_hidden(0, 6).unwrap());
    }

    #[test]
    fn active_filter_menu_navigates_to_the_requested_area_and_clears_only_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for (row, column, name, text) in [
            (1, 1, Some("TabelaA"), "ID\tStatus\n1\tSIM\n2\tNÃO"),
            (1, 5, Some("TabelaB"), "ID\tStatus\n3\tNÃO\n4\tSIM"),
            (8, 1, None, "ID\tStatus\n5\tSIM\n6\tNÃO"),
        ] {
            model.paste_text(0, (row, column), text).unwrap();
            let range = GridRange::between((row, column), (row + 2, column + 1));
            if let Some(name) = name {
                model.create_table(0, range, name, true).unwrap();
            } else {
                model.edit_toggle_range_auto_filter(0, range).unwrap();
            }
            let target = model.filter_target(0, row, column + 1).unwrap();
            model
                .apply_filter_values(target, vec!["SIM".into()])
                .unwrap();
        }
        app.load(model, "Exemplo".into());
        app.go_to("J1").unwrap();
        for label in ["Dados", "Filtrar", "Filtros ativos"] {
            let output = frame(&mut app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(&mut app, &ctx, pos, egui::PointerButton::Primary);
        }
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "TabelaA · A1:B3").is_some());
        assert!(visible_label(&output, "AutoFiltro · A8:B10").is_some());
        let target = visible_label(&output, "TabelaB · E1:F3").unwrap();
        click_position(&mut app, &ctx, target, egui::PointerButton::Primary);
        assert_eq!(app.active, (1, 6));
        let output = frame(&mut app, &ctx, vec![]);
        let clear = visible_label(&output, "Limpar filtro").unwrap();
        click_position(&mut app, &ctx, clear, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let book = app.model.as_ref().unwrap();
        let areas = book.active_filter_areas(0);
        assert_eq!(
            areas.iter().map(|area| area.table).collect::<Vec<_>>(),
            [Some("TabelaA"), None]
        );
    }

    #[test]
    fn collapsed_ribbon_opens_over_the_grid_and_closes_without_moving_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 8, 2, "Janeiro").unwrap();
        app.load(model, "Exemplo".into());
        app.ribbon = Ribbon::Collapsed;
        let collapsed = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&collapsed, "Excluir linhas visíveis").is_none());
        let january = visible_label(&collapsed, "Janeiro").unwrap();
        click_position(
            &mut app,
            &ctx,
            visible_label(&collapsed, "Dados").unwrap(),
            egui::PointerButton::Primary,
        );
        assert!(app.ribbon == Ribbon::Temporary);
        let temporary = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&temporary, "Excluir linhas visíveis").is_some());
        assert_eq!(visible_label(&temporary, "Janeiro"), Some(january));
        assert!(temporary.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect)
                if (70. ..=74.).contains(&rect.rect.top())
                   && rect.rect.width() >= 1118.
                   && rect.rect.bottom() > 130.)
        }));
        click_position(
            &mut app,
            &ctx,
            egui::pos2(1060., 130.),
            egui::PointerButton::Primary,
        );
        assert!(app.ribbon == Ribbon::Temporary);
        assert_eq!(app.active, (1, 1));
        click_position(&mut app, &ctx, january, egui::PointerButton::Primary);
        assert!(app.ribbon == Ribbon::Collapsed);
        assert_eq!(app.active, (8, 2));
        assert_eq!(app.input, "Janeiro");
    }

    #[test]
    fn clearing_the_sheet_filters_preserves_other_sheets_and_undo_restores_one_state() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tEstado\nM1\tNAO\nM2\tSIM\nM3\tNAO\nM4\tSIM\nM5\tNAO\nM6\tSIM",
            )
            .unwrap();
        model.paste_text(
            0, (1, 5), "Chave\tSituação\nC1\tINATIVO\nC2\tATIVO\nC3\tATIVO\nC4\tINATIVO\nC5\tINATIVO\nC6\tATIVO",
        ).unwrap();
        model
            .paste_text(
                0,
                (10, 8),
                "Registro\tAtivo\nR1\tSim\nR2\tNao\nR3\tSim\nR4\tNao",
            )
            .unwrap();
        for (area, name) in [
            (GridRange::between((1, 1), (7, 2)), "Origem"),
            (GridRange::between((1, 5), (7, 6)), "Conferencia"),
        ] {
            model.create_table(0, area, name, true).unwrap();
        }
        let range = GridRange::between((10, 8), (14, 9));
        model.edit_toggle_range_auto_filter(0, range).unwrap();
        model.set_row_hidden(0, 20, true).unwrap();
        model
            .update_cell_with_formula(0, 1, 4, "=SUBTOTAL(103;A2:A7)".into())
            .unwrap();
        model
            .update_cell_with_formula(0, 10, 4, "=SUBTOTAL(103;H11:H14)".into())
            .unwrap();
        model.evaluate();
        for (row, column, value) in [(1, 2, "NAO"), (1, 6, "ATIVO"), (10, 9, "Sim")] {
            let target = model.filter_target(0, row, column).unwrap();
            model
                .apply_filter_values(target, vec![value.into()])
                .unwrap();
        }
        model.add_sheet("Outra aba").unwrap();
        model.paste_text(1, (1, 1), "Estado\nSim\nNao").unwrap();
        model
            .edit_toggle_range_auto_filter(1, GridRange::between((1, 1), (3, 1)))
            .unwrap();
        let target = model.filter_target(1, 1, 1).unwrap();
        model
            .apply_filter_values(target, vec!["Sim".into()])
            .unwrap();
        app.load(model, "Exemplo".into());
        app.select_cell((16, 4), false);

        let verify = |app: &App, cleared: bool| {
            let book = app.model.as_ref().unwrap();
            let hidden: Vec<_> = (2..=20)
                .filter(|&row| book.is_row_hidden(0, row).unwrap())
                .collect();
            let expected: &[i32] = if cleared {
                &[20]
            } else {
                &[2, 5, 6, 12, 14, 20]
            };
            assert_eq!(hidden, expected);
            assert_eq!(book.has_active_filters(0), !cleared);
            assert_eq!(
                book.active_filter_areas(0).len(),
                if cleared { 0 } else { 3 }
            );
            for (row, col) in [(1, 2), (1, 6), (10, 9)] {
                assert!(book.has_filter_arrow(0, row, col));
            }
            assert!(book.has_active_filters(1) && book.is_row_hidden(1, 3).unwrap());
            assert_eq!(
                book.get_formatted_cell_value(0, 1, 4).unwrap(),
                if cleared { "6" } else { "3" }
            );
            assert_eq!(
                book.get_formatted_cell_value(0, 10, 4).unwrap(),
                if cleared { "4" } else { "2" }
            );
        };
        verify(&app, false);
        app.clear_sheet_filters(&ctx);
        finish_job(&mut app, &ctx);
        verify(&app, true);
        assert_eq!(app.active, (16, 4));
        assert_eq!(app.history.undo.len(), 1);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        verify(&app, false);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        verify(&app, true);
    }

    #[test]
    fn table_autofilter_shortcut_removes_and_restores_the_table_arrows() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        let area = GridRange::between((1, 1), (3, 2));
        model
            .paste_text(0, (1, 1), "ID\tEstado\n1\tSim\n2\tNão")
            .unwrap();
        model.create_table(0, area, "Registros", true).unwrap();
        model.edit_filter_by_cell(0, 2, 2).unwrap();
        app.load(model, "Registros".into());
        frame(&mut app, &ctx, vec![]);
        let toggle = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        frame(&mut app, &ctx, vec![shortcut(Key::L, toggle)]);
        finish_job(&mut app, &ctx);
        assert!(!app.model.as_ref().unwrap().has_filter_arrow(0, 1, 2));
        assert!(app.hidden_rows.is_empty());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert!(app.model.as_ref().unwrap().has_filter_arrow(0, 1, 2));
        assert_eq!(app.hidden_rows, [3]);
    }

    #[test]
    fn range_autofilter_shortcut_displays_a_working_header_arrow() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "ID\tEstado\n101\tApagar\n102\tPreservar")
            .unwrap();
        let width = model.get_column_width(0, 2).unwrap() as f32;
        app.load(model, "Registros".into());
        frame(&mut app, &ctx, vec![]);
        let keys = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        frame(&mut app, &ctx, vec![shortcut(Key::L, keys)]);
        finish_job(&mut app, &ctx);
        assert!(app.model.as_ref().unwrap().has_filter_arrow(0, 1, 2));
        assert!(app.hidden_rows.is_empty());
        let output = frame(&mut app, &ctx, vec![]);
        let col = visible_label(&output, "B").unwrap();
        let header = visible_label(&output, "Estado").unwrap();
        let arrow = egui::pos2(col.x + width / 2. - 10., header.y);
        click_position(&mut app, &ctx, arrow, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let opened = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&opened, "B · Estado").is_some());
        assert!(visible_label(&opened, "Condições…").is_some());
        assert_eq!(app.picker.take().unwrap().picker.target.column, 2);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        assert!(app.picker.is_some());
    }

    #[test]
    fn header_menu_clears_only_its_column_and_sorts_the_remaining_visible_rows() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(
                0,
                (1, 1),
                "Nome\tÁrea\nBeta\tNorte\nSul\tSul\nGama\tNorte\nAlfa\tNorte",
            )
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 1), (5, 2)), "Registros", true)
            .unwrap();
        for (column, choice) in [(2, "Norte"), (1, "Beta")] {
            let target = model.filter_target(0, 1, column).unwrap();
            model
                .apply_filter_values(target, vec![choice.into()])
                .unwrap();
        }
        app.load(model, "Registros filtrados".into());
        frame(&mut app, &ctx, vec![]);
        for action in ["Limpar filtro", "Ordem crescente"] {
            app.select_cell((1, 1), false);
            app.load_active();
            frame(
                &mut app,
                &ctx,
                vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
            );
            finish_job(&mut app, &ctx);
            let output = frame(&mut app, &ctx, vec![]);
            click_position(
                &mut app,
                &ctx,
                visible_label(&output, action).unwrap(),
                egui::PointerButton::Primary,
            );
            assert!(app.picker.is_none());
            finish_job(&mut app, &ctx);
            assert_eq!(app.hidden_rows, [3]);
        }
        let names = |app: &App| {
            let model = app.model.as_ref().unwrap();
            (1..=5)
                .map(|row| model.get_formatted_cell_value(0, row, 1).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&app), ["Nome", "Alfa", "Sul", "Beta", "Gama"]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(names(&app), ["Nome", "Beta", "Sul", "Gama", "Alfa"]);
        app.select_cell((1, 1), false);
        app.load_active();
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            egui::pos2(1050., 500.),
            egui::PointerButton::Primary,
        );
        assert!(app.picker.is_none());
        assert_eq!(app.hidden_rows, [3]);
    }

    #[test]
    fn filter_popup_fits_near_the_right_edge_and_escape_discards_the_draft() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(0, (1, 7), "Status\nRevisar\nManter")
            .unwrap();
        model
            .edit_toggle_auto_filter(0, GridRange::between((1, 7), (3, 7)))
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((1, 7), false);
        app.load_active();
        let size = Vec2::new(620., 460.);
        frame_at(&mut app, &ctx, size, vec![]);
        frame_at(
            &mut app,
            &ctx,
            size,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        frame_at(&mut app, &ctx, size, vec![]);
        let output = frame_at(&mut app, &ctx, size, vec![]);
        let menu = ctx
            .memory(|mem| mem.area_rect(egui::Id::new("column_filter_popup")))
            .unwrap();
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(menu));
        assert!(visible_label(&output, "G · Status").is_some());
        assert!(visible_label(&output, "Aplicar filtro").is_some());
        assert!(menu.bottom() < visible_label(&output, "Status").unwrap().y);
        assert!(app.picker.as_ref().unwrap().was_anchored);
        app.picker.as_mut().unwrap().picker.set_matches(false);
        frame_at(
            &mut app,
            &ctx,
            size,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.picker.is_none());
        assert!(app.hidden_rows.is_empty());
    }

    #[test]
    fn filter_keyboard_scrolls_to_a_value_and_applies_only_that_row() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        let data = std::iter::once("Estado".to_owned())
            .chain((1..=40).map(|index| format!("Valor {index:02}")))
            .collect::<Vec<_>>()
            .join("\n");
        model.paste_text(0, (1, 2), &data).unwrap();
        model
            .edit_toggle_auto_filter(0, GridRange::between((1, 2), (41, 2)))
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((1, 2), false);
        app.load_active();
        frame(&mut app, &ctx, vec![]);
        let press =
            |app: &mut App, key, modifiers| frame(app, &ctx, vec![shortcut(key, modifiers)]);
        press(&mut app, Key::ArrowDown, egui::Modifiers::ALT);
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("Valor 40".into())]);
        assert_eq!(app.picker.as_ref().unwrap().picker.counts(), (1, 1));
        press(&mut app, Key::Escape, egui::Modifiers::NONE);
        assert!(app.picker.is_none());
        assert!(app.hidden_rows.is_empty());

        press(&mut app, Key::ArrowDown, egui::Modifiers::ALT);
        finish_job(&mut app, &ctx);
        let menu = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&menu, "Valor 40").is_none());
        press(&mut app, Key::ArrowDown, egui::Modifiers::NONE);
        press(&mut app, Key::Space, egui::Modifiers::NONE);
        assert_eq!(app.picker.as_ref().unwrap().picker.counts(), (0, 40));
        press(&mut app, Key::End, egui::Modifiers::NONE);
        let menu = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&menu, "Valor 40").is_some());
        press(&mut app, Key::Space, egui::Modifiers::NONE);
        assert_eq!(app.picker.as_ref().unwrap().picker.counts(), (1, 40));
        press(&mut app, Key::Enter, egui::Modifiers::NONE);
        assert!(app.picker.is_none());
        finish_job(&mut app, &ctx);
        assert!(app.hidden_rows.iter().copied().eq(2..41));
    }

    #[test]
    fn right_click_filters_by_the_clicked_cell_and_undo_restores_visibilities() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tEstado\n101\tApagar\n102\tPreservar\n103\tApagar",
            )
            .unwrap();
        app.load(model, "Registros".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Preservar").unwrap(),
            egui::PointerButton::Secondary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        let action = visible_label(&menu, "Filtrar pelo valor desta célula").unwrap();
        click_position(&mut app, &ctx, action, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        assert_eq!(app.hidden_rows, [2, 4]);
        assert_eq!(app.filter.as_ref().unwrap().1, [3]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(app.hidden_rows.is_empty());
    }

    #[test]
    fn filter_search_applies_checked_results_and_can_add_to_the_existing_filter() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(
                0,
                (1, 1),
                "Nome\tÁrea\nAlfa\tNorte\nBeta\tNorte\nAlfa\tSul\nAlfarede\tNorte\nGama\tNorte",
            )
            .unwrap();
        let target = model.filter_target(0, 1, 2).unwrap();
        model
            .apply_filter_values(target, vec!["Norte".into()])
            .unwrap();
        app.load(model, "Planilha filtrada".into());
        for (query, excluded, added, expected) in [
            ("*lf?", Some("Alfarede"), false, vec![2]),
            ("bet?", None, true, vec![2, 3]),
        ] {
            app.select_cell((1, 1), false);
            app.load_active();
            app.load_filter_values(&ctx, false);
            finish_job(&mut app, &ctx);
            let dialog = frame(&mut app, &ctx, vec![]);
            let search = visible_label(&dialog, "Buscar valores").unwrap();
            click_position(&mut app, &ctx, search, egui::PointerButton::Primary);
            frame(&mut app, &ctx, vec![egui::Event::Text(query.into())]);
            let results = frame(&mut app, &ctx, vec![]);
            assert!(visible_label(&results, "Selecionar todos os resultados").is_some());
            if let Some(excluded) = excluded {
                assert_eq!(app.picker.as_ref().unwrap().picker.counts(), (2, 2));
                let position = results
                    .shapes
                    .iter()
                    .rev()
                    .find_map(|shape| {
                        let egui::Shape::Text(text) = &shape.shape else {
                            return None;
                        };
                        let bounds = egui::Rect::from_min_size(text.pos, text.galley.size());
                        (text.galley.job.text == excluded && shape.clip_rect.contains_rect(bounds))
                            .then_some(bounds.center())
                    })
                    .expect("filter result checkbox must be visible");
                click_position(&mut app, &ctx, position, egui::PointerButton::Primary);
                let dialog = frame(&mut app, &ctx, vec![]);
                assert_eq!(
                    app.picker
                        .as_ref()
                        .unwrap_or_else(|| panic!(
                            "filter dialog closed at {position:?}; pending work: {}",
                            app.task.is_some()
                        ))
                        .picker
                        .counts(),
                    (1, 2)
                );
                click_position(
                    &mut app,
                    &ctx,
                    visible_label(&dialog, "Aplicar filtro").unwrap(),
                    egui::PointerButton::Primary,
                );
            } else if added {
                let label =
                    visible_label(&results, "Adicionar resultados ao filtro atual").unwrap();
                click_position(&mut app, &ctx, label, egui::PointerButton::Primary);
                let dialog = frame(&mut app, &ctx, vec![]);
                click_position(
                    &mut app,
                    &ctx,
                    visible_label(&dialog, query).unwrap(),
                    egui::PointerButton::Primary,
                );
                frame(
                    &mut app,
                    &ctx,
                    vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
                );
            }
            finish_job(&mut app, &ctx);
            assert_eq!(app.filter.as_ref().unwrap().1, expected);
        }
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
    }

    #[test]
    fn ribbon_and_grid_copy_only_visible_cells_without_changing_the_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(
                0,
                (1, 1),
                "Nome\tInterno\tEstado\nLia\tA\tAberto\nPaulo\tB\tFechado\nRui\tC\tAberto",
            )
            .unwrap();
        model.set_column_hidden(0, 2, true).unwrap();
        model.set_row_hidden(0, 3, true).unwrap();
        app.load(model, "Exemplo".into());
        app.select_cell((4, 3), true);
        app.load_active();
        let selection = app.selection();
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            frame(&mut app, &ctx, vec![]);
            let output = frame(&mut app, &ctx, vec![]);
            let anchor = match button {
                egui::PointerButton::Primary => {
                    visible_label(&output, "Copiar").unwrap() + Vec2::new(0., 25.)
                }
                _ => visible_label(&output, "Lia").unwrap(),
            };
            click_position(&mut app, &ctx, anchor, button);
            let menu = frame(&mut app, &ctx, vec![]);
            click_position(
                &mut app,
                &ctx,
                visible_label(&menu, "Copiar somente células visíveis").unwrap(),
                egui::PointerButton::Primary,
            );
            let finished = app
                .task
                .take()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let Finished::Copied(model, result) = finished else {
                panic!("Cópia não iniciada")
            };
            assert_eq!(
                result.unwrap().text,
                "Nome\tEstado\r\nLia\tAberto\r\nRui\tAberto\r\n"
            );
            assert_eq!(app.selection(), selection);
            app.model = Some(model);
        }
    }

    #[test]
    fn grid_context_menu_and_data_ribbon_confirm_the_same_filtered_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tStatus\n101\tApagar\n102\tManter\n103\tApagar\n104\tApagar",
            )
            .unwrap();
        let target = model.filter_target(0, 1, 2).unwrap();
        model
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap();
        app.load(model, "Registros filtrados".into());
        app.commands = Commands::Dados;
        app.select_cell((4, 1), false);
        app.select_cell((5, 2), true);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let label = "Excluir linhas visíveis";
        let delete = visible_label(&output, label).unwrap();
        let count = visible_label(&output, "3 linhas visíveis").unwrap();
        assert!(count.x > delete.x);
        click_position(&mut app, &ctx, delete, egui::PointerButton::Primary);
        let expected = app.delete_dialog.take().unwrap();
        assert_eq!(expected.selected, DeletionRows::Span(1..3));

        app.commands = Commands::Planilha;
        frame(&mut app, &ctx, vec![]);
        let home = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&home, "Excluir").unwrap(),
            egui::PointerButton::Primary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Excluir linhas visíveis…").unwrap(),
            egui::PointerButton::Primary,
        );
        let home_delete = app.delete_dialog.take().unwrap();
        assert_eq!(home_delete.selected, expected.selected);
        assert!(home_delete.scope == expected.scope);

        app.commands = Commands::Dados;
        app.ribbon = Ribbon::Temporary;
        frame(&mut app, &ctx, vec![]);
        let temporary = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&temporary, label).unwrap(),
            egui::PointerButton::Primary,
        );
        assert_eq!(
            app.delete_dialog.take().unwrap().selected,
            expected.selected
        );

        app.ribbon = Ribbon::Expanded;
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "103").unwrap(),
            egui::PointerButton::Secondary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, label).unwrap(),
            egui::PointerButton::Primary,
        );
        let actual = app.delete_dialog.take().unwrap();
        assert_eq!(actual.selected, expected.selected);
        assert!(actual.scope == expected.scope);
        assert_eq!(actual.selection_only, expected.selection_only);
        assert_eq!(actual.keep_filter, expected.keep_filter);
        assert_eq!(app.active, (4, 1));
        assert_eq!(app.selection_end, (5, 2));
    }

    #[test]
    fn home_ribbon_cell_menus_insert_rows_and_open_cell_formatting() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 2, 1, "Registro").unwrap();
        app.load(model, "Registros".into());
        app.select_cell((2, 1), false);

        frame(&mut app, &ctx, vec![]);
        let home = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&home, "Inserir").unwrap(),
            egui::PointerButton::Primary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Inserir linhas acima").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "");
        assert_eq!(model.get_formatted_cell_value(0, 3, 1).unwrap(), "Registro");

        let home = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&home, "Formatar").unwrap(),
            egui::PointerButton::Primary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Formatar células…").unwrap(),
            egui::PointerButton::Primary,
        );
        assert!(app.format_dialog.is_some());
    }

    #[test]
    fn error_checking_ribbon_marks_formulas_and_can_ignore_and_restore_them() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "0\t=1/A1\t9\t=B1*2").unwrap();
        app.load(book, "Verificação".into());
        app.commands = Commands::Formulas;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
        };
        let count_markers = |output: &egui::FullOutput| {
            output.shapes.iter().filter(|shape| {
            matches!(&shape.shape, egui::Shape::Path(path) if path.fill == formula_errors_ui::MARKER)
        }).count()
        };
        assert_eq!(count_markers(&frame(&mut app, &ctx, vec![])), 2);
        click(&mut app, "Verificar erros…");
        finish_job(&mut app, &ctx);
        assert_eq!(app.active, (1, 2));
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Planilha1!B1").is_some());
        click(&mut app, "Próximo");
        assert_eq!(app.active, (1, 4));
        click(&mut app, "Anterior");
        click(&mut app, "Ignorar erro");
        assert_eq!(app.active, (1, 4));
        assert_eq!(count_markers(&frame(&mut app, &ctx, vec![])), 1);
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .formula_error_at(0, 1, 2)
                .is_some()
        );
        click(&mut app, "Restaurar erros de fórmula ignorados");
        finish_job(&mut app, &ctx);
        assert_eq!(count_markers(&frame(&mut app, &ctx, vec![])), 2);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(count_markers(&frame(&mut app, &ctx, vec![])), 1);
    }

    #[test]
    fn text_export_menu_writes_the_current_filter_without_changing_the_workbook() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "Estado\tValor\nNÃO\t7\nSIM\t8")
            .unwrap();
        let area = GridRange::between((1, 1), (3, 2));
        book.create_table(0, area, "Registros", true).unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        book.apply_filter_values(target, vec!["NÃO".into()])
            .unwrap();
        app.load(book, "Exportação".into());
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        click(&mut app, "Arquivo");
        click(&mut app, "Exportar texto/CSV…");
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Somente linhas e colunas visíveis").is_some());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("visiveis.csv");
        app.start_text_export(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        assert!(app.text_export_dialog.is_none());
        assert!(app.status.starts_with("2 linhas × 2 colunas exportadas"));
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "\u{feff}Estado;Valor\r\nNÃO;7\r\n"
        );
        assert!(app.model.as_ref().unwrap().has_active_filters(0));
        assert!(!app.history.is_dirty());
        assert!(app.file.is_none());
    }

    #[test]
    fn text_import_preview_creates_a_filterable_tab_and_supports_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Lançamentos.csv");
        std::fs::write(
            &path,
            "Id;Nome;Valor;Data\n0007;Ana;12,50;02/12/2026\n0008;Bia;20,00;03/12/2026\n",
        )
        .unwrap();
        app.commands = Commands::Dados;
        frame(&mut app, &ctx, vec![]);
        let ribbon = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&ribbon, "De Texto/CSV…").is_some());
        app.start_text_import(&ctx, path);
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let preview = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&preview, "0007").is_some());
        let load = visible_label(&preview, "Carregar em nova aba").unwrap();
        click_position(&mut app, &ctx, load, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 1);
        assert!(app.text_import_dialog.is_none());
        assert!(app.status.starts_with("2 registros importados"));
        let imported = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&imported, "02/12/2026").is_some());
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.workbook.worksheet(1).unwrap().name, "Lançamentos");
        assert_eq!(book.get_formatted_cell_value(1, 2, 1).unwrap(), "0007");
        assert!(book.filter_target(1, 1, 2).is_ok());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 0);
        assert_eq!(app.model.as_ref().unwrap().workbook.worksheets.len(), 1);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 1);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(1, 3, 2)
                .unwrap(),
            "Bia"
        );
    }

    #[test]
    fn calculation_ribbon_and_shortcuts_defer_updates_until_requested() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "2\t=A1*3").unwrap();
        book.paste_text(1, (1, 1), "3\t=A1*5").unwrap();
        app.load(book, "Cálculo".into());
        app.commands = Commands::Formulas;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
        };
        click(&mut app, "Opções de cálculo");
        click(&mut app, "Manual");
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().calculation_mode(),
            book::CalculationMode::Manual
        );
        assert!(app.edit_cell("4".into()));
        let read = |app: &App, sheet| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(sheet, 1, 2)
                .unwrap()
        };
        assert_eq!(read(&app, 0), "6");
        app.tab_request(&ctx, TabRequest::Select(1));
        assert!(app.edit_cell("5".into()));
        assert_eq!(read(&app, 1), "15");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F9, egui::Modifiers::SHIFT)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(read(&app, 1), "25");
        assert_eq!(read(&app, 0), "6");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F9, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(read(&app, 0), "12");
        assert!(!app.model.as_ref().unwrap().calculation_pending());
        assert!(app.edit_cell("6".into()));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("manual.xlsx");
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        assert_eq!(read(&app, 1), "30");
        let (saved, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(saved.get_formatted_cell_value(1, 1, 2).unwrap(), "30");
        assert_eq!(saved.calculation_mode(), book::CalculationMode::Manual);
        assert!(!app.history.is_dirty());
    }

    #[test]
    fn evaluate_formula_opens_a_referenced_formula_and_keeps_the_workbook_unchanged() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(1, (1, 1), "=3*4").unwrap();
        book.paste_text(0, (1, 1), "=Resumo!A1+2").unwrap();
        app.load(book, "Avaliação".into());
        app.commands = Commands::Formulas;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
        };
        for width in [860., 1024., 1120.] {
            frame_at(&mut app, &ctx, Vec2::new(width, 720.), vec![]);
            let output = frame_at(&mut app, &ctx, Vec2::new(width, 720.), vec![]);
            assert!(
                visible_label(&output, "Avaliar fórmula…").is_some(),
                "{width}"
            );
        }
        click(&mut app, "Avaliar fórmula…");
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Planilha1!A1").is_some());
        click(&mut app, "Entrar na referência");
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Resumo!A1").is_some());
        click(&mut app, "Avaliar");
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Resultado").is_some());
        click(&mut app, "Sair da referência");
        click(&mut app, "Avaliar");
        click(&mut app, "Avaliar");
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Resultado").is_some());
        click(&mut app, "Reiniciar");
        assert!(visible_label(&frame(&mut app, &ctx, vec![]), "Etapa 1 de 2").is_some());
        click(&mut app, "Fechar");
        assert!(app.formula_evaluation.is_none());
        assert_eq!((app.sheet, app.active), (0, (1, 1)));
        assert!(!app.history.is_dirty());
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap(),
            "14"
        );
    }

    #[test]
    fn watch_window_follows_other_tabs_and_recalculates_without_leaving_the_grid() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "7\t=A1*6").unwrap();
        book.paste_text(1, (2, 3), "=Planilha1!B1+1").unwrap();
        book.edit_defined_name(
            book::NameChange::Create {
                name: "Resultado".into(),
                scope: None,
            },
            Some((1, GridRange::between((2, 3), (2, 3)))),
        )
        .unwrap();
        app.load(book, "Modelo".into());
        app.commands = Commands::Formulas;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
        };
        click(&mut app, "Janela de Inspeção");
        click(&mut app, "Adicionar inspeção…");
        frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("watch_address")));
        frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::A, egui::Modifiers::COMMAND),
                egui::Event::Text("Resultado".into()),
            ],
        );
        click(&mut app, "Adicionar");
        assert_eq!(
            app.model.as_ref().unwrap().watch_addresses(),
            [SearchAddress {
                sheet: 1,
                row: 2,
                column: 3
            }]
        );
        let watched = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&watched, "43").is_some());
        assert!(visible_label(&watched, "Resultado").is_some());
        assert_eq!(app.sheet, 0);
        assert!(app.edit_cell("9".into()));
        let updated = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&updated, "55").is_some());
        click(&mut app, "Fixar no rodapé");
        let docked = frame(&mut app, &ctx, vec![]);
        let row = visible_label(&docked, "$C$2").unwrap();
        click_position(&mut app, &ctx, row, egui::PointerButton::Primary);
        click_position(&mut app, &ctx, row, egui::PointerButton::Primary);
        assert_eq!((app.sheet, app.active), (1, (2, 3)));
        click(&mut app, "Excluir inspeção");
        assert!(app.model.as_ref().unwrap().watch_addresses().is_empty());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.model.as_ref().unwrap().watch_addresses().len(), 1);
    }

    #[test]
    fn busy_filter_keeps_the_sheet_visible_through_redraws_and_resize() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Resumo do teste").unwrap();
        book.paste_text(
            0,
            (1, 1),
            "Status\tRegistro\nSIM\tRegistro anterior\nNÃO\tRegistro filtrado",
        )
        .unwrap();
        book.set_sheet_zoom(0, 125).unwrap();
        app.load(book, "Teste".into());
        app.select_cell((1, 1), false);
        let normal = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&normal, "Registro anterior").is_some());
        let mut book = app.model.take().unwrap();
        let (release, wait) = mpsc::channel();
        app.start(ctx.clone(), "Aplicando filtro…", move || {
            wait.recv().unwrap();
            let result = book
                .filter_target(0, 1, 1)
                .and_then(|target| book.edit_filter_values(target, vec!["NÃO".into()]));
            Finished::Filtered(book, result)
        });
        for width in [1120., 950., 1300.] {
            let running = frame_at(&mut app, &ctx, Vec2::new(width, 740.), vec![]);
            for label in [
                "Registro anterior",
                "Resumo do teste",
                "Aplicando filtro…",
                "125%",
            ] {
                assert!(
                    visible_label(&running, label).is_some(),
                    "{label} at {width}"
                );
            }
            assert!(app.task.is_some());
        }
        release.send(()).unwrap();
        finish_job(&mut app, &ctx);
        let done = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&done, "Registro anterior").is_none());
        assert!(visible_label(&done, "Registro filtrado").is_some());
        assert!(visible_label(&done, "Aplicando filtro…").is_none());
        assert_eq!(app.filter.as_ref().unwrap().1, vec![3]);
    }

    #[test]
    fn failed_work_uses_the_returned_book_or_preserves_a_recoverable_preview() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "Antes da edição").unwrap();
        app.load(book, "Teste".into());
        frame(&mut app, &ctx, vec![]);
        let book = app.model.take().unwrap();
        app.start(ctx.clone(), "Formatando células…", move || {
            Finished::Styled(book, Err("Ajuste indisponível".into()))
        });
        finish_job(&mut app, &ctx);
        assert!(app.model.is_some());
        assert_eq!(app.active, (1, 1));
        assert!(app.status.contains("Ajuste indisponível"));

        let (send, recv) = mpsc::channel();
        app.model = None;
        app.task = Some(recv);
        drop(send);
        let after = frame(&mut app, &ctx, vec![]);
        assert!(app.can_recover_view());
        assert!(app.status.contains("Última visualização"));
        assert!(visible_label(&after, "Antes da edição").is_some());
        app.load(book::blank(), "Outra pasta".into());
        let replacement = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&replacement, "Antes da edição").is_none());
        assert!(!app.can_recover_view());
    }

    #[test]
    fn show_formulas_ribbon_and_shortcut_switch_the_grid_and_preserve_the_worksheet() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Conferência").unwrap();
        book.paste_text(0, (1, 1), "7\t=A1*6").unwrap();
        book.paste_text(1, (1, 1), "9\t=A1*4").unwrap();
        app.load(book, "Fórmulas".into());
        app.commands = Commands::Formulas;
        let has_mode = |app: &App| app.model.as_ref().unwrap().sheet_shows_formulas(app.sheet);
        let column_distance = |output: &egui::FullOutput| {
            visible_label(output, "B").unwrap().x - visible_label(output, "A").unwrap().x
        };
        let value_view = frame(&mut app, &ctx, vec![]);
        let width = column_distance(&value_view);
        assert!(visible_label(&value_view, "42").is_some());
        click_position(
            &mut app,
            &ctx,
            visible_label(&value_view, "Mostrar fórmulas").unwrap(),
            egui::PointerButton::Primary,
        );
        let formula_view = frame(&mut app, &ctx, vec![]);
        assert!(has_mode(&app));
        assert!(visible_label(&formula_view, "=A1*6").is_some());
        assert!(visible_label(&formula_view, "42").is_none());
        assert!((column_distance(&formula_view) - 2. * width).abs() < 2.);
        assert_eq!(app.active, (1, 1));
        assert_eq!(app.input, "7");

        let grave = || egui::Event::Key {
            key: Key::Backtick,
            physical_key: Some(Key::Backtick),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        };
        let result_view = frame(&mut app, &ctx, vec![grave()]);
        assert!(!has_mode(&app));
        assert!(visible_label(&result_view, "42").is_some());
        assert!((column_distance(&result_view) - width).abs() < 2.);
        frame(&mut app, &ctx, vec![grave()]);
        assert!(!has_mode(&app), "holding the shortcut only toggles once");

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(has_mode(&app));
        app.go_to_target(go_to::Target {
            sheet: 1,
            range: GridRange::between((1, 1), (1, 1)),
        })
        .unwrap();
        let other = frame(&mut app, &ctx, vec![]);
        assert!(!has_mode(&app));
        assert!(visible_label(&other, "36").is_some());
    }

    #[test]
    fn formula_view_fits_the_expression_and_can_be_used_in_read_only_mode() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 2), "=123456789+987654321-1111111111")
            .unwrap();
        app.load(book, "Exibição".into());
        app.limitations.push("Abrir somente para leitura".into());
        frame(&mut app, &ctx, vec![]);
        let fonts = ctx.fonts(|fonts| fonts.definitions().clone());
        let width = |app: &App| {
            grid_style::fit_column(app.model.as_ref().unwrap(), 0, 2, &[], fonts.clone())
                .unwrap()
                .unwrap()
        };
        let result_width = width(&app);
        app.toggle_sheet_formulas();
        assert!(app.model.as_ref().unwrap().sheet_shows_formulas(0));
        assert!(!app.history.is_dirty());
        assert!(width(&app) * 2. > result_width);
    }

    #[test]
    fn formula_audit_ribbon_draws_arrows_navigates_and_clears_on_edit() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "4\t=A1*2").unwrap();
        book.paste_text(1, (1, 1), "=Planilha1!B1").unwrap();
        app.load(book, "Auditoria".into());
        app.select_cell((1, 1), false);
        app.commands = Commands::Formulas;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        click(&mut app, "Rastrear dependentes");
        finish_job(&mut app, &ctx);
        assert!(app.status.ends_with("Nível 1"));
        let painted = frame(&mut app, &ctx, vec![]);
        assert!(
            painted.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Circle(circle)
                if circle.fill == Color32::from_rgb(42, 100, 173))
            }),
            "expected a blue origin marker in the grid"
        );
        click(&mut app, "Rastrear dependentes");
        finish_job(&mut app, &ctx);
        assert!(app.status.ends_with("Nível 2"));
        click(&mut app, "Remover setas");
        click(&mut app, "Remover setas dependentes");
        click(&mut app, "Rastrear dependentes");
        finish_job(&mut app, &ctx);
        assert!(app.status.ends_with("Nível 2"));
        assert!(!app.history.is_dirty());
        click(&mut app, "Referências rastreadas…");
        click(&mut app, "Resumo!A1");
        assert_eq!((app.sheet, app.active), (1, (1, 1)));
        click(&mut app, "Rastrear precedentes");
        finish_job(&mut app, &ctx);
        assert!(app.formula_audit.visible_at(app.history.current));
        app.edit_cell("12".into());
        frame(&mut app, &ctx, vec![]);
        assert!(!app.formula_audit.visible_at(app.history.current));
    }

    #[test]
    fn what_if_menu_creates_a_data_table_and_undoes_its_results() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "7\t8").unwrap();
        book.paste_text(0, (2, 4), "=A1*B1\t2\t3\n4\n5").unwrap();
        app.load(book, "Simulação".into());
        app.commands = Commands::Dados;
        app.select_cell((2, 4), false);
        app.select_cell((4, 6), true);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        click(&mut app, "Hipóteses");
        click(&mut app, "Tabela de Dados…");
        for (id, text) in [("data_table_row", "A1"), ("data_table_column", "B1")] {
            frame(&mut app, &ctx, vec![]);
            ctx.memory_mut(|state| state.request_focus(egui::Id::new(id)));
            frame(&mut app, &ctx, vec![egui::Event::Text(text.into())]);
        }
        click(&mut app, "Calcular tabela");
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 3, 5).unwrap(), "8");
        assert_eq!(model.get_formatted_cell_value(0, 4, 6).unwrap(), "15");
        assert_eq!(app.input, "=TABELA(A1;B1)");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .data_table_at(0, (3, 5))
                .is_none()
        );
    }

    #[test]
    fn scenario_manager_creates_changes_and_summarizes_a_scenario_from_the_ribbon() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "4\t=A1*5").unwrap();
        app.load(book, "Previsão".into());
        app.commands = Commands::Dados;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        let edit = |app: &mut App, id: egui::Id, text: &str| {
            frame(app, &ctx, vec![]);
            ctx.memory_mut(|memory| memory.request_focus(id));
            frame(
                app,
                &ctx,
                vec![
                    shortcut(Key::A, egui::Modifiers::COMMAND),
                    egui::Event::Text(text.into()),
                ],
            );
        };
        click(&mut app, "Hipóteses");
        click(&mut app, "Gerenciador de Cenários…");
        click(&mut app, "Adicionar…");
        edit(&mut app, egui::Id::new("scenario_name"), "Pico");
        click(&mut app, "Avançar");
        edit(&mut app, egui::Id::new(("scenario_value", 0usize)), "7");
        click(&mut app, "Salvar cenário");
        finish_job(&mut app, &ctx);
        let value = |app: &App, sheet, row, col| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(sheet, row, col)
                .unwrap()
        };
        assert_eq!(value(&app, 0, 1, 2), "20");
        click(&mut app, "Mostrar");
        finish_job(&mut app, &ctx);
        assert_eq!(value(&app, 0, 1, 2), "35");
        click(&mut app, "Resumo…");
        edit(&mut app, egui::Id::new("scenario_results"), "B1");
        click(&mut app, "Gerar resumo");
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 1);
        assert_eq!(value(&app, 1, 6, 3), "35");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 0);
        assert_eq!(app.model.as_ref().unwrap().workbook.worksheets.len(), 1);
    }

    #[test]
    fn goal_seek_ribbon_previews_applies_and_undoes_a_hypothesis() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.paste_text(0, (1, 1), "4\t=A1*5").unwrap();
        app.load(model, "Hipóteses".into());
        app.select_cell((1, 2), false);
        app.commands = Commands::Dados;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        let search = |app: &mut App| {
            click(app, "Hipóteses");
            click(app, "Atingir Meta…");
            for (id, text) in [("goal_seek_target", "50"), ("goal_seek_input", "A1")] {
                frame(app, &ctx, vec![]);
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new(id)));
                frame(app, &ctx, vec![egui::Event::Text(text.into())]);
            }
            click(app, "Buscar valor");
            finish_job(app, &ctx);
        };
        let value = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_cell_value_by_index(0, 1, 1)
                .unwrap()
        };
        search(&mut app);
        let preview = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&preview, "Meta atingida").is_some());
        assert_eq!(value(&app), ironcalc::base::cell::CellValue::Number(4.));
        click(&mut app, "Fechar");
        assert!(!app.history.is_dirty());
        search(&mut app);
        click(&mut app, "Aplicar valor");
        finish_job(&mut app, &ctx);
        let ironcalc::base::cell::CellValue::Number(applied) = value(&app) else {
            panic!("invalid input")
        };
        assert!((applied - 10.).abs() < 1e-7);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(value(&app), ironcalc::base::cell::CellValue::Number(4.));
    }

    #[test]
    fn consolidation_ribbon_adds_a_reference_and_confirms_existing_data() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.add_sheet("Movimentos").unwrap();
        model.paste_text(1, (1, 1), "7\n13").unwrap();
        model.paste_text(0, (1, 1), "Atual").unwrap();
        app.load(model, "Resumo".into());
        app.commands = Commands::Dados;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            let position =
                visible_label(&output, label).unwrap_or_else(|| panic!("Missing {label}"));
            click_position(app, &ctx, position, egui::PointerButton::Primary);
        };
        click(&mut app, "Consolidar");
        assert!(app.consolidate_dialog.is_some());
        frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("consolidation_reference")));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Movimentos!A1:A2".into())],
        );
        click(&mut app, "Adicionar");
        click(&mut app, "Consolidar");
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.consolidate_dialog
                .as_ref()
                .unwrap()
                .review
                .as_ref()
                .unwrap()
                .overwrites,
            1
        );
        click(&mut app, "Voltar");
        assert!(app.consolidate_dialog.as_ref().unwrap().review.is_none());
        click(&mut app, "Consolidar");
        finish_job(&mut app, &ctx);
        click(&mut app, "Substituir dados");
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 1, 1).unwrap(), "7");
        assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "13");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap(),
            "Atual"
        );
    }

    #[test]
    fn text_to_columns_previews_and_requires_confirmation_before_replacing_neighbors() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .update_cell_with_text(0, 1, 1, "001;Concluído")
            .unwrap();
        model.update_cell_with_text(0, 1, 2, "Anterior").unwrap();
        app.load(model, "Conversão".into());
        app.commands = Commands::Dados;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Texto para Colunas");
        click(&mut app, "Avançar");
        click(&mut app, "Avançar");
        let dialog = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&dialog, "Concluído").is_some());
        click(&mut app, "Geral");
        click(&mut app, "Texto");
        click(&mut app, "Concluir");
        finish_job(&mut app, &ctx);
        assert_eq!(app.text_columns_review.as_ref().unwrap().overwrites, 1);
        let value = |app: &App, col| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, col)
                .unwrap()
        };
        assert_eq!(value(&app, 2), "Anterior");
        click(&mut app, "Voltar");
        assert!(app.text_columns_review.is_none());
        assert_eq!(value(&app, 2), "Anterior");
        click(&mut app, "Concluir");
        finish_job(&mut app, &ctx);
        click(&mut app, "Substituir dados");
        finish_job(&mut app, &ctx);
        assert_eq!(value(&app, 1), "001");
        assert_eq!(value(&app, 2), "Concluído");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(value(&app, 1), "001;Concluído");
        assert_eq!(value(&app, 2), "Anterior");
    }

    #[test]
    fn validation_menu_opens_on_the_grid_and_keeps_keyboard_input_in_the_list() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .edit_validation_list(
                0,
                GridRange::between((2, 2), (2, 2)),
                Some(book::ListSettings {
                    origin: book::ListOrigin::Values(vec![
                        "Alto".into(),
                        "Médio".into(),
                        "Baixo".into(),
                    ]),
                    allow_blank: true,
                    show_dropdown: true,
                    alert: book::ListAlert::Stop,
                }),
            )
            .unwrap();
        app.load(model, "Opções".into());
        app.select_cell((2, 2), false);
        frame(&mut app, &ctx, vec![]);
        let grid = frame(&mut app, &ctx, vec![]);
        let b = visible_label(&grid, "B").unwrap().x;
        let c = visible_label(&grid, "C").unwrap().x;
        let row = visible_label(&grid, "2").unwrap().y;
        let arrow = egui::pos2((b + c) / 2. + 8., row);
        click_position(&mut app, &ctx, arrow, egui::PointerButton::Primary);
        frame(&mut app, &ctx, vec![]);
        let popup = frame(&mut app, &ctx, vec![]);
        let first = visible_label(&popup, "Alto").unwrap();
        assert!(first.y > row && first.y < row + 62.);
        assert_eq!(app.active, (2, 2));

        for key in [Key::ArrowDown, Key::ArrowDown, Key::Enter] {
            frame(&mut app, &ctx, vec![shortcut(key, egui::Modifiers::NONE)]);
        }
        assert!(app.validation_choices.is_none());
        assert_eq!(app.active, (2, 2));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 2)
                .unwrap(),
            "Médio"
        );

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        assert!(app.validation_choices.is_some());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.validation_choices.is_none());
        assert_eq!(app.active, (2, 2));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 2)
                .unwrap(),
            "Médio"
        );
    }

    #[test]
    fn data_ribbon_creates_and_removes_an_editable_list() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Dados;
        app.select_cell((2, 2), false);
        app.select_cell((3, 2), true);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Validação de Dados");
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Pendente\nConcluído".into())],
        );
        click(&mut app, "Aplicar lista");
        assert!(app.validation_setup.is_none(), "{}", app.status);
        let book = app.model.as_ref().unwrap();
        assert!(book.has_list_choices(0, 2, 2));
        assert!(book.has_list_choices(0, 3, 2));
        assert!(!book.has_list_choices(0, 4, 2));
        assert!(!app.edit_cell("Outro".into()));
        assert!(app.edit_cell("Concluído".into()));
        click(&mut app, "Validação de Dados");
        click(&mut app, "Limpar validação");
        assert!(!app.model.as_ref().unwrap().has_list_choices(0, 2, 2));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(app.model.as_ref().unwrap().has_list_choices(0, 2, 2));
    }

    #[test]
    fn data_ribbon_blocks_entries_outside_a_configured_decimal_limit() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Dados;
        app.select_cell((2, 2), false);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Rótulo ausente: {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Validação de Dados");
        click(&mut app, "Lista");
        click(&mut app, "Decimal");
        click(&mut app, "Entre");
        click(&mut app, "Menor ou igual a");
        click(&mut app, "Ex. 1,5");
        frame(&mut app, &ctx, vec![egui::Event::Text("1,5".into())]);
        click(&mut app, "Aplicar regra");
        assert!(app.validation_setup.is_none(), "{}", app.status);
        assert!(app.edit_cell("1,5".into()));
        assert!(!app.edit_cell("1,6".into()));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_cell_value_by_index(0, 2, 2)
                .unwrap(),
            ironcalc::base::cell::CellValue::Number(1.5)
        );
    }

    #[test]
    fn data_ribbon_applies_a_custom_validation_formula() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.commands = Commands::Dados;
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Rótulo ausente: {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Validação de Dados");
        click(&mut app, "Lista");
        click(&mut app, "Personalizado");
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("=A1>0".into())]);
        click(&mut app, "Aplicar regra");
        assert!(app.validation_setup.is_none(), "{}", app.status);
        assert!(app.edit_cell("1".into()));
        assert!(!app.edit_cell("-1".into()));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_cell_value_by_index(0, 1, 1)
                .unwrap(),
            ironcalc::base::cell::CellValue::Number(1.)
        );
    }

    #[test]
    fn validation_prompt_follows_selection_and_can_be_dismissed() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let area = GridRange::between((1, 1), (2, 1));
        let mut model = book::blank();
        let settings = book::ValidationSettings::Custom(book::CustomValidationSettings {
            formula: "=A1>0".into(),
            allow_blank: true,
            alert: book::ListAlert::Stop,
        });
        model
            .edit_validation_with_messages(
                0,
                area,
                Some(settings),
                Some(&book::ValidationMessages {
                    show_input: true,
                    input_title: "Limite contratado".into(),
                    input: "Digite um valor positivo.".into(),
                    ..Default::default()
                }),
            )
            .unwrap();
        app.load(model, "Conferência".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Digite um valor positivo.").is_some());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Digite um valor positivo.").is_none());
        app.select_cell((2, 1), false);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Digite um valor positivo.").is_some());
    }

    #[test]
    fn circling_invalid_values_keeps_the_workbook_clean_and_refreshes_after_correction() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_number(0, 1, 1, -1.).unwrap();
        model.update_cell_with_number(0, 2, 1, -2.).unwrap();
        model
            .edit_validation(
                0,
                GridRange::between((1, 1), (2, 1)),
                Some(book::ValidationSettings::Custom(
                    book::CustomValidationSettings {
                        formula: "=A1>0".into(),
                        allow_blank: true,
                        alert: book::ListAlert::Stop,
                    },
                )),
            )
            .unwrap();
        app.load(model, "Conferência".into());
        let id = app.validation_sheet_id().unwrap();
        app.start_validation_check(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.validation_circles[&id].cells,
            HashSet::from([(1, 1), (2, 1)])
        );
        let output = frame(&mut app, &ctx, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Ellipse(_)))
        );
        assert!(!app.history.is_dirty());
        assert!(app.edit_cell("10".into()));
        frame(&mut app, &ctx, vec![]);
        finish_job(&mut app, &ctx);
        assert_eq!(app.validation_circles[&id].cells, HashSet::from([(2, 1)]));
        app.clear_validation_circles();
        assert!(!app.validation_circles.contains_key(&id));
    }

    #[test]
    fn conditional_rule_from_ribbon_recalculates_and_survives_removal_and_save() {
        use ironcalc::base::types::Color;

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_number(0, 1, 1, 9.25).unwrap();
        model
            .update_cell_with_formula(0, 2, 1, "=A1*2".into())
            .unwrap();
        model.evaluate();
        app.load(model, "Conferência".into());
        app.select_cell((3, 1), true);

        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        let fill = |book: &Book, row| {
            book.get_extended_style_for_cell(0, row, 1)
                .unwrap()
                .style
                .fill
                .color
        };
        click(&mut app, "Condicional");
        click(&mut app, "Realçar por valor…");
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("10,5".into())]);
        click(&mut app, "Aplicar regra");
        finish_job(&mut app, &ctx);
        let green = Color::from_rgb("#E0F0E6").unwrap();
        let model = app.model.as_ref().unwrap();
        assert_eq!(fill(model, 1), Color::None);
        assert_eq!(fill(model, 2), green);
        assert_eq!(fill(model, 3), Color::None);

        app.select_cell((1, 1), false);
        assert!(app.edit_cell("4".into()));
        assert_eq!(fill(app.model.as_ref().unwrap(), 2), Color::None);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(fill(app.model.as_ref().unwrap(), 2), green);

        click(&mut app, "Condicional");
        click(&mut app, "Gerenciar regras…");
        click(&mut app, "Excluir regra");
        finish_job(&mut app, &ctx);
        assert_eq!(fill(app.model.as_ref().unwrap(), 2), Color::None);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(fill(app.model.as_ref().unwrap(), 2), green);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("condicional.xlsx");
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        let (saved, limitations) = book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(fill(&saved, 2), green);
        assert_eq!(saved.get_localized_cell_content(0, 2, 1).unwrap(), "=A1*2");
    }

    #[test]
    fn data_sort_ribbon_loads_colors_and_orders_two_levels() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "Item\tNota\nA\t20\nB\t10\nC\t5")
            .unwrap();
        model
            .format_grid(
                0,
                GridRange::between((3, 1), (4, 1)),
                &book::FormatPatch {
                    fill: Some("#E00000".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        app.load(model, "Notas".into());
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Can’t find {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Dados");
        click(&mut app, "Classificar…");
        finish_job(&mut app, &ctx);
        click(&mut app, "Valores de célula");
        click(&mut app, "Cor da célula");
        finish_job(&mut app, &ctx);
        click(&mut app, "Adicionar nível");
        click(&mut app, "Classificar");
        finish_job(&mut app, &ctx);
        let ids = |app: &App| {
            (2..=4)
                .map(|row| {
                    app.model
                        .as_ref()
                        .unwrap()
                        .get_formatted_cell_value(0, row, 1)
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), ["C", "B", "A"]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(ids(&app), ["A", "B", "C"]);
    }

    #[test]
    fn duplicate_highlight_from_ribbon_can_be_changed_to_unique_and_undone() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.paste_text(0, (1, 1), "Ana\nana\nBia").unwrap();
        app.load(model, "Registros".into());
        app.select_cell((1, 1), false);
        app.select_cell((4, 1), true);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Can’t find {label}")),
                egui::PointerButton::Primary,
            );
        };
        let highlighted = |app: &App, row| {
            app.model
                .as_ref()
                .unwrap()
                .get_extended_style_for_cell(0, row, 1)
                .unwrap()
                .style
                .fill
                .color
                == Color::from_rgb("#F5E1DE").unwrap()
        };
        click(&mut app, "Condicional");
        click(&mut app, "Valores Duplicados…");
        click(&mut app, "Aplicar regra");
        finish_job(&mut app, &ctx);
        assert!(highlighted(&app, 1) && highlighted(&app, 2));
        assert!(!highlighted(&app, 3) && !highlighted(&app, 4));

        click(&mut app, "Condicional");
        click(&mut app, "Gerenciar regras…");
        click(&mut app, "Editar regra");
        click(&mut app, "Exclusivos");
        click(&mut app, "Salvar regra");
        finish_job(&mut app, &ctx);
        assert!(highlighted(&app, 3));
        assert!(!highlighted(&app, 1) && !highlighted(&app, 4));
        click(&mut app, "Fechar");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert!(highlighted(&app, 1) && !highlighted(&app, 3));
    }

    #[test]
    fn formula_highlight_from_ribbon_preserves_an_invalid_draft_and_updates_on_edit() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.paste_text(0, (1, 1), "10\tAna\n20\tBia").unwrap();
        app.load(model, "Valores".into());
        app.select_cell((1, 2), false);
        app.select_cell((2, 2), true);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Can’t find {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Condicional");
        click(&mut app, "Nova Regra por Fórmula…");
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("=1+*".into())]);
        click(&mut app, "Aplicar regra");
        finish_job(&mut app, &ctx);
        let result = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&result, "Aplicar regra").is_some());
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .get_conditional_formatting_list(0)
                .unwrap()
                .is_empty()
        );
        click(&mut app, "Cancelar");

        click(&mut app, "Condicional");
        click(&mut app, "Nova Regra por Fórmula…");
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("=$A1>15".into())]);
        click(&mut app, "Aplicar regra");
        finish_job(&mut app, &ctx);
        let highlighted = |app: &App, row| {
            app.model
                .as_ref()
                .unwrap()
                .get_extended_style_for_cell(0, row, 2)
                .unwrap()
                .style
                .fill
                .color
                == Color::from_rgb("#E0F0E6").unwrap()
        };
        assert!(!highlighted(&app, 1) && highlighted(&app, 2));
        app.select_cell((1, 1), false);
        assert!(app.edit_cell("30".into()));
        assert!(highlighted(&app, 1));
    }

    #[test]
    fn home_cell_styles_keep_formats_and_formulas_through_undo_and_reopen() {
        use ironcalc::base::types::Color;

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_number(0, 1, 1, 12.).unwrap();
        model
            .update_cell_with_formula(0, 1, 2, "=A1*2".into())
            .unwrap();
        model.evaluate();
        model
            .format_grid(
                0,
                GridRange::between((1, 1), (1, 1)),
                &book::FormatPatch {
                    number: Some(book::NumberFormat {
                        preset: book::NumberPreset::Currency,
                        decimals: 2,
                        grouping: true,
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        let original = model.get_style_for_cell(0, 1, 1).unwrap();
        app.load(model, "Estilos".into());
        app.select_cell((1, 2), true);
        frame(&mut app, &ctx, vec![]);
        let home = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&home, "Estilos de Célula").unwrap(),
            egui::PointerButton::Primary,
        );
        frame(&mut app, &ctx, vec![]);
        let popup = frame(&mut app, &ctx, vec![]);
        for label in [
            "Destaques",
            "Positivo",
            "Títulos e totais",
            "Cabeçalho",
            "Entrada",
            "Sem destaque",
        ] {
            assert!(
                visible_label(&popup, label).is_some(),
                "Estilo fora do menu: {label}"
            );
        }
        click_position(
            &mut app,
            &ctx,
            visible_label(&popup, "Cabeçalho").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        let style = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_style_for_cell(0, 1, 1)
                .unwrap()
        };
        let applied = style(&app);
        assert_eq!(applied.num_fmt, original.num_fmt);
        assert_eq!(applied.fill.color, Color::from_rgb("#DDE9E7").unwrap());
        assert!(applied.font.b);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(style(&app), original);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(style(&app), applied);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("estilos.xlsx");
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        let (saved, limitations) = book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(saved.get_style_for_cell(0, 1, 1).unwrap(), applied);
        let formula_style = saved.get_style_for_cell(0, 1, 2).unwrap();
        assert_eq!(formula_style.fill.color, applied.fill.color);
        assert_eq!(saved.get_localized_cell_content(0, 1, 2).unwrap(), "=A1*2");
        assert_eq!(saved.get_formatted_cell_value(0, 1, 2).unwrap(), "24");
    }

    #[test]
    fn home_ribbon_sets_selected_row_heights_with_a_localized_decimal_and_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.select_cell((2, 1), false);
        app.select_cell((4, 3), true);
        frame(&mut app, &ctx, vec![]);
        let home = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&home, "Formatar").unwrap(),
            egui::PointerButton::Primary,
        );
        let menu = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&menu, "Altura da linha…").unwrap(),
            egui::PointerButton::Primary,
        );
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("27,5".into())]);
        assert_eq!(app.dimension_dialog.as_ref().unwrap().draft, "27,5");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.dimension_dialog.is_none());
        assert_eq!(app.selection(), GridRange::between((2, 1), (4, 3)));
        let height = 27.5_f32 * 4. / 3.;
        assert_eq!(app.row_heights.height(0, ROW), ROW);
        assert!((1..=3).all(|index| app.row_heights.height(index, ROW) == height));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!((1..=3).all(|index| app.row_heights.height(index, ROW) == ROW));
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert!((1..=3).all(|index| app.row_heights.height(index, ROW) == height));
    }

    #[test]
    fn zoom_to_selection_fits_visible_cells_and_preserves_the_saved_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut workbook = blank_workspace();
        workbook.paste_text(0, (15, 6), "Início").unwrap();
        workbook.paste_text(0, (27, 10), "Fim").unwrap();
        workbook.set_frozen_rows(0, 1).unwrap();
        workbook.set_frozen_columns(0, 1).unwrap();
        workbook.edit_rows_hidden(0, 18, 18, true).unwrap();
        workbook.edit_columns_hidden(0, 9, 9, true).unwrap();
        workbook
            .resize_dimension(0, Dimension::Row(19), 38.)
            .unwrap();
        workbook
            .resize_dimension(0, Dimension::Column(6), 117.)
            .unwrap();
        workbook.set_sheet_zoom(0, 80).unwrap();
        app.load(workbook, "Zoom".into());
        app.commands = Commands::Exibicao;
        app.go_to("F15:J27").unwrap();
        let selected = app.selection();
        let active = app.active;
        let size = Vec2::new(790., 675.);
        frame_at(&mut app, &ctx, size, vec![]);
        let before = frame_at(&mut app, &ctx, size, vec![]);
        let click = |app: &mut App, output: &egui::FullOutput, label: &str| {
            let pos = visible_label(output, label).unwrap();
            for pressed in [true, false] {
                frame_at(
                    app,
                    &ctx,
                    size,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut app, &before, "Zoom na Seleção");
        let fitted = frame_at(&mut app, &ctx, size, vec![]);
        let zoom = app.sheet_view().0;
        assert!(zoom > 100, "{zoom}");
        assert_eq!(app.selection(), selected);
        assert_eq!(app.active, active);
        assert_eq!(app.drawn_frozen_rows, 1);
        assert_eq!(app.last_drawn_frozen_column, 1);
        let top = app.row_heights.top(app.row_index(15), ROW);
        let bottom = app.row_heights.top(app.row_index(28), ROW);
        assert!(app.grid_viewport.row_start <= top + 0.1);
        assert!(app.grid_viewport.row_start + app.grid_viewport.height >= bottom - 0.1);
        assert!(visible_label(&fitted, "Início").is_some());
        assert!(visible_label(&fitted, "Fim").is_some());

        click(&mut app, &fitted, "100%");
        assert_eq!(app.sheet_view().0, 100);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet_view().0, zoom);
        assert_eq!(app.selection(), selected);
        let restored = frame_at(&mut app, &ctx, size, vec![]);
        assert!(visible_label(&restored, "Fim").is_some());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Zoom.xlsx");
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        let (saved, limitations) = book::open(&path).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(saved.sheet_zoom(0), zoom);
        assert_eq!(saved.sheet_position(0).unwrap().range, selected);

        app.go_to("A1:AM9000").unwrap();
        app.zoom_to_selection();
        assert_eq!(app.sheet_view().0, book::MIN_ZOOM);
    }

    #[test]
    fn paste_formulas_updates_the_grid_selection_and_supports_history() {
        use ironcalc::base::cell::CellValue;

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.set_user_input(0, 1, 2, "=A1*5".into()).unwrap();
        book.update_cell_with_text(0, 2, 2, "Manter").unwrap();
        book.update_cell_with_number(0, 5, 3, 7.).unwrap();
        book.update_cell_with_number(0, 5, 4, 42.).unwrap();
        book.update_cell_with_text(0, 6, 4, "Anterior").unwrap();
        book.evaluate();
        let copy = book
            .copy_grid(0, GridRange::between((1, 2), (2, 2)))
            .unwrap();
        app.load(book, "Colagem".into());
        app.select_cell((5, 4), false);
        app.load_active();

        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::Formulas,
                book::PasteOptions::default(),
            ),
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.selection(), GridRange::between((5, 4), (6, 4)));
        assert_eq!(app.active, (5, 4));
        assert_eq!(app.input, "=C5*5");
        assert!(app.status.starts_with("Fórmulas coladas"));
        let values = |app: &App| {
            let book = app.model.as_ref().unwrap();
            [5, 6].map(|row| book.get_cell_value_by_index(0, row, 4).unwrap())
        };
        let pasted = [CellValue::Number(35.), CellValue::String("Manter".into())];
        assert_eq!(values(&app), pasted);

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            values(&app),
            [CellValue::Number(42.), CellValue::String("Anterior".into())]
        );
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(values(&app), pasted);
    }

    #[test]
    fn paste_formats_selects_the_destination_and_integrates_with_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        let source = GridRange::between((1, 1), (2, 1));
        book.format_grid(
            0,
            source,
            &book::FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.set_user_input(0, 5, 4, "=2+3".into()).unwrap();
        book.evaluate();
        let copy = book.copy_grid(0, source).unwrap();
        app.load(book, "Colagem".into());
        app.go_to("D5").unwrap();
        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::Formats,
                book::PasteOptions::default(),
            ),
        );
        finish_job(&mut app, &ctx);
        let bold = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_style_for_cell(0, 5, 4)
                .unwrap()
                .font
                .b
        };
        assert_eq!(app.selection(), GridRange::between((5, 4), (6, 4)));
        assert_eq!(app.input, "=2+3");
        assert!(bold(&app));

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(!bold(&app));
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert!(bold(&app));
        assert_eq!(app.input, "=2+3");
    }

    #[test]
    fn paste_validation_uses_the_selected_range_and_records_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        let source = GridRange::between((2, 1), (2, 1));
        book.edit_validation_list(
            0,
            source,
            Some(book::ListSettings {
                origin: book::ListOrigin::Values(vec!["Pendente".into(), "Concluído".into()]),
                allow_blank: true,
                show_dropdown: true,
                alert: book::ListAlert::Stop,
            }),
        )
        .unwrap();
        book.set_user_input(0, 5, 4, "=2+3".into()).unwrap();
        let copy = book.copy_grid(0, source).unwrap();
        app.load(book, "Colagem".into());
        app.go_to("D5:D8").unwrap();
        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::Validation,
                book::PasteOptions::default(),
            ),
        );
        finish_job(&mut app, &ctx);
        let has_list = |app: &App, row| app.model.as_ref().unwrap().has_list_choices(0, row, 4);
        assert_eq!(app.selection(), GridRange::between((5, 4), (8, 4)));
        assert!(has_list(&app, 5) && has_list(&app, 8));
        assert!(!has_list(&app, 9));
        assert_eq!(app.input, "=2+3");
        assert!(app.status.starts_with("Validação colada"));

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(!has_list(&app, 5) && !has_list(&app, 8));
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert!(has_list(&app, 5) && has_list(&app, 8));
        assert_eq!(app.input, "=2+3");
    }

    #[test]
    fn paste_link_displays_the_formula_and_integrates_with_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.update_cell_with_number(0, 2, 1, 17.).unwrap();
        book.update_cell_with_text(0, 5, 4, "Anterior").unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((2, 1), (2, 1)))
            .unwrap();
        app.load(book, "Vínculo".into());
        app.go_to("D5").unwrap();
        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::Link,
                book::PasteOptions::default(),
            ),
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.input, "=$A$2");
        assert!(app.status.starts_with("Vínculos colados"));

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.input, "Anterior");
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(app.input, "=$A$2");
    }

    #[test]
    fn paste_column_widths_updates_the_grid_and_preserves_the_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.set_column_width(0, 4, 72.).unwrap();
        book.set_column_width(0, 5, 90.).unwrap();
        book.set_column_width(0, 2, 162.).unwrap();
        book.set_user_input(0, 5, 4, "=2+3".into()).unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 2), (1, 2)))
            .unwrap();
        app.load(book, "Larguras".into());
        app.go_to("D5:E7").unwrap();
        let selection = app.selection();
        let widths = |app: &App| {
            let worksheet = app.model.as_ref().unwrap().workbook.worksheet(0).unwrap();
            [4, 5].map(|column| grid_column_width(worksheet, column, 1.))
        };
        assert_eq!(widths(&app), [72., 90.]);
        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::ColumnWidths,
                book::PasteOptions::default(),
            ),
        );
        finish_job(&mut app, &ctx);
        assert_eq!(widths(&app), [162., 162.]);
        assert_eq!(app.selection(), selection);
        assert_eq!(app.input, "=2+3");

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(widths(&app), [72., 90.]);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(widths(&app), [162., 162.]);
    }

    #[test]
    fn transposed_paste_selects_the_new_rectangle_and_integrates_with_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.paste_text(0, (1, 1), "1\t2\t3\n4\t5\t6").unwrap();
        let copy = book
            .copy_grid(0, GridRange::between((1, 1), (2, 3)))
            .unwrap();
        app.load(book, "Transpor".into());
        app.go_to("D5").unwrap();
        app.start_paste(
            &ctx,
            PasteSource::Cells(
                Arc::new(copy),
                PasteChoice::All,
                book::PasteOptions {
                    transpose: true,
                    ..Default::default()
                },
            ),
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.selection(), GridRange::between((5, 4), (7, 5)));
        assert_eq!(app.active, (5, 4));
        assert!(app.status.starts_with("Seleção transposta"));
        let cell = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 7, 5)
                .unwrap()
        };
        assert_eq!(cell(&app), "6");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(cell(&app), "");
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(cell(&app), "6");
    }

    #[test]
    fn paste_arithmetic_applies_to_the_selected_range_in_one_history_entry() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.update_cell_with_number(0, 1, 1, 2.).unwrap();
        book.paste_text(0, (5, 4), "10\t12\n14\t16").unwrap();
        let block = book
            .copy_grid(0, GridRange::between((1, 1), (1, 1)))
            .unwrap();
        app.load(book, "Operação".into());
        app.go_to("D5:E6").unwrap();
        let selection = app.selection();
        app.start_paste(
            &ctx,
            PasteSource::Arithmetic(
                Arc::new(block),
                book::PasteContent::Values,
                book::PasteOptions::default(),
                book::PasteOperation::Subtract,
            ),
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.selection(), selection);
        let corners = |app: &App| {
            let book = app.model.as_ref().unwrap();
            [(5, 4), (6, 5)].map(|(row, col)| book.get_formatted_cell_value(0, row, col).unwrap())
        };
        assert_eq!(corners(&app), ["8", "14"]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(corners(&app), ["10", "16"]);
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(corners(&app), ["8", "14"]);
    }

    #[test]
    fn grid_renders_both_dotted_diagonal_borders() {
        use ironcalc::base::types::{BorderItem, BorderStyle, Color};

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = blank_workspace();
        book.update_cell_with_text(0, 2, 2, "Dados").unwrap();
        let mut style = book.get_style_for_cell(0, 2, 2).unwrap();
        style.border.diagonal = Some(BorderItem {
            style: BorderStyle::Dotted,
            color: Color::from_rgb("#6B29D2").unwrap(),
        });
        style.border.diagonal_up = true;
        style.border.diagonal_down = true;
        book.set_cell_style(0, 2, 2, &style).unwrap();
        app.load(book, "Bordas".into());
        let screen = frame(&mut app, &ctx, vec![]);
        let color = Color32::from_rgb(107, 41, 210);
        let dots: Vec<_> = screen
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == color => Some(circle.center),
                _ => None,
            })
            .collect();
        let slopes = || {
            dots.iter()
                .flat_map(|a| dots.iter().map(move |b| (a.x - b.x) * (a.y - b.y)))
        };
        assert!(slopes().any(|slope| slope > 0.));
        assert!(slopes().any(|slope| slope < 0.));
    }

    #[test]
    fn paste_special_shortcuts_select_modes_and_escape_keeps_the_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load(blank_workspace(), "Colagem".into());
        app.go_to("B3:D8").unwrap();
        let selection = app.selection();
        app.paste_special = Some(PasteSpecial {
            choice: PasteChoice::All,
            options: book::PasteOptions::default(),
            operation: None,
        });
        let choice = |app: &App| app.paste_special.as_ref().map(|options| options.choice);
        frame(&mut app, &ctx, vec![]);
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::V, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Valores").is_some());
        assert!(choice(&app) == Some(PasteChoice::Values));
        let checkbox = visible_label(&dialog, "Ignorar em branco").unwrap();
        click_position(&mut app, &ctx, checkbox, egui::PointerButton::Primary);
        assert!(app.paste_special.as_ref().unwrap().options.skip_blanks);
        let current = frame(&mut app, &ctx, vec![]);
        let transpose = visible_label(&current, "Transpor").unwrap();
        click_position(&mut app, &ctx, transpose, egui::PointerButton::Primary);
        assert!(app.paste_special.as_ref().unwrap().options.transpose);
        let current = frame(&mut app, &ctx, vec![]);
        let multiply = visible_label(&current, "Multiplicar").unwrap();
        click_position(&mut app, &ctx, multiply, egui::PointerButton::Primary);
        assert_eq!(
            app.paste_special.as_ref().unwrap().operation,
            Some(book::PasteOperation::Multiply)
        );
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Fórmulas").is_some());
        assert!(choice(&app) == Some(PasteChoice::Formulas));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::T, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Formatos").is_some());
        assert!(choice(&app) == Some(PasteChoice::Formats));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::N, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Validação").is_some());
        assert!(visible_label(&dialog, "Colar vínculo").is_some());
        assert!(choice(&app) == Some(PasteChoice::Validation));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::W, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Larguras de coluna").is_some());
        assert!(choice(&app) == Some(PasteChoice::ColumnWidths));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::L, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Fórmulas e formatos de número").is_some());
        assert!(choice(&app) == Some(PasteChoice::FormulasAndNumberFormats));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::U, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Valores e formatos de número").is_some());
        assert!(choice(&app) == Some(PasteChoice::ValuesAndNumberFormats));
        let dialog = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::X, egui::Modifiers::NONE)],
        );
        assert!(visible_label(&dialog, "Tudo, exceto bordas").is_some());
        assert!(choice(&app) == Some(PasteChoice::AllExceptBorders));
        assert!(app.paste_special.as_ref().unwrap().options.skip_blanks);
        assert!(app.paste_special.as_ref().unwrap().options.transpose);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.paste_special.is_none());
        assert!(app.task.is_none());
        assert_eq!(app.selection(), selection);
    }

    #[test]
    fn zoom_dialog_accepts_a_custom_level_and_keeps_the_grid_unchanged_on_cancel() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load(blank_workspace(), "Zoom".into());
        app.go_to("B3:D8").unwrap();
        let selection = app.selection();
        let click =
            |app: &mut App, pos| click_position(app, &ctx, pos, egui::PointerButton::Primary);
        let enter = || shortcut(Key::Enter, egui::Modifiers::NONE);
        let initial = frame(&mut app, &ctx, vec![]);
        click(&mut app, visible_label(&initial, "100%").unwrap());
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("401".into())]);
        let invalid = frame(&mut app, &ctx, vec![enter()]);
        assert!(app.zoom_dialog.is_some());
        assert!(visible_label(&invalid, "Informe um valor de 10% a 400%.").is_some());
        assert_eq!(app.sheet_view().0, 100);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.zoom_dialog.is_none());

        app.commands = Commands::Exibicao;
        let ribbon = frame(&mut app, &ctx, vec![]);
        let selection_button = visible_label(&ribbon, "Zoom na Seleção").unwrap();
        let zoom_button = ribbon
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(text) = &shape.shape else {
                    return None;
                };
                let center = text.pos + text.galley.size() / 2.;
                (text.galley.job.text == "Zoom" && (center.y - selection_button.y).abs() < 2.)
                    .then_some(center)
            })
            .unwrap();
        click(&mut app, zoom_button);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("137%".into())]);
        let custom = frame(&mut app, &ctx, vec![enter()]);
        assert!(app.zoom_dialog.is_none());
        assert_eq!(app.sheet_view().0, 137);
        assert_eq!(app.selection(), selection);
        assert_eq!(app.history.undo.len(), 1);

        let updated = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&custom, "Zoom da planilha").is_some());
        click(&mut app, visible_label(&updated, "137%").unwrap());
        let preset = frame(&mut app, &ctx, vec![]);
        click(&mut app, visible_label(&preset, "75%").unwrap());
        frame(&mut app, &ctx, vec![enter()]);
        assert!(app.zoom_dialog.is_none());
        assert_eq!(app.sheet_view().0, 75);
        assert_eq!(app.selection(), selection);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet_view().0, 137);
    }

    #[test]
    fn worksheet_zoom_scales_the_grid_and_undo_restores_the_view() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::demo().unwrap();
        book.set_frozen_rows(0, 1).unwrap();
        book.set_frozen_columns(0, 1).unwrap();
        app.load(book, "Exemplo".into());
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        let original_rows = app.drawn_rows.clone();
        let original_column = app.last_drawn_column;
        assert_eq!(app.drawn_frozen_rows, 1);
        app.change_sheet_view(200, false);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.sheet_view(), (200, false));
        assert_eq!(app.drawn_rows.start, original_rows.start);
        assert!(app.drawn_rows.len() < original_rows.len());
        assert!(app.last_drawn_column < original_column);
        assert_eq!(app.drawn_frozen_rows, 1);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet_view(), (100, true));
        assert_eq!(app.last_drawn_column, original_column);
    }

    #[test]
    fn dragging_a_column_divider_commits_once_and_can_be_undone() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let width = app.model.as_ref().unwrap().get_column_width(0, 1).unwrap();
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let center = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "A" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        let start = center + Vec2::new(width as f32 / 2. - 3., 0.);
        let end = start + Vec2::new(40., 0.);
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
        frame(&mut app, &ctx, vec![pointer(start, true)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
        assert!(app.header_resize.is_some());
        assert_eq!(
            app.model.as_ref().unwrap().get_column_width(0, 1).unwrap(),
            width
        );
        frame(&mut app, &ctx, vec![pointer(end, false)]);
        assert_eq!(
            app.model.as_ref().unwrap().get_column_width(0, 1).unwrap(),
            width + 40.
        );
        assert_eq!(app.history.undo.len(), 1);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().get_column_width(0, 1).unwrap(),
            width
        );
        frame(
            &mut app,
            &ctx,
            vec![
                pointer(start, true),
                egui::Event::PointerMoved(end),
                pointer(end, false),
            ],
        );
        assert_eq!(
            app.model.as_ref().unwrap().get_column_width(0, 1).unwrap(),
            width + 40.
        );
        assert!(app.header_resize.is_none());
    }

    #[test]
    fn double_click_fits_the_entire_visible_column_and_records_one_edit() {
        use ironcalc::base::types::Cell;

        let label = "Compra de materiais para o escritório";
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        let sheet = book.workbook.worksheet_mut(0).unwrap();
        for row in 1..400_000 {
            sheet
                .sheet_data
                .set_cell(row, 2, Cell::NumberCell { v: 42., s: 0 });
        }
        book.set_user_input(0, 400_000, 2, label.into()).unwrap();
        book.set_user_input(0, 400_001, 2, "W".repeat(240)).unwrap();
        book.workbook
            .worksheet_mut(0)
            .unwrap()
            .set_row_hidden(400_001, true)
            .unwrap();
        let original = book.get_column_width(0, 2).unwrap();
        app.load(book, "Ajustar coluna".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let divider = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "B" => {
                    Some(shape.clip_rect.right_center() - Vec2::new(3., 0.))
                }
                _ => None,
            })
            .unwrap();
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(divider)]);
        let moved = divider + Vec2::new(1., 0.);
        for (pos, pressed) in [
            (divider, true),
            (moved, false),
            (moved, true),
            (moved, false),
        ] {
            frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        finish_job(&mut app, &ctx);
        let fitted = app.model.as_ref().unwrap().get_column_width(0, 2).unwrap();
        assert!(
            (original + 80. ..600.).contains(&fitted),
            "Largura obtida: {fitted}"
        );
        assert_eq!(app.history.undo.len(), 1);
        app.scroll = Some(app.row_heights.top(app.row_index(400_000), ROW));
        let output = frame(&mut app, &ctx, vec![]);
        assert!(output.shapes.iter().any(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return false;
            };
            text.galley.job.text == label && !text.galley.elided
        }));
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().get_column_width(0, 2).unwrap(),
            original
        );
    }

    #[test]
    fn resizing_a_zoomed_workbook_preserves_its_other_dimensions_and_contents() {
        let input = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("validation/dimensions-v49/Dimensões de exemplo.xlsx");
        let (book, limitations) = book::open(&input).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let before = book.workbook.worksheet(0).unwrap();
        let widths = [1, 2, 3, 4].map(|col| before.get_column_width(col).unwrap());
        let other_row_height = before.rows.iter().find(|row| row.r == 3).unwrap().height;
        let formula = book.get_cell_formula(0, 2, 5).unwrap();
        let text = book.get_cell_value_by_index(0, 2, 2).unwrap();
        let total = book.get_cell_value_by_index(1, 1, 1).unwrap();

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load(book, "Dimensões".into());
        assert_eq!(app.sheet_view(), (125, true));
        assert_eq!(app.frozen_panes(), (1, 0));
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let header_rect = |label| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(shape.clip_rect)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let column = header_rect("B");
        let row = header_rect("2");
        let column_start = column.right_center() - Vec2::new(3., 0.);
        let row_start = row.center_bottom() - Vec2::new(0., 3.);
        let row_end = row_start + Vec2::new(0., 20.);
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, &ctx, vec![pointer(row_start, true)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(row_end)]);
        assert_eq!(app.header_resize.unwrap().dimension, Dimension::Row(2));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![pointer(row_end, false)]);
        assert!(app.header_resize.is_none());
        assert!(app.history.undo.is_empty());

        for (start, end) in [
            (row_start, row_end),
            (column_start, column_start + Vec2::new(50., 0.)),
        ] {
            frame(
                &mut app,
                &ctx,
                vec![
                    pointer(start, true),
                    egui::Event::PointerMoved(end),
                    pointer(end, false),
                ],
            );
        }
        assert_eq!(app.history.undo.len(), 2);

        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("dimensoes-redimensionadas.xlsx");
        book::save(app.model.as_ref().unwrap(), &output).unwrap();
        let (saved, limitations) = book::open(&output).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        let sheet = saved.workbook.worksheet(0).unwrap();
        let changed_widths = [1, 2, 3, 4].map(|col| sheet.get_column_width(col).unwrap());
        assert_eq!(changed_widths[0], widths[0]);
        assert!((changed_widths[1] - (widths[1] + 40.)).abs() < 0.01);
        assert_eq!(&changed_widths[2..], &widths[2..]);
        assert_eq!(
            sheet.rows.iter().find(|row| row.r == 2).unwrap().height,
            36.
        );
        assert_eq!(
            sheet.rows.iter().find(|row| row.r == 3).unwrap().height,
            other_row_height
        );
        assert!(sheet.is_row_hidden(6).unwrap());
        assert_eq!(saved.sheet_zoom(0), 125);
        assert_eq!(sheet.frozen_rows, 1);
        assert_eq!(saved.get_cell_formula(0, 2, 5).unwrap(), formula);
        assert_eq!(saved.get_cell_value_by_index(0, 2, 2).unwrap(), text);
        assert_eq!(saved.get_cell_value_by_index(1, 1, 1).unwrap(), total);
    }

    fn finish_job(app: &mut App, ctx: &egui::Context) {
        assert!(app.task.is_some());
        // The width-fitting test scans 400,000 cells in an unoptimized build.
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while app.task.is_some() {
            assert!(Instant::now() < deadline, "grid operation timed out");
            frame(app, ctx, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn shortcut(key: Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn home_ribbon_series_fills_and_undoes_the_selected_cells() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.paste_text(0, (1, 1), "5\n9").unwrap();
        app.load(model, "Série".into());
        app.select_cell((1, 1), false);
        app.select_cell((4, 1), true);
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Can’t find {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Preencher");
        click(&mut app, "Série…");
        assert!(app.series_dialog.is_some());
        click(&mut app, "Preencher série");
        finish_job(&mut app, &ctx);
        let shown = |app: &App, row| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, row, 1)
                .unwrap()
        };
        assert_eq!(shown(&app, 2), "6");
        assert_eq!(shown(&app, 4), "8");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(shown(&app, 2), "9");
        assert_eq!(shown(&app, 4), "");
    }

    #[test]
    fn fill_shortcuts_rebase_formulas_and_preserve_selection_and_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "10\n2\t=A2+$A$1\n3\t-1\n4\t-1")
            .unwrap();
        book.paste_text(0, (7, 2), "100\t200\t300\n=B$7+$A$1\t-1\t-1")
            .unwrap();
        app.load(book, "Preenchimento".into());
        app.select_cell((4, 2), false);
        app.select_cell((2, 2), true);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::D, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.active, (4, 2));
        assert_eq!(app.selection(), GridRange::between((2, 2), (4, 2)));
        assert_eq!(app.input, "=A4+$A$1");
        app.go_to("B8:D8").unwrap();
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::R, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_localized_cell_content(0, 8, 4)
                .unwrap(),
            "=D$7+$A$1"
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_localized_cell_content(0, 8, 4)
                .unwrap(),
            "-1"
        );
    }

    #[test]
    fn address_dialog_selects_only_the_visible_rows_inside_a_typed_rectangle() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "ID\tStatus\n101\tExcluir\n102\tManter\n103\tExcluir\n104\tManter\n105\tExcluir\n106\tManter\n107\tExcluir").unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        book.apply_filter_values(target, vec!["Excluir".into()])
            .unwrap();
        app.load(book, "Filtrados".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F5, egui::Modifiers::NONE)],
        );
        assert!(app.go_to_dialog.is_some());
        frame(&mut app, &ctx, vec![egui::Event::Text("$a$4:A8".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.go_to_dialog.is_none());
        assert_eq!(app.active, (4, 1));
        assert_eq!(app.selection(), GridRange::between((4, 1), (8, 1)));
        assert!(!app.history.is_dirty());
        app.open_delete_dialog();
        assert_eq!(
            app.delete_dialog.as_ref().unwrap().selected,
            DeletionRows::Span(1..4)
        );
    }

    #[test]
    fn go_to_special_opens_from_the_ribbon_and_address_dialog() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (2, 2), "Produto\tValor\nItem\t9")
            .unwrap();
        book.update_cell_with_number(0, 12, 5, 20.).unwrap();
        app.load(book, "Seleção".into());
        app.select_cell((3, 3), false);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let click = |app: &mut App, output: &egui::FullOutput, label| {
            click_position(
                app,
                &ctx,
                visible_label(output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, &output, "Localizar");
        frame(&mut app, &ctx, vec![]);
        let menu = frame(&mut app, &ctx, vec![]);
        click(&mut app, &menu, "Ir para especial…");
        let dialog = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&dialog, "Ir para especial").is_some());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.go_to_dialog.is_none());
        assert_eq!(app.active, (3, 3));
        assert_eq!(app.selection(), GridRange::between((2, 2), (3, 3)));

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::G, egui::Modifiers::CTRL)],
        );
        frame(&mut app, &ctx, vec![]);
        let address = frame(&mut app, &ctx, vec![]);
        click(&mut app, &address, "Especial…");
        let dialog = frame(&mut app, &ctx, vec![]);
        click(&mut app, &dialog, "Matriz atual");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.go_to_dialog.is_some());
        assert_eq!(app.active, (3, 3));
        assert_eq!(app.selection(), GridRange::between((2, 2), (3, 3)));
        frame(&mut app, &ctx, vec![]);
        let error = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&error, "A célula ativa não faz parte de uma matriz.").is_some());
        click(&mut app, &error, "Última célula");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.go_to_dialog.is_none());
        assert_eq!(app.active, (12, 5));
        assert_eq!(app.selection(), GridRange::between((12, 5), (12, 5)));
        assert!(!app.history.is_dirty());
    }

    #[test]
    fn selects_only_visible_cells_from_the_dialog_and_shortcut_then_deletes_matching_rows() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tEstado\tCódigo\n1\tNAO\tA\n2\tSIM\tB\n3\tNAO\tC\n4\tSIM\tD\n5\tNAO\tE",
            )
            .unwrap();
        let filter = model.filter_target(0, 1, 2).unwrap();
        model
            .apply_filter_values(filter, vec!["NAO".into()])
            .unwrap();
        model.set_column_hidden(0, 2, true).unwrap();
        app.load(model, "Visíveis".into());
        let select_range = |app: &mut App| {
            app.select_cell((2, 1), false);
            app.select_cell((5, 3), true);
        };
        select_range(&mut app);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::G, egui::Modifiers::CTRL)],
        );
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Especial…");
        click(&mut app, "Somente células visíveis");
        click(&mut app, "OK");
        finish_job(&mut app, &ctx);
        let expected = [(2, 1), (2, 3), (4, 1), (4, 3)];
        assert_eq!(
            app.selection_areas
                .as_ref()
                .unwrap()
                .coordinates()
                .collect::<Vec<_>>(),
            expected
        );
        assert!(!app.history.is_dirty());

        select_range(&mut app);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Semicolon, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.selection_areas
                .as_ref()
                .unwrap()
                .coordinates()
                .collect::<Vec<_>>(),
            expected
        );
        app.open_delete_dialog();
        let dialog = app.delete_dialog.as_ref().unwrap();
        assert_eq!(dialog.selected, DeletionRows::Exact(vec![2, 4]));
        assert!(dialog.selection_only && dialog.keep_filter);
        click(&mut app, "Excluir");
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        let ids = |model: &Book, last| {
            (2..=last)
                .map(|row| model.get_formatted_cell_value(0, row, 1).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(model, 4), ["2", "4", "5"]);
        assert_eq!(model.saved_view_at(0, 1, 2).unwrap().1, [4]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(ids(model, 6), ["1", "2", "3", "4", "5"]);
        assert_eq!(model.saved_view_at(0, 1, 2).unwrap().1, [2, 4, 6]);
    }

    #[test]
    fn ctrl_enter_fills_separate_blanks_and_keeps_the_selection_for_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "Rótulo\t\nRótulo\tManter\nRótulo\t\nRótulo\t")
            .unwrap();
        let blanks = model
            .select_blank_cells(
                0,
                book::CellScope::Range(GridRange::between((1, 2), (4, 2))),
            )
            .unwrap();
        app.load(model, "Preenchimento".into());
        app.select_areas(blanks, false);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("Novo".into())]);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Novo");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        let values = |model: &Book| {
            (1..=4)
                .map(|row| model.get_formatted_cell_value(0, row, 2).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            values(app.model.as_ref().unwrap()),
            ["Novo", "Manter", "Novo", "Novo"]
        );
        assert_eq!(app.active, (1, 2));
        assert_eq!(app.selection_areas.as_ref().unwrap().count(), 3);
        assert_eq!(app.history.undo.len(), 1);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(values(app.model.as_ref().unwrap()), ["", "Manter", "", ""]);
    }

    #[test]
    fn formula_bar_ctrl_enter_fills_the_original_selection_after_pointing_to_another_sheet() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.add_sheet("Outra").unwrap();
        model.paste_text(1, (1, 1), "7\n9").unwrap();
        app.load(model, "Outras abas".into());
        app.select_cell((1, 2), false);
        app.select_cell((2, 2), true);
        frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("formula_bar_input")));
        frame(&mut app, &ctx, vec![egui::Event::Text("=".into())]);
        assert!(app.cell_editor.as_ref().unwrap().from_bar);
        app.tab_request(&ctx, TabRequest::Select(1));
        assert!(app.point_to_range(&ctx, (1, 1), (1, 1)));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 0);
        assert_eq!(app.selection(), GridRange::between((1, 2), (2, 2)));
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "7");
        assert_eq!(model.get_formatted_cell_value(0, 2, 2).unwrap(), "9");
        assert_eq!(model.get_formatted_cell_value(1, 2, 1).unwrap(), "9");
    }

    #[test]
    fn data_ribbon_removes_duplicates_by_selected_columns_and_undo_restores_records() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "Nome\tValor\nAna\t10\nana\t20\nBia\t30")
            .unwrap();
        app.load(model, "Registros".into());
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap_or_else(|| panic!("Can’t find {label}")),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Dados");
        click(&mut app, "Remover Duplicatas");
        finish_job(&mut app, &ctx);
        click(&mut app, "B · Valor");
        click(&mut app, "Remover duplicatas");
        finish_job(&mut app, &ctx);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "1 duplicata removida · 2 registros únicos").is_some());
        click(&mut app, "OK");

        let shown = |app: &App, row, col| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, row, col)
                .unwrap()
        };
        assert_eq!(shown(&app, 2, 2), "10");
        assert_eq!(shown(&app, 3, 1), "Bia");
        assert_eq!(shown(&app, 4, 1), "");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(shown(&app, 3, 1), "ana");
        assert_eq!(shown(&app, 4, 1), "Bia");
    }

    #[test]
    fn go_to_special_selects_differences_from_the_active_cell_axes() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "1\t2\t1\n1\t2\t\n3\t2\t3")
            .unwrap();
        app.load(model, "Diferenças".into());
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        for (label, expected) in [
            (
                "Diferenças de linha",
                vec![(1, 1), (1, 3), (2, 1), (2, 3), (3, 1), (3, 3)],
            ),
            ("Diferenças de coluna", vec![(1, 3), (3, 1), (3, 3)]),
        ] {
            app.select_cell((2, 2), false);
            app.selection_anchor = Some((1, 1));
            app.selection_end = (3, 3);
            frame(&mut app, &ctx, vec![]);
            frame(
                &mut app,
                &ctx,
                vec![shortcut(Key::G, egui::Modifiers::CTRL)],
            );
            click(&mut app, "Especial…");
            click(&mut app, label);
            click(&mut app, "OK");
            finish_job(&mut app, &ctx);
            assert_eq!(
                app.selection_areas
                    .as_ref()
                    .unwrap()
                    .coordinates()
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(!app.history.is_dirty());
        }
    }

    #[test]
    fn go_to_special_formats_blank_cells_without_touching_empty_formula_results() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "ID\tNota\tQtd\n1\t=\"\"\t0\n2\t\t5\n3\t\t8")
            .unwrap();
        app.load(model, "Células em branco".into());
        app.select_cell((2, 2), false);
        app.select_cell((3, 3), true);

        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::G, egui::Modifiers::CTRL)],
        );
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Especial…");
        click(&mut app, "Em branco");
        click(&mut app, "OK");
        finish_job(&mut app, &ctx);
        assert_eq!(app.active, (3, 2));
        assert_eq!(app.selection(), GridRange::between((3, 2), (3, 2)));
        assert_eq!(app.status, "1 célula encontrada");
        assert!(!app.history.is_dirty());

        app.format_selection(
            &ctx,
            app.selection(),
            book::FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        );
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert!(model.get_style_for_cell(0, 3, 2).unwrap().font.b);
        assert!(!model.get_style_for_cell(0, 4, 2).unwrap().font.b);
        assert!(!model.get_style_for_cell(0, 2, 2).unwrap().font.b);
        assert!(model.get_cell_formula(0, 2, 2).unwrap().is_some());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(
            !app.model
                .as_ref()
                .unwrap()
                .get_style_for_cell(0, 3, 2)
                .unwrap()
                .font
                .b
        );
    }

    #[test]
    fn go_to_special_formats_and_clears_only_the_matching_formulas() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "=2+3\tResguardado\t=1+2\n55\t=1+1\tFim")
            .unwrap();
        app.load(book, "Fórmulas".into());
        app.select_cell((1, 1), false);
        app.select_cell((1, 3), true);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::G, egui::Modifiers::CTRL)],
        );
        let click = |app: &mut App, label| {
            frame(app, &ctx, vec![]);
            let output = frame(app, &ctx, vec![]);
            click_position(
                app,
                &ctx,
                visible_label(&output, label).unwrap(),
                egui::PointerButton::Primary,
            );
        };
        click(&mut app, "Especial…");
        click(&mut app, "Fórmulas");
        click(&mut app, "Texto");
        click(&mut app, "Valores lógicos");
        click(&mut app, "Erros");
        click(&mut app, "OK");
        finish_job(&mut app, &ctx);

        let areas = app.selection_areas.as_deref().unwrap();
        assert_eq!(
            areas.coordinates().collect::<Vec<_>>(),
            vec![(1, 1), (1, 3)]
        );
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "2 células encontradas").is_some());
        assert!(!app.history.is_dirty());
        frame(&mut app, &ctx, vec![egui::Event::Copy]);
        let finished = app
            .task
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let Finished::Copied(book, result) = finished else {
            panic!("Cópia não iniciada");
        };
        assert_eq!(result.unwrap().text, "5\t3\r\n");
        app.model = Some(book);
        app.format_selection(
            &ctx,
            app.selection(),
            book::FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        );
        finish_job(&mut app, &ctx);
        let book = app.model.as_ref().unwrap();
        assert!(book.get_style_for_cell(0, 1, 1).unwrap().font.b);
        assert!(!book.get_style_for_cell(0, 1, 2).unwrap().font.b);
        assert!(book.get_style_for_cell(0, 1, 3).unwrap().font.b);

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Delete, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        let book = app.model.as_ref().unwrap();
        assert!(book.get_localized_cell_content(0, 1, 1).unwrap().is_empty());
        assert_eq!(
            book.get_localized_cell_content(0, 1, 2).unwrap(),
            "Resguardado"
        );
        assert!(book.get_localized_cell_content(0, 1, 3).unwrap().is_empty());
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "2");
        assert!(app.selection_areas.is_some());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 3)
                .unwrap(),
            "3"
        );
        app.start_paste(&ctx, PasteSource::Text("Alteração".into()));
        assert_eq!(app.status, "Este comando exige uma seleção contínua.");
        app.select_cell((1, 2), false);
        assert!(app.selection_areas.is_none());
    }

    #[test]
    fn address_box_defines_the_selection_and_displays_its_name_after_undo_and_redo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.select_cell((7, 7), false);
        app.select_cell((8, 7), true);
        frame(&mut app, &ctx, vec![]);
        let grid = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&grid, "G7:G8").unwrap(),
            egui::PointerButton::Primary,
        );
        frame(&mut app, &ctx, vec![egui::Event::Text("Cadastro".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        let grid = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&grid, "Cadastro").is_some());
        assert_eq!(
            app.model.as_ref().unwrap().workbook.defined_names[0].formula,
            "Planilha1!$G$7:$G$8"
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(
            app.model
                .as_ref()
                .unwrap()
                .workbook
                .defined_names
                .is_empty()
        );
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert!(app.go_to("Cadastro").is_ok());
        assert_eq!(app.selection(), GridRange::between((7, 7), (8, 7)));
    }

    #[test]
    fn names_and_quoted_sheet_addresses_move_without_changing_the_book() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Vendas d'abril").unwrap();
        book.add_sheet("Oculta").unwrap();
        book.workbook.worksheets[2].state = SheetState::Hidden;
        book.new_defined_name("Valores", None, "'Vendas d''abril'!$B$2:$D$14")
            .unwrap();
        book.new_defined_name("Valores", Some(1), "'Vendas d''abril'!$F$50")
            .unwrap();
        app.load(book, "Nomes".into());
        frame(&mut app, &ctx, vec![]);
        app.go_to("valores").unwrap();
        assert_eq!(app.sheet, 1);
        assert_eq!(app.selection(), GridRange::between((2, 2), (14, 4)));
        app.go_to("VALORES").unwrap();
        assert_eq!(app.active, (50, 6));
        app.go_to("'vendas d''ABRIL'!$XFD$1048576").unwrap();
        assert_eq!(app.active, (1_048_576, 16_384));
        for invalid in [
            "XFE1",
            "A0",
            "A1048577",
            "A1,,A2",
            "A$$1",
            "Oculta!A1",
            "Inexistente!A1",
        ] {
            assert!(app.go_to(invalid).is_err(), "{invalid:?}");
            assert_eq!(app.active, (1_048_576, 16_384));
            assert_eq!(app.sheet, 1);
        }
        assert!(!app.history.is_dirty());
    }

    #[test]
    fn frozen_grid_keeps_visible_headers_and_accepts_edits_after_scrolling() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        for (row, column, label) in [
            (1, 1, "Topo fixo"),
            (2, 1, "Linha oculta"),
            (1, 2, "Coluna oculta"),
            (1, 27, "Novo cabeçalho"),
            (50, 1, "Identificador fixo"),
            (50, 27, "Destino"),
        ] {
            book.update_cell_with_text(0, row, column, label).unwrap();
        }
        book.set_row_hidden(0, 2, true).unwrap();
        book.set_column_hidden(0, 2, true).unwrap();
        app.load(book, "Congelado".into());
        frame(&mut app, &ctx, vec![]);
        app.set_frozen_panes(2, 2);
        frame(&mut app, &ctx, vec![]);
        let output = frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::End, egui::Modifiers::CTRL)],
        );
        assert_eq!(app.active, (50, 27));
        assert_eq!(app.drawn_frozen_rows, 1);
        assert_eq!(app.last_drawn_frozen_column, 1);
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        for label in [
            "Topo fixo",
            "Novo cabeçalho",
            "Identificador fixo",
            "Destino",
        ] {
            assert!(
                labels.contains(&label),
                "{label:?} is missing from {labels:?}"
            );
        }
        assert!(!labels.contains(&"Linha oculta"));
        assert!(!labels.contains(&"Coluna oculta"));

        app.move_selection_to((1, 1), false);
        assert!(app.scroll.is_none());
        assert_eq!(app.first_col, 27);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F2, egui::Modifiers::NONE)],
        );
        assert!(!app.formula_editor_in_bar());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Home, egui::Modifiers::CTRL)],
        );
        assert_eq!(app.active, (3, 3));
        app.set_frozen_panes(0, 0);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.frozen_panes(), (2, 2));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.frozen_panes(), (0, 0));
    }

    #[test]
    fn keyboard_selection_spans_visible_filtered_records_and_keeps_its_origin() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tStatus\n101\tExcluir\n102\tManter\n103\tExcluir\n104\tManter\n105\tExcluir\n106\tManter\n107\tExcluir",
        )
        .unwrap();
        let target = book.filter_target(0, 1, 2).unwrap();
        book.apply_filter_values(target, vec!["Excluir".into()])
            .unwrap();
        app.load(book, "Filtrados".into());
        app.select_cell((2, 1), false);
        frame(&mut app, &ctx, vec![]);

        let extend = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        frame(&mut app, &ctx, vec![shortcut(Key::ArrowDown, extend)]);
        assert_eq!(app.selection(), GridRange::between((2, 1), (8, 1)));
        assert_eq!(app.active, (2, 1));
        assert_eq!(app.input, "101");

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, (4, 1));
        assert_eq!(app.selection_end, (4, 1));
        frame(&mut app, &ctx, vec![shortcut(Key::ArrowDown, extend)]);
        app.open_delete_dialog();
        let dialog = app.delete_dialog.as_ref().unwrap();
        assert_eq!(dialog.selected, DeletionRows::Span(1..4));
        assert!(dialog.selection_only && dialog.keep_filter);
    }

    #[test]
    fn keyboard_jumps_follow_data_gaps_formatting_and_visible_tabs() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "1\n1\n1\n\n=\"\"\n3").unwrap();
        book.paste_text(0, (2, 2), "4\t4\t\t5").unwrap();
        book.set_column_hidden(0, 3, true).unwrap();
        book.format_grid(
            0,
            GridRange::between((20, 6), (20, 6)),
            &book::FormatPatch {
                bold: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        book.add_sheet("Oculta").unwrap();
        book.add_sheet("Outra").unwrap();
        book.workbook.worksheets[1].state = SheetState::Hidden;
        app.load(book, "Blocos".into());
        frame(&mut app, &ctx, vec![]);

        let control = egui::Modifiers::CTRL;
        for (key, expected) in [
            (Key::ArrowDown, (3, 1)),
            (Key::ArrowDown, (5, 1)),
            (Key::ArrowDown, (6, 1)),
            (Key::ArrowDown, (1_048_576, 1)),
            (Key::ArrowUp, (6, 1)),
            (Key::End, (20, 6)),
            (Key::Home, (1, 1)),
        ] {
            frame(&mut app, &ctx, vec![shortcut(key, control)]);
            assert_eq!(app.active, expected, "{key:?}");
        }
        app.select_cell((2, 2), false);
        frame(&mut app, &ctx, vec![shortcut(Key::ArrowRight, control)]);
        assert_eq!(app.active, (2, 5));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Home, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.selection(), GridRange::between((2, 1), (2, 5)));
        assert_eq!(app.active, (2, 5));
        frame(&mut app, &ctx, vec![shortcut(Key::PageDown, control)]);
        assert_eq!(app.sheet, 2);
        frame(&mut app, &ctx, vec![shortcut(Key::PageUp, control)]);
        assert_eq!(app.sheet, 0);
    }

    #[test]
    fn vertical_paging_extends_across_visible_rows_and_can_return_to_the_anchor() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        let mut data = String::from("Status");
        for row in 2..=160 {
            data.push_str(if row % 3 == 0 {
                "\nMostrar"
            } else {
                "\nOcultar"
            });
        }
        model.paste_text(0, (1, 1), &data).unwrap();
        let target = model.filter_target(0, 1, 1).unwrap();
        model
            .apply_filter_values(target, vec!["Mostrar".into()])
            .unwrap();
        model.set_row_height(0, 3, 185.).unwrap();
        app.load(model, "Filtrada".into());
        app.set_frozen_panes(2, 0);
        app.change_sheet_view(125, true);
        app.select_cell((3, 1), false);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.drawn_frozen_rows, 1);
        assert!(app.drawn_rows.contains(&app.row_index(3)));

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::PageDown, egui::Modifiers::SHIFT)],
        );
        let end = app.selection_end;
        assert_eq!(app.active, (3, 1));
        assert!(end.0 > 3 && end.0 % 3 == 0 && end.1 == 1);
        assert!(app.drawn_rows.contains(&app.row_index(end.0)));
        assert!(!app.drawn_rows.contains(&app.row_index(3)));
        let selected = app.selection();

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Backspace, egui::Modifiers::CTRL)],
        );
        assert_eq!(app.selection(), selected);
        assert_eq!(app.active, (3, 1));
        assert!(app.drawn_rows.contains(&app.row_index(3)));

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::PageDown, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, app.selection_end);
        assert!(app.active.0 > 3);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::PageUp, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, (3, 1));
    }

    #[test]
    fn horizontal_paging_skips_hidden_columns_and_respects_the_frozen_pane() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for column in [3, 5, 8] {
            model.set_column_hidden(0, column, true).unwrap();
        }
        model.set_column_width(0, 4, 220.).unwrap();
        app.load(model, "Colunas".into());
        app.set_frozen_panes(0, 1);
        app.change_sheet_view(125, true);
        app.select_cell((4, 2), false);
        let size = Vec2::new(620., 460.);
        frame_at(&mut app, &ctx, size, vec![]);

        frame_at(
            &mut app,
            &ctx,
            size,
            vec![shortcut(Key::PageDown, egui::Modifiers::ALT)],
        );
        let active = app.active;
        assert_eq!(active.0, 4);
        assert!(active.1 > 4 && ![3, 5, 8].contains(&active.1));
        assert!((app.first_col..=app.last_drawn_column).contains(&active.1));
        assert_eq!(app.last_drawn_frozen_column, 1);

        frame_at(
            &mut app,
            &ctx,
            size,
            vec![shortcut(
                Key::PageUp,
                egui::Modifiers::ALT | egui::Modifiers::SHIFT,
            )],
        );
        assert_eq!(app.active, active);
        assert_eq!(app.selection_end.0, 4);
        assert!((2..active.1).contains(&app.selection_end.1));
        assert!(![3, 5, 8].contains(&app.selection_end.1));
        assert!((app.first_col..=app.last_drawn_column).contains(&app.selection_end.1));
        assert_eq!(app.last_drawn_frozen_column, 1);
    }

    #[test]
    fn direct_grid_entry_commits_and_moves_past_rows_hidden_by_a_filter() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(
            0,
            (1, 1),
            "ID\tNome\tStatus\n1\tBia\tSim\n2\tAna\tNão\n3\tRita\tSim",
        )
        .unwrap();
        let target = book.filter_target(0, 1, 3).unwrap();
        book.apply_filter_values(target, vec!["Sim".into()])
            .unwrap();
        app.load(book, "Nomes".into());
        app.select_cell((2, 2), false);
        let name = |app: &App, row| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, row, 2)
                .unwrap()
        };

        frame(&mut app, &ctx, vec![egui::Event::Text("José".into())]);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "José");
        assert_eq!(name(&app, 2), "Bia");
        assert!(!app.history.is_dirty());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        assert_eq!(name(&app, 2), "José");
        assert_eq!(app.active, (4, 2));
        assert!(app.scroll.is_none());
        assert!(app.history.is_dirty());

        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("=4+5".into()),
                shortcut(Key::Tab, egui::Modifiers::NONE),
            ],
        );
        assert_eq!(app.active, (4, 3));
        assert_eq!(name(&app, 4), "9");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(name(&app, 4), "Rita");
        assert_eq!(name(&app, 2), "José");
    }

    #[test]
    fn f2_preserves_the_contents_arrow_keys_edit_the_draft_and_escape_restores_original() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "Ana").unwrap();
        app.load(book, "Edição".into());
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F2, egui::Modifiers::NONE)],
        );
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Ana");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowLeft, egui::Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![egui::Event::Text("é".into())]);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Anéa");
        assert_eq!(app.active, (1, 1));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        assert_eq!(app.input, "Ana");
        assert!(!app.history.is_dirty());

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F2, egui::Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::ALT)],
        );
        frame(&mut app, &ctx, vec![egui::Event::Text("Silva".into())]);
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Ana\nSilva");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.input, "Ana\nSilva");
        assert_eq!(app.active, (1, 1));
    }

    #[test]
    fn double_click_edits_in_place_and_clicking_another_cell_commits() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "Ana\tDestino").unwrap();
        app.load(book, "Planilha".into());
        app.select_cell((1, 2), false);
        app.load_active();
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let locate = |name: &str| {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .max_by(|a, b| a.y.total_cmp(&b.y))
                .unwrap()
        };
        let click = |app: &mut App, pos| {
            let pointer = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(
                app,
                &ctx,
                vec![egui::Event::PointerMoved(pos), pointer(true)],
            );
            frame(app, &ctx, vec![pointer(false)]);
        };

        click(&mut app, locate("Ana"));
        assert_eq!(app.active, (1, 1));
        click(&mut app, locate("Ana"));
        assert!(ctx.input(|input| {
            input
                .pointer
                .button_double_clicked(egui::PointerButton::Primary)
        }));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.cell_editor.as_ref().unwrap().original, "Ana");
        frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::End, egui::Modifiers::NONE),
                egui::Event::Text("!".into()),
            ],
        );
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "Ana!");
        let destination = locate("Destino");
        assert!(
            !ctx.read_response(CellEditor::id())
                .unwrap()
                .rect
                .contains(destination)
        );
        click(&mut app, destination);
        assert!(app.cell_editor.is_none());
        assert_eq!(app.active, (1, 2));
        let value = app
            .model
            .as_ref()
            .unwrap()
            .get_formatted_cell_value(0, 1, 1)
            .unwrap();
        assert_eq!(value, "Ana!");
    }

    #[test]
    fn rejected_grid_edit_keeps_the_draft_and_the_current_cell() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "ID\tNome\n1\tBia").unwrap();
        book.create_table(0, GridRange::between((1, 1), (2, 2)), "Pessoas", true)
            .unwrap();
        app.load(book, "Pessoas".into());
        frame(&mut app, &ctx, vec![egui::Event::Text("Novo ID".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        let editor = app.cell_editor.as_ref().unwrap();
        assert_eq!(editor.draft, "Novo ID");
        assert!(editor.error.is_some());
        assert_eq!(app.active, (1, 1));
        assert_eq!(app.input, "ID");
        assert!(!app.history.is_dirty());
        frame(&mut app, &ctx, vec![egui::Event::Text("!".into())]);
        assert!(app.cell_editor.as_ref().unwrap().error.is_none());
    }

    #[test]
    fn formula_arrows_extend_visible_selection_and_f4_cycles_address_modes() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "10\n20\n30").unwrap();
        app.load(book, "Referências".into());
        app.select_cell((1, 2), false);
        let draft = |app: &App| app.cell_editor.as_ref().unwrap().draft.clone();
        frame(&mut app, &ctx, vec![egui::Event::Text("=SUM(".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowLeft, egui::Modifiers::NONE)],
        );
        assert_eq!(draft(&app), "=SUM(A1");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::SHIFT)],
        );
        assert_eq!(draft(&app), "=SUM(A1:A2");
        for address in ["$A$1:$A$2", "A$1:A$2", "$A1:$A2", "A1:A2"] {
            frame(
                &mut app,
                &ctx,
                vec![shortcut(Key::F4, egui::Modifiers::NONE)],
            );
            assert_eq!(draft(&app), format!("=SUM({address}"));
        }
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F2, egui::Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowLeft, egui::Modifiers::NONE)],
        );
        assert_eq!(draft(&app), "=SUM(A1:A2");
        frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::End, egui::Modifiers::NONE),
                egui::Event::Text(")".into()),
            ],
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(app.cell_editor.is_none());
        assert_eq!(app.active, (2, 2));
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), "30");
    }

    #[test]
    fn formula_drag_keeps_the_editing_cell_and_inserts_the_full_rectangle() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.paste_text(0, (1, 1), "10\n20\n30").unwrap();
        app.load(book, "Referências".into());
        app.select_cell((1, 2), false);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("=SUM(".into())]);
        let output = frame(&mut app, &ctx, vec![]);
        let locate = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let column = locate("A").x;
        let first = egui::pos2(column, locate("1").y);
        let last = egui::pos2(column, locate("3").y);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(first),
                button(first, true),
                egui::Event::PointerMoved(last),
                button(last, false),
            ],
        );
        assert_eq!(app.active, (1, 2));
        assert_eq!(app.cell_editor.as_ref().unwrap().draft, "=SUM(A1:A3");
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text(")".into()),
                shortcut(Key::Enter, egui::Modifiers::NONE),
            ],
        );
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 2)
                .unwrap(),
            "60"
        );
    }

    #[test]
    fn formula_bar_picks_another_sheet_and_commits_to_the_origin() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut book = book::blank();
        book.add_sheet("Vendas d'abril").unwrap();
        book.paste_text(1, (1, 1), "7\n4").unwrap();
        app.load(book, "Abas".into());
        app.select_cell((1, 2), false);
        frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("formula_bar_input")));
        frame(&mut app, &ctx, vec![egui::Event::Text("=2*".into())]);
        assert!(app.cell_editor.as_ref().unwrap().from_bar);
        assert!(app.cell_editor.as_ref().unwrap().can_point(&ctx));
        app.tab_request(&ctx, TabRequest::Select(1));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.cell_editor.as_ref().unwrap().draft,
            "=2*'Vendas d''abril'!A2"
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(app.sheet, 0);
        assert_eq!(app.active, (2, 2));
        assert!(app.cell_editor.is_none());
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 1, 2).unwrap(), "8");
        assert_eq!(book.get_formatted_cell_value(1, 2, 1).unwrap(), "4");
    }

    #[test]
    fn grid_paste_and_shortcuts_update_the_selection_and_undo_the_block() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.model = Some(book::blank());
        app.select_cell((2, 2), false);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Paste("7\t8\n=SUM(B2:C2)\t10".into())],
        );
        finish_job(&mut app, &ctx);

        assert_eq!(app.selection(), GridRange::between((2, 2), (3, 3)));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 3, 2)
                .unwrap(),
            "15"
        );

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 3, 2)
                .unwrap(),
            ""
        );

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 3, 2)
                .unwrap(),
            "15"
        );
    }

    #[test]
    fn save_shortcut_keeps_the_current_file_and_preserves_edits_after_a_conflict() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Atual.xlsx");
        book::save(&book::blank(), &path).unwrap();
        app.open(ctx.clone(), path.clone());
        finish_job(&mut app, &ctx);

        let ctrl_s = || shortcut(Key::S, egui::Modifiers::CTRL);
        let text_at_a1 = |book: &Book| book.get_formatted_cell_value(0, 1, 1).unwrap();
        for edit in ["Primeira gravação", "Segunda gravação"] {
            assert!(app.edit_cell(edit.into()));
            frame(&mut app, &ctx, vec![ctrl_s()]);
            finish_job(&mut app, &ctx);
            assert_eq!(app.status, "Pasta de trabalho salva.");
            assert_eq!(app.file.as_ref(), Some(&path));
            assert!(!app.history.is_dirty());
            assert_eq!(app.file_revision, FileRevision::read(&path).ok());
            assert_eq!(text_at_a1(&book::open(&path).unwrap().0), edit);
        }

        let mut external = book::blank();
        external
            .paste_text(0, (1, 1), "Alterado por outro editor")
            .unwrap();
        book::save(&external, &path).unwrap();
        assert!(app.edit_cell("Edição pendente no RUSTCEL".into()));
        frame(&mut app, &ctx, vec![ctrl_s()]);
        finish_job(&mut app, &ctx);
        assert!(app.status.contains("Salvar como (F12)"));
        assert!(app.history.is_dirty());
        assert_eq!(
            text_at_a1(app.model.as_ref().unwrap()),
            "Edição pendente no RUSTCEL"
        );
        assert_eq!(
            text_at_a1(&book::open(&path).unwrap().0),
            "Alterado por outro editor"
        );

        let copy = dir.path().join("Cópia.xlsx");
        app.save_path(&ctx, copy.clone());
        finish_job(&mut app, &ctx);
        assert_eq!(app.file.as_ref(), Some(&copy));
        assert_eq!(
            text_at_a1(&book::open(&copy).unwrap().0),
            "Edição pendente no RUSTCEL"
        );
        assert_eq!(
            text_at_a1(&book::open(&path).unwrap().0),
            "Alterado por outro editor"
        );
    }

    #[test]
    fn undo_and_redo_cross_the_saved_revision_and_a_new_edit_replaces_redo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.load(book::blank(), "Histórico".into());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Histórico.xlsx");
        let value = |app: &App| {
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap()
        };
        app.edit_cell("10".into());
        app.save_path(&ctx, path.clone());
        finish_job(&mut app, &ctx);
        assert!(!app.history.is_dirty());
        assert!(app.history.available(false));
        assert_eq!(
            book::open(&path)
                .unwrap()
                .0
                .get_formatted_cell_value(0, 1, 1)
                .unwrap(),
            "10"
        );

        app.edit_cell("10".into());
        assert!(!app.history.is_dirty());
        app.edit_cell("20".into());
        assert!(app.history.is_dirty());
        for (redo, expected, dirty) in [
            (false, "10", false),
            (true, "20", true),
            (false, "10", false),
            (false, "", true),
            (true, "10", false),
            (false, "", true),
        ] {
            app.history(&ctx, redo);
            finish_job(&mut app, &ctx);
            assert_eq!(value(&app), expected);
            assert_eq!(app.history.is_dirty(), dirty);
        }

        app.edit_cell("30".into());
        assert_eq!(value(&app), "30");
        assert!(app.history.is_dirty());
        assert!(!app.history.available(true));
        app.save_path(&ctx, directory.path().join("ausente").join("Falha.xlsx"));
        finish_job(&mut app, &ctx);
        assert!(app.history.is_dirty());
        assert_eq!(app.file.as_ref(), Some(&path));
    }

    #[test]
    fn undoing_edit_filter_and_deletion_to_the_original_state_allows_closing() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tStatus\n1\tApagar\n2\tManter\n3\tApagar\n4\tManter",
            )
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 1), (5, 2)), "Registros", true)
            .unwrap();
        let original_rows = model.workbook.worksheets[0].rows.clone();
        app.load(model, "Registros".into());
        app.select_cell((2, 4), false);
        app.edit_cell("Nota".into());
        app.select_cell((1, 2), false);
        app.filter_text = "Apagar".into();
        app.apply_exact_filter(&ctx);
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4]);
        app.delete(&ctx, Scope::Table, Some(DeletionRows::Span(1..2)), true);
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
        app.clear_filter(&ctx);
        finish_job(&mut app, &ctx);

        for (view, dirty) in [
            (Some(vec![2]), true),
            (Some(vec![2, 4]), true),
            (None, true),
            (None, false),
        ] {
            app.history(&ctx, false);
            finish_job(&mut app, &ctx);
            assert_eq!(app.filter.as_ref().map(|(_, rows)| rows.clone()), view);
            assert_eq!(app.history.is_dirty(), dirty);
        }
        let sheet = &app.model.as_ref().unwrap().workbook.worksheets[0];
        assert_eq!(sheet.rows, original_rows);
        assert!(!app.history.available(false));

        let close = |app: &mut App| {
            let mut raw = egui::RawInput::default();
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
            ctx.run(raw, |ctx| app.update_view(ctx)).viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose)
        };
        assert!(!close(&mut app));
        assert!(app.pending_transition.is_none());
        for view in [None, Some(vec![2, 4]), Some(vec![2]), None] {
            app.history(&ctx, true);
            finish_job(&mut app, &ctx);
            assert_eq!(app.filter.as_ref().map(|(_, rows)| rows.clone()), view);
        }
        assert!(close(&mut app));
        assert!(matches!(
            app.pending_transition,
            Some(WorkbookTransition::Close)
        ));
    }

    #[test]
    fn filtered_delete_and_clear_follow_the_selected_table() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for (name, origin, first_id) in [("Primeira", (1, 1), 1), ("Segunda", (9, 5), 11)] {
            let (row, col) = origin;
            model
                .paste_text(
                    0,
                    origin,
                    &format!(
                        "ID\tEstado\n{first_id}\tApagar\n{}\tManter\n{}\tApagar",
                        first_id + 1,
                        first_id + 2
                    ),
                )
                .unwrap();
            model
                .create_table(
                    0,
                    GridRange::between(origin, (row + 3, col + 1)),
                    name,
                    true,
                )
                .unwrap();
            let target = model.filter_target(0, row, col + 1).unwrap();
            model
                .apply_filter_values(target, vec!["Apagar".into()])
                .unwrap();
        }
        app.load(model, "Duas tabelas".into());
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4]);
        app.select_cell((10, 6), false);
        app.select_cell((11, 6), true);
        app.open_delete_dialog();
        let dialog = app.delete_dialog.take().unwrap();
        assert_eq!(dialog.scope, Scope::Table);
        assert_eq!(dialog.selected, DeletionRows::Span(0..1));
        app.delete(&ctx, dialog.scope, Some(dialog.selected), true);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.saved_view_at(0, 1, 2).unwrap().1, [2, 4]);
        assert_eq!(model.saved_view_at(0, 9, 6).unwrap().1, [11]);
        assert_eq!(model.get_formatted_cell_value(0, 10, 5).unwrap(), "12");
        app.clear_filter(&ctx);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.saved_view_at(0, 1, 2).unwrap().1, [2, 4]);
        assert!(model.saved_view_at(0, 9, 6).is_none());
        app.select_cell((9, 6), false);
        app.filter_text = "Apagar".into();
        app.apply_exact_filter(&ctx);
        finish_job(&mut app, &ctx);
        app.delete(&ctx, Scope::Table, None, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.active, (9, 6));
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .saved_view_at(0, 1, 2)
                .unwrap()
                .1,
            [2, 4]
        );
    }

    #[test]
    fn filtered_delete_dialog_excludes_only_selected_visible_rows() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "ID\tStatus\n1\tApagar\n2\tManter\n3\tApagar\n4\tManter\n5\tApagar\n6\tManter",
            )
            .unwrap();
        let target = model.filter_target(0, 1, 2).unwrap();
        model
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((4, 1), false);
        app.select_cell((6, 2), true);
        app.open_delete_dialog();
        let dialog = app.delete_dialog.as_ref().unwrap();
        assert_eq!(dialog.selected, DeletionRows::Span(1..3));
        assert!(dialog.selection_only && dialog.keep_filter);

        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let confirm = visible_label(&output, "Excluir").unwrap();
        let click = |pressed| egui::Event::PointerButton {
            pos: confirm,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(confirm), click(true)],
        );
        frame(&mut app, &ctx, vec![click(false)]);
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
        assert_eq!(app.active.0, 2);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "1");
        assert_eq!(model.get_formatted_cell_value(0, 4, 1).unwrap(), "4");
        assert_eq!(model.get_formatted_cell_value(0, 5, 1).unwrap(), "6");

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4, 6]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
    }

    #[test]
    fn table_append_updates_filter_and_keeps_the_selection_during_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 1), (3, 2)), "Registros", true)
            .unwrap();
        let target = model.filter_target(0, 1, 1).unwrap();
        model.apply_filter_values(target, vec!["2".into()]).unwrap();
        app.load(model, "Registros".into());
        let visible = |app: &App| app.filter.as_ref().unwrap().1.clone();

        app.select_cell((4, 1), false);
        app.edit_cell("1".into());
        assert_eq!(visible(&app), [3, 4]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(visible(&app), [3]);
        assert_eq!(app.active, (4, 1));

        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Paste("2\t25\n1\t15".into())],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(visible(&app), [3, 4, 5]);
        assert_eq!(app.selection(), GridRange::between((4, 1), (5, 2)));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(visible(&app), [3]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(visible(&app), [3, 4, 5]);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.workbook.tables["Registros"].reference, "A1:B5");
    }

    #[test]
    fn tab_between_visible_table_records_and_into_a_new_record() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 2), "ID\tValor\n1\t10\n2\t20\n3\t30")
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 2), (4, 3)), "Registros", true)
            .unwrap();
        let target = model.filter_target(0, 1, 2).unwrap();
        model
            .apply_filter_values(target, vec!["1".into(), "3".into()])
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((2, 3), false);

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, (4, 2));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.active, (2, 3));

        app.select_cell((2, 2), false);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.active, (4, 3));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, (5, 2));
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4, 5]);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.tables["Registros"].reference,
            "B1:C5"
        );

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4]);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.tables["Registros"].reference,
            "B1:C4"
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4, 5]);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.tables["Registros"].reference,
            "B1:C5"
        );
    }

    #[test]
    fn tab_commits_a_table_edit_and_moves_only_cells_in_the_table_columns() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 2), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 2), (3, 3)), "Registros", true)
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((3, 3), false);

        frame(&mut app, &ctx, vec![egui::Event::Text("25".into())]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::NONE)],
        );
        assert_eq!(app.active, (4, 2));
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 3, 3).unwrap(), "25");
        assert_eq!(book.workbook.tables["Registros"].reference, "B1:C4");

        let book = app.model.as_mut().unwrap();
        book.update_cell_with_number(0, 5, 2, 77.0).unwrap();
        book.update_cell_with_number(0, 5, 4, 88.0).unwrap();
        book.update_cell_with_formula(0, 1, 5, "=B5+D5".into())
            .unwrap();
        app.select_cell((4, 3), false);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::NONE)],
        );
        let book = app.model.as_ref().unwrap();
        assert_eq!(app.active, (5, 2));
        assert_eq!(book.workbook.tables["Registros"].reference, "B1:C5");
        assert_eq!(book.get_formatted_cell_value(0, 5, 2).unwrap(), "");
        assert_eq!(book.get_formatted_cell_value(0, 6, 2).unwrap(), "77");
        assert_eq!(book.get_formatted_cell_value(0, 5, 4).unwrap(), "88");
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=B6+D5")
        );
        assert_eq!(book.get_formatted_cell_value(0, 1, 5).unwrap(), "165");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        if app.task.is_some() {
            finish_job(&mut app, &ctx);
        }
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.workbook.tables["Registros"].reference, "B1:C4");
        assert_eq!(book.get_formatted_cell_value(0, 5, 2).unwrap(), "77");
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=B5+D5")
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Y, egui::Modifiers::CTRL)],
        );
        if app.task.is_some() {
            finish_job(&mut app, &ctx);
        }
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.get_formatted_cell_value(0, 6, 2).unwrap(), "77");
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=B6+D5")
        );
    }

    #[test]
    fn tab_inserts_a_record_before_totals_and_restores_references_in_history() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(0, (1, 2), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        model
            .create_table(0, GridRange::between((1, 2), (3, 3)), "Registros", true)
            .unwrap();
        model
            .edit_totals(0, (3, 3), true, Some(TotalFunction::Sum))
            .unwrap();
        model
            .update_cell_with_formula(0, 1, 5, "=C4".into())
            .unwrap();
        app.load(model, "Registros".into());
        app.select_cell((3, 3), false);

        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Tab, egui::Modifiers::NONE)],
        );
        let book = app.model.as_ref().unwrap();
        assert_eq!(app.active, (4, 2));
        assert_eq!(book.workbook.tables["Registros"].reference, "B1:C5");
        assert_eq!(book.workbook.tables["Registros"].totals_row_count, 1);
        assert_eq!(book.get_formatted_cell_value(0, 4, 3).unwrap(), "");
        assert_eq!(book.get_formatted_cell_value(0, 5, 3).unwrap(), "30");
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=C5")
        );
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Z, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.workbook.tables["Registros"].reference, "B1:C4");
        assert_eq!(book.get_formatted_cell_value(0, 4, 3).unwrap(), "30");
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=C4")
        );
    }

    #[test]
    fn header_color_filter_uses_the_selected_swatch_and_supports_undo() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(0, (1, 1), "Status\nRevisar\nManter\nRevisar")
            .unwrap();
        model
            .format_grid(
                0,
                GridRange::between((2, 1), (2, 1)),
                &book::FormatPatch {
                    fill: Some("#FFF2CC".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        model
            .edit_toggle_auto_filter(0, GridRange::between((1, 1), (4, 1)))
            .unwrap();
        app.load(model, "Registros".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        let output = frame(&mut app, &ctx, vec![]);
        let color_filter = visible_label(&output, "Filtrar por cor…").unwrap();
        click_position(&mut app, &ctx, color_filter, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let swatch = visible_label(&output, "#FFF2CC").unwrap();
        click_position(&mut app, &ctx, swatch, egui::PointerButton::Primary);
        let output = frame(&mut app, &ctx, vec![]);
        let apply = visible_label(&output, "Aplicar filtro").unwrap();
        click_position(&mut app, &ctx, apply, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(app.hidden_rows.is_empty());
    }

    #[test]
    fn header_icon_filter_applies_the_selected_conditional_icon() {
        use ironcalc::base::cf_types::{
            CfRule, Cfvo, ConditionalFormatting, ExcelIcon, ExcelIconSet, Icon as CfIcon,
            IconThreshold,
        };

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model.paste_text(0, (1, 1), "Volume\n10\n30\n90").unwrap();
        let set = ExcelIconSet::Arrows3;
        model.workbook.worksheets[0]
            .conditional_formatting
            .push(ConditionalFormatting {
                range: "A2:A4".into(),
                cf_rule: CfRule::IconSet {
                    thresholds: [0., 25., 75.]
                        .into_iter()
                        .enumerate()
                        .map(|(index, value)| {
                            let icon = ExcelIcon {
                                set,
                                index: index as u8,
                            };
                            IconThreshold {
                                icon: CfIcon::Excel(icon),
                                cfvo: Cfvo::Number(value),
                                color: ironcalc::base::types::Color::Rgb(
                                    icon.rgb().unwrap().into(),
                                ),
                                is_strict: true,
                            }
                        })
                        .collect(),
                    show_value: true,
                },
                priority: 1,
            });
        model.evaluate();
        model
            .edit_toggle_auto_filter(0, GridRange::between((1, 1), (4, 1)))
            .unwrap();
        app.load(model, "Volumes".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, egui::Modifiers::ALT)],
        );
        finish_job(&mut app, &ctx);
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Filtrar por cor…").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Ícone").unwrap(),
            egui::PointerButton::Primary,
        );
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "3 setas coloridas · 3/3").unwrap(),
            egui::PointerButton::Primary,
        );
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Aplicar filtro").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [4]);
    }

    #[test]
    fn condition_dialog_applies_bottom_percentage_and_reopens_with_the_saved_values() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(0, (1, 1), "Valor\n42\n12\n4\n100\n87")
            .unwrap();
        app.load(model, "Volumes".into());
        app.open_condition_dialog();
        frame(&mut app, &ctx, vec![]);
        let mut output = frame(&mut app, &ctx, vec![]);
        for label in ["Maiores/menores", "Menores", "Percentual"] {
            let point = visible_label(&output, label).unwrap();
            click_position(&mut app, &ctx, point, egui::PointerButton::Primary);
            output = frame(&mut app, &ctx, vec![]);
        }
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("rank_filter_amount")));
        frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::A, egui::Modifiers::COMMAND),
                egui::Event::Text("25".into()),
            ],
        );
        assert_eq!(app.conditions.as_ref().unwrap().rank_amount, "25");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [3, 4]);
        app.open_condition_dialog();
        let dialog = app.conditions.as_ref().unwrap();
        assert!(dialog.mode == ConditionMode::Rank && dialog.rank.percent && !dialog.rank.top);
        assert_eq!(dialog.rank_amount, "25");
    }

    #[test]
    fn condition_dialog_applies_and_restores_a_dynamic_preset() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = blank_workspace();
        model
            .paste_text(0, (1, 1), "Valor\n10\n30\n50\nTexto")
            .unwrap();
        app.load(model, "Volumes".into());
        app.open_condition_dialog();
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Dinâmico").unwrap(),
            egui::PointerButton::Primary,
        );
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Acima da média").unwrap(),
            egui::PointerButton::Primary,
        );
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Abaixo da média").unwrap(),
            egui::PointerButton::Primary,
        );
        let output = frame(&mut app, &ctx, vec![]);
        click_position(
            &mut app,
            &ctx,
            visible_label(&output, "Aplicar filtro").unwrap(),
            egui::PointerButton::Primary,
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.filter.as_ref().unwrap().1, [2]);
        app.open_condition_dialog();
        let dialog = app.conditions.as_ref().unwrap();
        assert!(dialog.mode == ConditionMode::Dynamic);
        assert_eq!(dialog.dynamic, DynamicFilter::BelowAverage);
    }

    #[test]
    fn condition_dialog_applies_value_filters_from_the_keyboard() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 1, 1, "Valor").unwrap();
        model.update_cell_with_number(0, 2, 1, 150.0).unwrap();
        model.update_cell_with_number(0, 3, 1, 600.0).unwrap();
        model.update_cell_with_number(0, 4, 1, 650.0).unwrap();
        app.model = Some(model);
        app.select_cell((1, 1), false);

        frame(&mut app, &ctx, vec![]);
        app.open_condition_dialog();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(
            ctx.memory(|memory| memory.focused()),
            Some(egui::Id::new("filter_condition_first"))
        );
        frame(&mut app, &ctx, vec![egui::Event::Text("500,50".into())]);
        assert_eq!(app.conditions.as_ref().unwrap().first, "500,50");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);

        assert!(app.conditions.is_none());
        assert_eq!(app.filter.as_ref().unwrap().1, vec![3, 4]);
    }

    #[test]
    fn grid_navigation_skips_manually_hidden_rows_with_no_filter() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for row in [2, 3, 5, 1_048_576] {
            model.set_row_hidden(0, row, true).unwrap();
        }
        app.load(model, "Exemplo".into());
        assert!(app.filter.is_none());
        assert_eq!((app.row_at(0), app.row_at(1), app.row_at(2)), (1, 4, 6));
        assert_eq!(app.row_index(6), 2);
        assert_eq!(app.move_row(4, -1), 1);
        assert_eq!(app.move_row(4, 1), 6);
        assert_eq!(app.move_row(1_048_575, 1), 1_048_575);
    }

    #[test]
    fn failed_save_clears_progress_and_returns_to_the_unsaved_workbook() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        assert!(app.edit_cell("Conferência".into()));
        let title = app.title.clone();
        let model = app.model.take().unwrap();
        let path = PathBuf::from("Cópia.xlsx");
        let (sender, receiver) = mpsc::channel();
        app.task = Some(receiver);
        let stage = WorkbookProgress::new(
            &path,
            book::SaveProgress::Writing {
                completed: 2,
                total: 5,
            },
        );
        let progress = Arc::clone(&stage.progress);
        app.saving_workbook = Some(stage);
        frame(&mut app, &ctx, vec![]);
        let reading = frame(&mut app, &ctx, vec![]);
        for label in [
            "Salvando pasta de trabalho",
            "Cópia.xlsx",
            "2 de 5",
            "Processando as abas",
        ] {
            assert!(visible_label(&reading, label).is_some(), "{label}");
        }
        *progress.lock().unwrap() = book::SaveProgress::Persisting;
        let writing = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&writing, "Gravando o arquivo no disco").is_some());
        sender
            .send(Finished::Saved(
                model,
                path,
                Err("Falha de escrita.".into()),
                None,
            ))
            .ok()
            .unwrap();
        frame(&mut app, &ctx, vec![]);
        assert!(app.saving_workbook.is_none());
        assert_eq!(app.title, title);
        assert!(app.history.is_dirty());
        assert_eq!(app.input, "Conferência");
        assert_eq!(app.status, "Falha de escrita.");
    }

    #[test]
    fn ribbon_merges_only_after_confirmation_and_undo_restores_the_cells() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut sheet = blank_workspace();
        sheet.paste_text(0, (1, 1), "Manter\tApagar").unwrap();
        app.load(sheet, "Mesclagens".into());
        app.select_cell((1, 2), true);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let position = visible_label(&output, "Mesclar").unwrap();
        click_position(&mut app, &ctx, position, egui::PointerButton::Primary);
        assert!(
            app.task.is_some(),
            "o primeiro clique na faixa deve iniciar a mesclagem"
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.merge_confirmation.as_ref().unwrap().discarded, 1);
        assert!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .merged_cells
                .is_empty()
        );
        let output = frame(&mut app, &ctx, vec![]);
        let cancel = visible_label(&output, "Cancelar").unwrap();
        click_position(&mut app, &ctx, cancel, egui::PointerButton::Primary);
        assert!(app.merge_confirmation.is_none());
        assert!(!app.history.is_dirty());
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        click_position(&mut app, &ctx, position, egui::PointerButton::Primary);
        assert!(
            app.task.is_some(),
            "o segundo clique na faixa deve reabrir a confirmação"
        );
        finish_job(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let confirm = visible_label(&output, "Mesclar").unwrap();
        assert!(confirm.y > position.y);
        click_position(&mut app, &ctx, confirm, egui::PointerButton::Primary);
        assert!(
            app.task.is_some(),
            "o botão da confirmação deve aplicar a mesclagem"
        );
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .merged_cells
                .len(),
            1
        );
        assert_eq!(app.input, "Manter");

        app.clear_selection(&ctx);
        finish_job(&mut app, &ctx);
        assert!(app.input.is_empty());
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.input, "Manter");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .merged_cells
                .is_empty()
        );
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 2)
                .unwrap(),
            "Apagar"
        );
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        let output = frame(&mut app, &ctx, vec![]);
        let unmerge = visible_label(&output, "Desmesclar").unwrap();
        click_position(&mut app, &ctx, unmerge, egui::PointerButton::Primary);
        assert!(
            app.task.is_some(),
            "o botão Desmesclar deve executar a operação inversa"
        );
        finish_job(&mut app, &ctx);
        assert!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .merged_cells
                .is_empty()
        );
        assert_eq!(app.input, "Manter");
    }

    #[test]
    fn merged_grid_renders_one_cell_and_edits_its_anchor_from_covered_slots() {
        use egui::Modifiers;
        use ironcalc::base::expressions::types::Area;

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut sheet = blank_workspace();
        sheet
            .update_cell_with_text(0, 2, 2, "Resumo de movimentos".into())
            .unwrap();
        sheet
            .merge_cells(&Area {
                sheet: 0,
                row: 2,
                column: 2,
                width: 3,
                height: 2,
            })
            .unwrap();
        app.load(sheet, "Mesclagens".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let left = visible_label(&output, "B").unwrap().x;
        let right = visible_label(&output, "D").unwrap().x;
        let bottom = visible_label(&output, "3").unwrap().y;
        let text = visible_label(&output, "Resumo de movimentos").unwrap();
        assert!(text.x > left && text.x < right, "{text:?}");
        click_position(
            &mut app,
            &ctx,
            egui::pos2(right, bottom),
            egui::PointerButton::Primary,
        );
        assert_eq!(app.active, (2, 2));
        assert_eq!(app.input, "Resumo de movimentos");
        assert_eq!(app.selection(), GridRange::between((2, 2), (3, 4)));
        let selected = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&selected, "B2").is_some());
        assert!(selected.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Rect(rect) if rect.stroke.color == ACCENT
                && rect.rect.width() > right - left
                && rect.rect.height() > ROW
                && rect.rect.contains(egui::pos2(right, bottom))
        )));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(app.active, (2, 5));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert_eq!(app.active, (2, 2));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(app.active, (4, 2));
        app.go_to("D3").unwrap();
        assert_eq!(app.active, (2, 2));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("Resumo atualizado".into())],
        );
        frame(&mut app, &ctx, vec![shortcut(Key::Enter, Modifiers::NONE)]);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 2)
                .unwrap(),
            "Resumo atualizado"
        );
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0]
                .merged_cells
                .len(),
            1
        );
    }

    #[test]
    fn merged_grid_clips_frozen_fragments_and_skips_hidden_columns() {
        use egui::Modifiers;
        use ironcalc::base::expressions::types::Area;

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut sheet = blank_workspace();
        sheet
            .update_cell_with_text(0, 1, 1, "Total fixo".into())
            .unwrap();
        sheet
            .merge_cells(&Area {
                sheet: 0,
                row: 1,
                column: 1,
                width: 4,
                height: 6,
            })
            .unwrap();
        sheet.set_row_hidden(0, 3, true).unwrap();
        sheet.set_column_hidden(0, 3, true).unwrap();
        app.load(sheet, "Mesclagens".into());
        app.set_frozen_panes(2, 2);
        app.scroll = Some(app.row_heights.top(app.row_index(5), ROW));
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "C").is_none());
        let header_y = visible_label(&output, "A").unwrap().y;
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|shape| matches!(
                    &shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Total fixo"
                        && text.pos.y > header_y
                ))
                .count(),
            1
        );
        let cover = egui::pos2(
            visible_label(&output, "D").unwrap().x,
            visible_label(&output, "5").unwrap().y,
        );
        click_position(&mut app, &ctx, cover, egui::PointerButton::Primary);
        assert_eq!(app.active, (1, 1));
        assert_eq!(app.selection(), GridRange::between((1, 1), (6, 4)));
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(app.active, (7, 1));
    }

    #[test]
    fn styled_grid_renders_workbook_dimensions_and_opens_format_dialog() {
        use book::{FormatPatch, NumberFormat, NumberPreset};

        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_number(0, 1, 1, 1234.5).unwrap();
        model.set_column_width(0, 1, 147.).unwrap();
        model.set_row_height(0, 1, 75.).unwrap();
        model.set_row_height(0, 2, 12.5).unwrap();
        let formats = [
            FormatPatch {
                number: Some(NumberFormat {
                    preset: NumberPreset::Currency,
                    decimals: 2,
                    grouping: true,
                }),
                fill: Some("#FEE6CC".into()),
                text_color: Some("#10335E".into()),
                bold: Some(true),
                ..FormatPatch::default()
            },
            FormatPatch {
                fill: Some("#F3DF99".into()),
                ..FormatPatch::default()
            },
            FormatPatch {
                fill: Some("#BFE3DF".into()),
                ..FormatPatch::default()
            },
        ];
        for (index, format) in formats.iter().enumerate() {
            let position = (index as i32 + 1, 1);
            model
                .format_grid(0, GridRange::between(position, position), format)
                .unwrap();
        }
        let display = model.get_formatted_cell_value(0, 1, 1).unwrap();
        assert!(display.contains("R$"));
        app.load(model, "Exemplo".into());
        let output = frame(&mut app, &ctx, vec![]);
        let colored_cell = |color| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
                    _ => None,
                })
                .unwrap()
        };
        let first = colored_cell(Color32::from_rgb(254, 230, 204));
        let second = colored_cell(Color32::from_rgb(243, 223, 153));
        let third = colored_cell(Color32::from_rgb(191, 227, 223));
        assert!((first.width() - 147.).abs() < 1.);
        assert!((first.height() - 64.).abs() < 1.);
        assert!((second.top() - first.bottom()).abs() < 1.);
        assert!((third.top() - second.bottom()).abs() < 1.);
        let text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == display => Some(text),
                _ => None,
            })
            .unwrap();
        assert!((text.pos.x + text.galley.size().x - (first.right() - 5.)).abs() < 1.);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Num1, egui::Modifiers::CTRL)],
        );
        assert!(app.format_dialog.is_some());
    }

    #[test]
    fn find_shortcuts_follow_keyboard_results_across_worksheets() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 1, 1, "Origem").unwrap();
        model
            .update_cell_with_text(0, 2, 1, "Alvo no começo")
            .unwrap();
        model.add_sheet("Outra").unwrap();
        model.update_cell_with_text(1, 3, 2, "Outro alvo").unwrap();
        app.load(model, "Exemplo".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::F, egui::Modifiers::CTRL)],
        );
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("alvo".into())]);
        assert_eq!(app.find_dialog.as_ref().unwrap().query.text, "alvo");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::Enter, egui::Modifiers::NONE)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.active, (2, 1));
        assert_eq!(
            app.find_dialog
                .as_ref()
                .unwrap()
                .results
                .as_ref()
                .unwrap()
                .len(),
            1
        );
        app.jump_to_result(SearchAddress {
            sheet: 1,
            row: 3,
            column: 2,
        });
        assert_eq!((app.sheet, app.active), (1, (3, 2)));
        assert_eq!(app.input, "Outro alvo");
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::H, egui::Modifiers::CTRL)],
        );
        assert!(app.find_dialog.as_ref().unwrap().replacing);
    }

    #[test]
    fn workbook_find_lists_values_and_formulas_in_the_selected_search_order() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 2, 1, "Alvo A").unwrap();
        model.update_cell_with_text(0, 1, 2, "Alvo B").unwrap();
        model.add_sheet("Conferência").unwrap();
        model
            .update_cell_with_formula(1, 3, 1, "=\"Alvo fórmula\"".into())
            .unwrap();
        model.evaluate();
        app.load(model, "Exemplo".into());
        app.open_find_dialog(false);
        app.find_dialog.as_mut().unwrap().query.text = "Alvo".into();

        let click_label = |app: &mut App, label: &str| {
            let output = frame(app, &ctx, vec![]);
            let pos = visible_label(&output, label).unwrap_or_else(|| panic!("Sem {label}"));
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
        };
        frame(&mut app, &ctx, vec![]);
        click_label(&mut app, "Aba");
        click_label(&mut app, "Pasta inteira");
        click_label(&mut app, "Linhas");
        click_label(&mut app, "Colunas");
        click_label(&mut app, "Localizar tudo");
        finish_job(&mut app, &ctx);

        let first = SearchAddress {
            sheet: 0,
            row: 2,
            column: 1,
        };
        let second = SearchAddress {
            sheet: 0,
            row: 1,
            column: 2,
        };
        let other = SearchAddress {
            sheet: 1,
            row: 3,
            column: 1,
        };
        let dialog = app.find_dialog.as_ref().unwrap();
        assert_eq!(dialog.query.order, book::SearchOrder::Columns);
        assert_eq!(dialog.results.as_deref().unwrap(), [first, second, other]);

        let output = frame(&mut app, &ctx, vec![]);
        for label in [
            "Planilha",
            "Célula",
            "Valor",
            "Fórmula",
            "Alvo fórmula",
            "=\"Alvo fórmula\"",
        ] {
            assert!(visible_label(&output, label).is_some(), "Sem {label}");
        }
        click_label(&mut app, "A3");
        assert_eq!((app.sheet, app.active), (1, (3, 1)));
        for (intent, cell) in [
            (SearchIntent::Next, first),
            (SearchIntent::Next, second),
            (SearchIntent::Previous, first),
        ] {
            app.use_find_results(&ctx, intent);
            assert_eq!(
                (app.sheet, app.active),
                (cell.sheet, (cell.row, cell.column))
            );
        }
        click_label(&mut app, "Colunas");
        click_label(&mut app, "Linhas");
        assert!(app.find_dialog.as_ref().unwrap().results.is_none());
        click_label(&mut app, "Localizar tudo");
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.find_dialog
                .as_ref()
                .unwrap()
                .results
                .as_deref()
                .unwrap(),
            [second, first, other],
        );
    }

    #[test]
    fn table_shortcut_and_header_open_the_filter_controls() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 1, 1, "Nome").unwrap();
        model.update_cell_with_text(0, 2, 1, "Ana").unwrap();
        model.update_cell_with_text(0, 3, 1, "Noemi").unwrap();
        app.load(model, "Exemplo".into());
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![shortcut(Key::T, egui::Modifiers::CTRL)],
        );
        finish_job(&mut app, &ctx);
        let range = app.table_dialog.take().unwrap().range;
        assert_eq!(range, GridRange::between((1, 1), (3, 1)));
        app.model
            .as_mut()
            .unwrap()
            .create_table(0, range, "Pessoas", true)
            .unwrap();
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let head = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == TABLE_HEADER => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let pos = egui::pos2(head.right() - 10., head.center().y);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(pos), click(true)],
        );
        frame(&mut app, &ctx, vec![click(false)]);
        finish_job(&mut app, &ctx);
        let picker = app.picker.as_ref().unwrap();
        assert_eq!(
            picker
                .picker
                .values
                .iter()
                .map(|value| value.label.as_str())
                .collect::<Vec<_>>(),
            ["Ana", "Noemi"]
        );
    }

    #[test]
    fn row_header_opens_structural_edit_and_undo_restores_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 3, 1, "Registro").unwrap();
        app.load(model, "Exemplo".into());
        let output = frame(&mut app, &ctx, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "3" && text.pos.x < 54. => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        click_position(&mut app, &ctx, position, egui::PointerButton::Secondary);
        let menu = frame(&mut app, &ctx, vec![]);
        assert!(app.structure_dialog.is_none());
        assert!(visible_label(&menu, "Linha 3").is_some());
        let insert = visible_label(&menu, "Inserir linha acima").unwrap();
        click_position(&mut app, &ctx, insert, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 3, 1).unwrap(), "");
        assert_eq!(model.get_formatted_cell_value(0, 4, 1).unwrap(), "Registro");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 3, 1)
                .unwrap(),
            "Registro"
        );
    }

    #[test]
    fn column_header_selects_column_edit_and_undo_restores_coordinates() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 2, 2, "Registro").unwrap();
        app.load(model, "Exemplo".into());
        let output = frame(&mut app, &ctx, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "B" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        click_position(&mut app, &ctx, position, egui::PointerButton::Secondary);
        let menu = frame(&mut app, &ctx, vec![]);
        assert!(app.structure_dialog.is_none());
        assert!(visible_label(&menu, "Coluna B").is_some());
        let insert = visible_label(&menu, "Inserir coluna à esquerda").unwrap();
        click_position(&mut app, &ctx, insert, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 3)
                .unwrap(),
            "Registro"
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 2, 2)
                .unwrap(),
            "Registro"
        );
    }

    #[test]
    fn filtered_row_header_menu_deletes_only_the_visible_rows_in_the_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model
            .paste_text(
                0,
                (1, 1),
                "Marca\tEstado\nPrimeira\tNÃO\nGuardada\tSIM\nTerceira\tNÃO\nFora\tNÃO",
            )
            .unwrap();
        model
            .edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (5, 2)))
            .unwrap();
        model.edit_filter_by_cell(0, 2, 2).unwrap();
        app.load(model, "Exemplo".into());
        app.go_to("A2:B4").unwrap();
        let output = frame(&mut app, &ctx, vec![]);
        let header = visible_label(&output, "2").unwrap();
        click_position(&mut app, &ctx, header, egui::PointerButton::Secondary);
        let menu = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&menu, "Linhas 2 a 4").is_some());
        let delete = visible_label(&menu, "Excluir linhas visíveis").unwrap();
        click_position(&mut app, &ctx, delete, egui::PointerButton::Primary);
        finish_job(&mut app, &ctx);
        let model = app.model.as_ref().unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "Guardada");
        assert_eq!(model.get_formatted_cell_value(0, 3, 1).unwrap(), "Fora");
        assert_eq!(model.saved_view(0).unwrap().1, [3]);
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().saved_view(0).unwrap().1,
            [2, 4, 5]
        );
    }

    #[test]
    fn header_autofit_leaves_room_for_the_range_filter_button() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        frame(&mut app, &ctx, vec![]);
        let fonts = ctx.fonts(|fonts| fonts.definitions().clone());
        let mut model = book::blank();
        model
            .paste_text(0, (1, 1), "Frente de recuperação\nNÃO")
            .unwrap();
        let width = |model: &Book| {
            grid_style::fit_column(model, 0, 1, &[], fonts.clone())
                .unwrap()
                .unwrap()
        };
        let plain = width(&model);
        model
            .edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (2, 1)))
            .unwrap();
        assert!((width(&model) - plain - FILTER_ARROW_SPACE).abs() <= 1.);
    }

    #[test]
    fn header_hides_selected_columns_and_reveals_them_from_the_neighbor() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 1, 2, "Reservado").unwrap();
        model
            .set_dimension_range(0, Dimension::Column(2), 2, 22.)
            .unwrap();
        model
            .set_dimension_range(0, Dimension::Column(3), 3, 26.)
            .unwrap();
        app.load(model, "Exemplo".into());
        app.go_to("B1:C2").unwrap();

        let output = frame(&mut app, &ctx, vec![]);
        let column = visible_label(&output, "B").unwrap();
        click_position(&mut app, &ctx, column, egui::PointerButton::Secondary);
        let menu = frame(&mut app, &ctx, vec![]);
        let hide = visible_label(&menu, "Ocultar colunas").unwrap();
        click_position(&mut app, &ctx, hide, egui::PointerButton::Primary);
        assert_eq!(app.active, (1, 4));
        let model = app.model.as_ref().unwrap();
        assert!(model.is_column_hidden(0, 2).unwrap() && model.is_column_hidden(0, 3).unwrap());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("colunas-ocultas.xlsx");
        book::save(model, &path).unwrap();
        let (reopened, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty());
        assert!(
            reopened.is_column_hidden(0, 2).unwrap() && reopened.is_column_hidden(0, 3).unwrap()
        );
        assert_eq!(
            reopened.get_formatted_cell_value(0, 1, 2).unwrap(),
            "Reservado"
        );

        let output = frame(&mut app, &ctx, vec![]);
        let column = visible_label(&output, "D").unwrap();
        click_position(&mut app, &ctx, column, egui::PointerButton::Secondary);
        let menu = frame(&mut app, &ctx, vec![]);
        let show = visible_label(&menu, "Reexibir colunas").unwrap();
        click_position(&mut app, &ctx, show, egui::PointerButton::Primary);
        let model = app.model.as_ref().unwrap();
        assert!(!model.is_column_hidden(0, 2).unwrap() && !model.is_column_hidden(0, 3).unwrap());
        let worksheet = model.workbook.worksheet(0).unwrap();
        assert_eq!(
            worksheet.get_actual_column_width(2).unwrap(),
            22. * ironcalc::base::COLUMN_WIDTH_FACTOR
        );
        assert_eq!(
            worksheet.get_actual_column_width(3).unwrap(),
            26. * ironcalc::base::COLUMN_WIDTH_FACTOR
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert!(app.model.as_ref().unwrap().is_column_hidden(0, 2).unwrap());
    }

    #[test]
    fn row_header_visibility_updates_selection_subtotals_and_filtered_rows() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.set_language("en").unwrap();
        model.set_locale("en").unwrap();
        model
            .paste_text(
                0,
                (1, 1),
                "Status\tValor\nSIM\t10\nNÃO\t20\nSIM\t40\nSIM\t80",
            )
            .unwrap();
        model
            .set_dimension_range(0, Dimension::Row(4), 4, 28.)
            .unwrap();
        model
            .update_cell_with_formula(0, 1, 4, "=SUBTOTAL(109,B2:B5)".into())
            .unwrap();
        model
            .edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (5, 2)))
            .unwrap();
        let target = model.filter_target(0, 1, 1).unwrap();
        model
            .apply_filter_values(target, vec!["SIM".into()])
            .unwrap();
        app.load(model, "Exemplo".into());
        app.go_to("A2:B4").unwrap();

        let use_header = |app: &mut App, header, action| {
            let output = frame(app, &ctx, vec![]);
            let row = visible_label(&output, header).unwrap();
            click_position(app, &ctx, row, egui::PointerButton::Secondary);
            let menu = frame(app, &ctx, vec![]);
            let pos = visible_label(&menu, action).unwrap();
            click_position(app, &ctx, pos, egui::PointerButton::Primary);
            finish_job(app, &ctx);
        };
        let subtotal = |model: &Book| model.get_formatted_cell_value(0, 1, 4).unwrap();
        use_header(&mut app, "2", "Ocultar linhas");
        assert_eq!(app.hidden_rows, [2, 3, 4]);
        assert_eq!(app.active, (5, 1));
        assert_eq!(app.filter.as_ref().unwrap().1, [5]);
        let model = app.model.as_ref().unwrap();
        assert_eq!(subtotal(model), "80");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("linhas-ocultas.xlsx");
        book::save(model, &path).unwrap();
        let (reopened, limits) = book::open(&path).unwrap();
        assert!(limits.is_empty());
        assert_eq!(reopened.saved_view(0).unwrap().1, [5]);
        assert_eq!(subtotal(&reopened), "80");

        use_header(&mut app, "5", "Reexibir linhas");
        assert_eq!(app.hidden_rows, [3]);
        assert_eq!(app.filter.as_ref().unwrap().1, [2, 4, 5]);
        let model = app.model.as_ref().unwrap();
        assert_eq!(subtotal(model), "130");
        let sheet = model.workbook.worksheet(0).unwrap();
        let row = sheet.rows.iter().find(|row| row.r == 4).unwrap();
        assert!(row.custom_height);
        assert_eq!(row.height, 28.);
        assert_eq!(model.get_formatted_cell_value(0, 4, 2).unwrap(), "40");

        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.hidden_rows, [2, 3, 4]);
        assert_eq!(subtotal(app.model.as_ref().unwrap()), "80");
        app.history(&ctx, true);
        finish_job(&mut app, &ctx);
        assert_eq!(app.hidden_rows, [3]);
    }

    #[test]
    fn worksheet_tab_menu_hides_the_active_tab_and_undo_restores_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.add_sheet("Resumo").unwrap();
        app.load(model, "Exemplo".into());
        let find = |output: &egui::FullOutput, label| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
        };
        let click = |pos, button, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let first = find(&frame(&mut app, &ctx, vec![]), "Planilha1").unwrap();
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(first),
                click(first, egui::PointerButton::Secondary, true),
            ],
        );
        frame(
            &mut app,
            &ctx,
            vec![click(first, egui::PointerButton::Secondary, false)],
        );
        let hide = find(&frame(&mut app, &ctx, vec![]), "Ocultar").unwrap();
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(hide),
                click(hide, egui::PointerButton::Primary, true),
            ],
        );
        frame(
            &mut app,
            &ctx,
            vec![click(hide, egui::PointerButton::Primary, false)],
        );
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 1);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0].state,
            SheetState::Hidden
        );
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 0);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[0].state,
            SheetState::Visible
        );
    }

    #[test]
    fn dragging_a_sheet_tab_shows_the_drop_position_and_keeps_the_active_selection() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for name in ["Anotações antigas", "Resumo geral", "Movimentos"] {
            model.add_sheet(name).unwrap();
        }
        model.edit_tab(TabAction::Hide { sheet: 1 }).unwrap();
        model.set_user_input(0, 18, 2, "Registro".into()).unwrap();
        app.load(model, "Exemplo".into());
        app.select_cell((18, 2), false);
        app.select_cell((21, 3), true);
        app.load_active();
        app.scroll = Some(10. * ROW);
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let first_row = app.drawn_rows.start;
        assert!(first_row > 0);
        let find_tab = |label| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let start = find_tab("Planilha1");
        let end = find_tab("Movimentos") + Vec2::new(8., 0.);
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for cancel in [true, false] {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
            frame(&mut app, &ctx, vec![click(start, true)]);
            let preview = frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
            assert_eq!(app.tab_drag, Some(0));
            assert!(preview.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::LineSegment { points, stroke }
                    if stroke.color == ACCENT && points[0].x == points[1].x
                        && points[0].x > end.x && (points[0].y - end.y).abs() < 18.)
            }));
            if cancel {
                frame(
                    &mut app,
                    &ctx,
                    vec![shortcut(Key::Escape, egui::Modifiers::NONE)],
                );
            }
            frame(&mut app, &ctx, vec![click(end, false)]);
            assert!(app.tab_drag.is_none());
            if cancel {
                assert!(app.task.is_none());
                assert!(app.history.undo.is_empty());
            }
        }
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 3);
        assert_eq!(app.active, (18, 2));
        assert_eq!(app.selection_end, (21, 3));
        assert_eq!(app.input, "Registro");
        assert_eq!(app.drawn_rows.start, first_row);
        let sheets = &app.model.as_ref().unwrap().workbook.worksheets;
        assert_eq!(sheets[0].state, SheetState::Hidden);
        assert_eq!(sheets[3].name, "Planilha1");
        assert_eq!(app.history.undo.len(), 1);
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("abas-reordenadas.xlsx");
        book::save(app.model.as_ref().unwrap(), &copy).unwrap();
        let (saved, limits) = book::open(&copy).unwrap();
        assert!(limits.is_empty());
        assert_eq!(saved.active_tab(), 3);
        assert_eq!(saved.workbook.worksheets[3].name, "Planilha1");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(app.sheet, 0);
        assert_eq!(app.active, (18, 2));
        assert_eq!(app.selection_end, (21, 3));
        assert_eq!(app.drawn_rows.start, first_row);
    }

    #[test]
    fn sheet_arrows_scroll_without_activating_a_tab_and_the_divider_resizes_the_strip() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for index in 2..=12 {
            model
                .add_sheet(&format!("Movimentos do período {index:02}"))
                .unwrap();
        }
        app.load(model, "Exemplo".into());
        app.select_cell((18, 2), false);

        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        let menu = visible_label(&output, "Abas").unwrap();
        let arrow_positions = output
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Path(path) = &shape.shape else {
                    return None;
                };
                let [first, middle, last] = path.points.as_slice() else {
                    return None;
                };
                (first.x == last.x
                    && (last.y - first.y - 8.).abs() < 0.1
                    && (middle.x - first.x).abs() == 4.
                    && middle.x < menu.x
                    && (middle.y - menu.y).abs() < 2.)
                    .then_some(first.lerp(*last, 0.5).lerp(*middle, 0.5))
            })
            .collect::<Vec<_>>();
        let [previous, next] = arrow_positions.as_slice() else {
            panic!("As duas setas do rodapé devem estar visíveis");
        };
        let last = "Movimentos do período 12";
        assert!(visible_label(&output, last).is_none());

        click_position(&mut app, &ctx, *next, egui::PointerButton::Primary);
        assert_eq!(app.tab_overflow, [true, true]);
        assert_eq!((app.sheet, app.active), (0, (18, 2)));
        let pointer = |pos, button, pressed, modifiers| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        let primary = egui::PointerButton::Primary;
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        for (pos, name) in [(*next, last), (*previous, "Planilha1")] {
            for pressed in [true, false] {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(1120., 720.),
                        )),
                        modifiers: ctrl,
                        events: vec![
                            egui::Event::PointerMoved(pos),
                            pointer(pos, primary, pressed, ctrl),
                        ],
                        ..Default::default()
                    },
                    |ctx| app.update_view(ctx),
                );
            }
            let output = frame(&mut app, &ctx, vec![]);
            assert!(
                visible_label(&output, name).is_some(),
                "{name} devia aparecer"
            );
            assert_eq!((app.sheet, app.active), (0, (18, 2)));
        }
        assert_eq!(app.tab_overflow, [false, true]);

        click_position(&mut app, &ctx, *previous, egui::PointerButton::Secondary);
        let popup = frame(&mut app, &ctx, vec![]);
        let item = visible_label(&popup, "Movimentos do período 06").unwrap();
        assert!(item.y < menu.y - 20., "A seta abre a lista de planilhas");
        click_position(&mut app, &ctx, item, primary);
        assert_eq!(app.sheet, 5);

        let output = frame(&mut app, &ctx, vec![]);
        let divider = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle)
                        if circle.radius == 1.15 && (circle.center.y - menu.y).abs() < 2. =>
                    {
                        Some(circle.center)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let start = divider(&output);
        let end = start + Vec2::new(120., 0.);
        let modifiers = egui::Modifiers::NONE;
        let first_col = app.first_col;
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
        frame(
            &mut app,
            &ctx,
            vec![
                pointer(start, primary, true, modifiers),
                egui::Event::PointerMoved(end),
                pointer(end, primary, false, modifiers),
            ],
        );
        let output = frame(&mut app, &ctx, vec![]);
        let resized_divider = divider(&output);
        assert!(resized_divider.x > start.x + 100.);
        assert_eq!(app.first_col, first_col);
        assert_eq!(app.sheet, 5);
        assert!(!app.history.is_dirty());

        app.load(book::blank(), "Pasta nova".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!((divider(&output).x - start.x).abs() < 2.);
    }

    #[test]
    fn xlsx_restores_the_tab_divider_and_first_displayed_sheet() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        for index in 2..=13 {
            model
                .add_sheet(&format!("Movimentos do período {index:02}"))
                .unwrap();
        }
        model.activate_tab(8).unwrap();
        let view = book::TabStripView {
            ratio: 470,
            first_sheet_id: Some(model.workbook.worksheets[6].sheet_id),
        };
        model.set_tab_strip_view(view);
        app.load(model, "Exemplo".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.sheet, 8);
        assert_eq!(app.tab_strip_view, view);
        assert!(visible_label(&output, "Movimentos do período 07").is_some());
        assert!(visible_label(&output, "Movimentos do período 06").is_none());

        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("layout.xlsx");
        app.save_path(&ctx, copy.clone());
        finish_job(&mut app, &ctx);
        let (reopened, limitations) = book::open(&copy).unwrap();
        let reopened_first = reopened.workbook.worksheets[6].sheet_id;
        assert!(limitations.is_empty());
        assert_eq!(reopened.active_tab(), 8);
        assert_eq!(
            reopened.tab_strip_view(),
            book::TabStripView {
                ratio: 470,
                first_sheet_id: Some(reopened_first)
            },
        );
        app.load(reopened, "layout.xlsx".into());
        frame(&mut app, &ctx, vec![]);
        let output = frame(&mut app, &ctx, vec![]);
        assert!(visible_label(&output, "Movimentos do período 07").is_some());
        assert!(visible_label(&output, "Movimentos do período 06").is_none());
    }

    #[test]
    fn compact_sheet_bar_keeps_the_add_button_and_lists_tabs_outside_the_strip() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        let last = "Relatório mensal de vendas";
        for name in [
            "Orçamento consolidado",
            "Anotações trimestrais",
            "Registros de compras",
            "Previsão de despesas",
            "Despesas de escritório",
            last,
        ] {
            model.add_sheet(name).unwrap();
        }
        app.load(model, "Exemplo".into());
        let size = Vec2::new(620., 460.);
        let label = |out: &egui::FullOutput, name| {
            out.shapes.iter().find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.job.text == name
                {
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    return shape.clip_rect.contains_rect(rect).then_some(rect.center());
                }
                None
            })
        };
        frame_at(&mut app, &ctx, size, vec![]);
        let output = frame_at(&mut app, &ctx, size, vec![]);
        let menu = label(&output, "Abas").unwrap();
        assert!(label(&output, last).is_none());
        let add = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::LineSegment { points, .. }
                    if points[0].x == points[1].x
                        && points[1].x > menu.x + 35.
                        && (points[1].y - points[0].y - 8.).abs() < 0.1
                        && (points[0].y - menu.y).abs() < 10.
                        && shape.clip_rect.contains(points[0])
                        && shape.clip_rect.contains(points[1]) =>
                {
                    Some(points[0].lerp(points[1], 0.5))
                }
                _ => None,
            })
            .expect("Botão de adicionar planilha visível na janela compacta");
        let click = |app: &mut App, pos| {
            for pressed in [true, false] {
                frame_at(
                    app,
                    &ctx,
                    size,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut app, menu);
        let popup = frame_at(&mut app, &ctx, size, vec![]);
        click(&mut app, label(&popup, last).unwrap());
        assert_eq!(app.sheet, 6);
        assert!(
            (0..36).any(|_| {
                let output = frame_at(&mut app, &ctx, size, vec![]);
                label(&output, last).is_some()
            }),
            "A aba escolhida deve rolar para a área visível"
        );
        click(&mut app, add);
        assert_eq!(app.sheet, 7);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.worksheets[7].name,
            "Planilha8"
        );
    }

    #[test]
    fn totals_toolbar_applies_a_total_and_undo_removes_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let mut model = book::blank();
        model.update_cell_with_text(0, 1, 1, "ID").unwrap();
        model.update_cell_with_number(0, 2, 1, 2.).unwrap();
        model.update_cell_with_number(0, 3, 1, 4.).unwrap();
        model
            .create_table(0, GridRange::between((1, 1), (3, 1)), "Registros", true)
            .unwrap();
        app.load(model, "Exemplo".into());
        app.select_cell((1, 1), false);
        let click_label = |app: &mut App, label: &str| {
            let output = frame(app, &ctx, vec![]);
            let pos = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .max_by(|a, b| a.y.total_cmp(&b.y))
                .unwrap();
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(app, &ctx, vec![egui::Event::PointerMoved(pos), click(true)]);
            frame(app, &ctx, vec![click(false)]);
        };
        click_label(&mut app, "Dados");
        click_label(&mut app, "Totais…");
        assert!(app.totals_dialog.is_some());
        frame(&mut app, &ctx, vec![]);
        click_label(&mut app, "Mostrar linha de totais");
        click_label(&mut app, "Aplicar");
        finish_job(&mut app, &ctx);
        let book = app.model.as_ref().unwrap();
        assert_eq!(book.workbook.tables["Registros"].totals_row_count, 1);
        assert_eq!(book.get_formatted_cell_value(0, 4, 1).unwrap(), "6");
        app.history(&ctx, false);
        finish_job(&mut app, &ctx);
        assert_eq!(
            app.model.as_ref().unwrap().workbook.tables["Registros"].totals_row_count,
            0
        );
    }
}
