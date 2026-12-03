use super::{
    Book, GridRange, HeaderFooterSections, HeaderFooterSettings, PageBreak, PageOrientation,
    PagePaper, PageSettings, PrintCellErrors, PrintPageOrder, PrintScaleMode, Result,
    evaluated_formula_error,
};
use crate::formula_rows::{LAST_COLUMN, LAST_ROW};
use ironcalc::base::types::{Cell, SheetState, SpillValue, Worksheet};
use std::{collections::HashMap, ops::Range};

const POINTS_PER_INCH: f64 = 72.;
const ROW_HEADING_WIDTH: f64 = 24.;
const COLUMN_HEADING_HEIGHT: f64 = 15.;

pub enum PrintScope<'a> {
    ActiveSheet(u32),
    Selection { sheet: u32, areas: &'a [GridRange] },
    Workbook,
}

#[derive(Default)]
pub struct PrintDocument {
    sheets: Vec<DocumentSheet>,
}

struct DocumentSheet {
    preview: PrintPreview,
    end: usize,
    first_number: i64,
}

#[derive(Clone, Copy)]
pub struct DocumentPage<'a> {
    pub preview: &'a PrintPreview,
    pub index: usize,
    pub number: i64,
    pub total: usize,
}

impl PrintDocument {
    fn push(&mut self, preview: PrintPreview) {
        let count = preview.page_count();
        if count == 0 {
            return;
        }
        let first_number = preview
            .settings
            .first_page_number
            .map(i64::from)
            .or_else(|| {
                self.sheets
                    .last()
                    .map(|sheet| sheet.first_number + sheet.preview.page_count() as i64)
            })
            .unwrap_or(1);
        self.sheets.push(DocumentSheet {
            preview,
            end: self.page_count() + count,
            first_number,
        });
    }

    pub fn page_count(&self) -> usize {
        self.sheets.last().map_or(0, |sheet| sheet.end)
    }

    pub fn page(&self, index: usize) -> Option<DocumentPage<'_>> {
        let sheet_index = self.sheets.partition_point(|sheet| sheet.end <= index);
        let sheet = self.sheets.get(sheet_index)?;
        let index = index - (sheet.end - sheet.preview.page_count());
        Some(DocumentPage {
            preview: &sheet.preview,
            index,
            number: sheet.first_number + index as i64,
            total: self.page_count(),
        })
    }
}

impl<'a> DocumentPage<'a> {
    pub(crate) fn single_sheet(preview: &'a PrintPreview, index: usize) -> Option<Self> {
        (index < preview.page_count()).then(|| Self {
            preview,
            index,
            number: i64::from(preview.settings.first_page_number.unwrap_or(1)) + index as i64,
            total: preview.page_count(),
        })
    }
}

pub struct PrintPreview {
    sheet: u32,
    pub settings: PageSettings,
    pub paper_name: &'static str,
    pub paper_size: [f64; 2],
    pub scale: f64,
    header_footer: HeaderFooterSettings,
    rows: Axis,
    pub(crate) row_styles: HashMap<i32, i32>,
    columns: Axis,
    areas: Vec<AreaPages>,
}

#[derive(Debug, PartialEq)]
pub struct PreviewPage {
    pub body: GridRange,
    pub number: i64,
    pub rows: Vec<PrintedLine>,
    pub columns: Vec<PrintedLine>,
    /// Page coordinates in points, before applying the on-screen zoom.
    pub origin: [f64; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintedLine {
    pub index: i32,
    pub start: f64,
    pub end: f64,
}

enum Axis {
    Dense(Vec<f64>),
    Runs(Vec<AxisRun>),
}

struct AxisRun {
    start: i32,
    offset: f64,
    size: f64,
}

#[derive(Clone)]
struct AxisPage {
    body: Range<i32>,
    titles: Range<i32>,
    manual_start: Option<i32>,
}

struct AreaPages {
    range: GridRange,
    rows: Vec<AxisPage>,
    columns: Vec<AxisPage>,
    end: usize,
}

/// A page boundary drawn above a row or to the left of a column in the worksheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridPageEdge {
    Outline,
    Automatic,
    Manual { before: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPrintPage {
    pub area: GridRange,
    pub body: GridRange,
    pub number: i64,
    pub top: GridPageEdge,
    pub left: GridPageEdge,
    pub last_row_page: bool,
    pub last_column_page: bool,
}

impl Book {
    pub fn print_preview(&self, sheet: u32) -> Result<PrintPreview> {
        self.print_sheet_preview(sheet, None, false)
    }

    pub fn print_document(
        &self,
        scope: PrintScope<'_>,
        ignore_area: bool,
    ) -> Result<PrintDocument> {
        let mut document = PrintDocument::default();
        match scope {
            PrintScope::ActiveSheet(sheet) => {
                document.push(self.print_sheet_preview(sheet, None, ignore_area)?);
            }
            PrintScope::Selection { sheet, areas } => {
                document.push(self.print_sheet_preview(sheet, Some(areas), true)?);
            }
            PrintScope::Workbook => {
                for (index, sheet) in self.workbook.worksheets.iter().enumerate() {
                    let sheet_number = index as u32;
                    let has_area = !ignore_area
                        && self
                            .print_layouts
                            .get(&sheet_number)
                            .is_some_and(|layout| layout.ranges.has("_xlnm.Print_Area"));
                    if sheet.state == SheetState::Visible
                        && (!sheet.sheet_data.is_empty() || has_area)
                    {
                        let preview = self
                            .print_sheet_preview(sheet_number, None, ignore_area)
                            .map_err(|error| format!("Aba «{}». {error}", sheet.name))?;
                        document.push(preview);
                    }
                }
            }
        }
        Ok(document)
    }

    fn print_sheet_preview(
        &self,
        sheet: u32,
        selection: Option<&[GridRange]>,
        ignore_area: bool,
    ) -> Result<PrintPreview> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let ranges = self.print_layouts.get(&sheet).map(|layout| &layout.ranges);
        let saved_areas = ranges.filter(|_| !ignore_area);
        let [row_titles, column_titles] =
            ranges.map_or([None; 2], |ranges| ranges.preview_titles());
        let areas = if let Some(selection) = selection {
            selection
                .iter()
                .copied()
                .map(|area| selection_print_area(worksheet, area))
                .collect::<Result<Vec<GridRange>>>()?
        } else {
            let used = (saved_areas.is_none_or(|ranges| ranges.preview_needs_used_size())
                && !worksheet.sheet_data.is_empty())
            .then(|| worksheet.dimension());
            let last_row = used.as_ref().map_or(1, |size| size.max_row);
            let last_column = used.as_ref().map_or(1, |size| size.max_column);
            let mut areas = saved_areas
                .map(|ranges| ranges.preview_areas(last_row, last_column))
                .transpose()?
                .unwrap_or_default();
            if areas.is_empty() && used.is_some() {
                areas.push(GridRange::between((1, 1), (last_row, last_column)));
            }
            areas
        };
        let settings = self.page_settings(sheet);
        let paper = match settings.paper {
            PagePaper::PrinterDefault => ("A4 · padrão da prévia", 210. / 25.4, 297. / 25.4),
            PagePaper::Standard(1) => ("Carta", 8.5, 11.),
            PagePaper::Standard(3) => ("Tabloide", 11., 17.),
            PagePaper::Standard(5) => ("Legal", 8.5, 14.),
            PagePaper::Standard(8) => ("A3", 297. / 25.4, 420. / 25.4),
            PagePaper::Standard(9) => ("A4", 210. / 25.4, 297. / 25.4),
            PagePaper::Standard(11) => ("A5", 148. / 25.4, 210. / 25.4),
            _ => return Err("Para visualizar, escolha um tamanho de papel padrão.".into()),
        };
        let mut paper_size = [paper.1 * POINTS_PER_INCH, paper.2 * POINTS_PER_INCH];
        if settings.orientation == PageOrientation::Landscape {
            paper_size.swap(0, 1);
        }
        let max_row = areas.iter().map(|area| area.bottom).max().unwrap_or(0);
        let max_column = areas.iter().map(|area| area.right).max().unwrap_or(0);
        let row_count = max_row.max(row_titles.map_or(0, |(_, last)| last)) as usize;
        let column_count = max_column.max(column_titles.map_or(0, |(_, last)| last)) as usize;
        let mut rows = vec![15.; row_count];
        let mut row_styles = HashMap::new();
        for row in &worksheet.rows {
            if let Some(height) = rows.get_mut((row.r - 1) as usize) {
                *height = if row.hidden { 0. } else { row.height };
                if row.custom_format {
                    row_styles.insert(row.r, row.s);
                }
            }
        }
        hide_outlined(&mut rows, &worksheet.outline.rows);
        let mut columns = vec![48.; column_count];
        for col in &worksheet.cols {
            let start = ((col.min - 1) as usize).min(column_count);
            let end = (col.max as usize).min(column_count);
            let width = if col.hidden {
                0.
            } else if col.custom_width {
                // XLSX width is in units of the default font's maximum digit width.
                let digit_width = 7.;
                ((col.width + (128_f64 / digit_width).floor() / 256.) * digit_width).floor() * 0.75
            } else {
                48.
            };
            columns[start..end].fill(width);
        }
        hide_outlined(&mut columns, &worksheet.outline.columns);

        let mut preview = PrintPreview {
            sheet,
            settings,
            paper_name: paper.0,
            paper_size,
            scale: f64::from(settings.scale.percentage) / 100.,
            header_footer: self.print_header_footer(sheet)?,
            rows: Axis::new(rows),
            row_styles,
            columns: Axis::new(columns),
            areas: Vec::new(),
        };
        let available = preview.printable_size();
        if available
            .into_iter()
            .any(|length| !length.is_finite() || length <= 0.)
        {
            return Err("As margens ocupam todo o papel. Ajuste a configuração da página.".into());
        }
        let [heading_width, heading_height] = preview.heading_size();
        let (row_breaks, column_breaks) = self.page_breaks(sheet);
        let fitting = settings.scale.mode == PrintScaleMode::FitPages;
        let pagination = |area: &GridRange, scale: f64| {
            (
                preview.rows.pages(
                    area.top..area.bottom + 1,
                    row_titles,
                    available[1] / scale - heading_height,
                    (!fitting).then_some(row_breaks).unwrap_or_default(),
                    area.left..area.right + 1,
                ),
                preview.columns.pages(
                    area.left..area.right + 1,
                    column_titles,
                    available[0] / scale - heading_width,
                    (!fitting).then_some(column_breaks).unwrap_or_default(),
                    area.top..area.bottom + 1,
                ),
            )
        };
        let scale = if fitting {
            let fits = |percent| {
                areas.iter().all(|area| {
                    let (rows, columns) = pagination(area, f64::from(percent) / 100.);
                    (settings.scale.height == 0 || rows.len() <= settings.scale.height as usize)
                        && (settings.scale.width == 0
                            || columns.len() <= settings.scale.width as usize)
                })
            };
            let (mut low, mut high) = (10, 100);
            while low < high {
                let mid = (low + high + 1) / 2;
                if fits(mid) {
                    low = mid;
                } else {
                    high = mid - 1;
                }
            }
            f64::from(low) / 100.
        } else {
            preview.scale
        };
        let mut end = 0;
        let pages = areas
            .into_iter()
            .filter_map(|area| {
                let (rows, columns) = pagination(&area, scale);
                if rows.is_empty() || columns.is_empty() {
                    return None;
                }
                end += rows.len() * columns.len();
                Some(AreaPages {
                    range: area,
                    rows,
                    columns,
                    end,
                })
            })
            .collect();
        preview.scale = scale;
        preview.areas = pages;
        Ok(preview)
    }

    pub fn print_cell_text(
        &self,
        sheet: u32,
        row: i32,
        column: i32,
        errors: PrintCellErrors,
    ) -> String {
        let is_error = errors != PrintCellErrors::Displayed
            && self
                .workbook
                .worksheet(sheet)
                .ok()
                .is_some_and(|worksheet| {
                    worksheet.sheet_data.cell(row, column).is_some_and(|cell| {
                        matches!(
                            &*cell,
                            Cell::ErrorCell { .. }
                                | Cell::SpillCell {
                                    v: SpillValue::Error(_),
                                    ..
                                }
                        ) || evaluated_formula_error(&cell).is_some()
                    })
                });
        if is_error {
            return match errors {
                PrintCellErrors::Blank => "",
                PrintCellErrors::Dash => "--",
                _ => "#N/D",
            }
            .into();
        }
        self.get_formatted_cell_value(sheet, row, column)
            .unwrap_or_default()
    }
}

fn selection_print_area(worksheet: &Worksheet, mut area: GridRange) -> Result<GridRange> {
    area.validate()?;
    let all_rows = (area.top, area.bottom) == (1, LAST_ROW);
    let all_columns = (area.left, area.right) == (1, LAST_COLUMN);
    match (all_rows, all_columns) {
        (true, true) => {
            let used = worksheet.dimension();
            area.bottom = used.max_row;
            area.right = used.max_column;
        }
        (true, false) => {
            area.bottom = worksheet
                .sheet_data
                .row_indices_in_band(area.left, area.right)
                .last()
                .unwrap_or(1);
        }
        (false, true) => {
            area.right = worksheet
                .sheet_data
                .cells_in_rectangle(area.top, 1, area.bottom, LAST_COLUMN)
                .map(|(_, column, _)| column)
                .max()
                .unwrap_or(1);
        }
        (false, false) => {}
    }
    Ok(area)
}

fn hide_outlined(sizes: &mut [f64], outline: &ironcalc::base::outline::AxisOutline) {
    for &(first, last) in outline.hidden_spans() {
        let start = ((first - 1) as usize).min(sizes.len());
        let end = (last as usize).min(sizes.len());
        sizes[start..end].fill(0.);
    }
}

impl PrintPreview {
    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    pub fn page_count(&self) -> usize {
        self.areas.last().map_or(0, |area| area.end)
    }

    /// Only visit pages with at least one displayed row and column. Frozen panes can
    /// cause large gaps in these lists, so a bounding rectangle can be misleading.
    pub fn grid_pages(&self, rows: &[i32], columns: &[i32]) -> Vec<GridPrintPage> {
        fn displayed_pages(axis: &[AxisPage], indices: &[i32]) -> Vec<usize> {
            let mut pages = Vec::new();
            for &index in indices {
                let page = axis.partition_point(|page| page.body.end <= index);
                if pages.last() != Some(&page)
                    && axis
                        .get(page)
                        .is_some_and(|page| page.body.contains(&index))
                {
                    pages.push(page);
                }
            }
            pages
        }
        fn leading_edge(index: usize, page: &AxisPage) -> GridPageEdge {
            if index == 0 {
                GridPageEdge::Outline
            } else {
                page.manual_start
                    .map_or(GridPageEdge::Automatic, |before| GridPageEdge::Manual {
                        before,
                    })
            }
        }

        let mut pages = Vec::new();
        let mut first = i64::from(self.settings.first_page_number.unwrap_or(1));
        let mut previous_end = 0;
        for area in &self.areas {
            let selected_rows = displayed_pages(&area.rows, rows);
            let selected_columns = displayed_pages(&area.columns, columns);
            for row in selected_rows {
                let row_page = &area.rows[row];
                for &column in &selected_columns {
                    let col_page = &area.columns[column];
                    let offset = match self.settings.page_order {
                        PrintPageOrder::DownThenOver => column * area.rows.len() + row,
                        PrintPageOrder::OverThenDown => row * area.columns.len() + column,
                    };
                    pages.push(GridPrintPage {
                        area: area.range,
                        body: GridRange {
                            top: row_page.body.start,
                            bottom: self.rows.last_visible(&row_page.body),
                            left: col_page.body.start,
                            right: self.columns.last_visible(&col_page.body),
                        },
                        number: first + offset as i64,
                        top: leading_edge(row, row_page),
                        left: leading_edge(column, col_page),
                        last_row_page: row + 1 == area.rows.len(),
                        last_column_page: column + 1 == area.columns.len(),
                    });
                }
            }
            first += (area.end - previous_end) as i64;
            previous_end = area.end;
        }
        pages
    }

    pub fn heading_size(&self) -> [f64; 2] {
        if self.settings.print_headings {
            [ROW_HEADING_WIDTH, COLUMN_HEADING_HEIGHT]
        } else {
            [0., 0.]
        }
    }

    pub fn page_text(&self, index: usize) -> (&HeaderFooterSections, &HeaderFooterSections) {
        let settings = &self.header_footer;
        let text = if index == 0 && settings.different_first {
            &settings.first
        } else if index % 2 == 1 && settings.different_even {
            &settings.even
        } else {
            &settings.regular
        };
        (&text.header, &text.footer)
    }

    pub fn header_footer_scale(&self) -> f64 {
        if self.header_footer.scale_with_document {
            self.scale
        } else {
            1.
        }
    }

    pub fn header_footer_horizontal_margins(&self) -> [f64; 2] {
        let margins = if self.header_footer.align_with_margins {
            self.settings.margins
        } else {
            super::PageMargins::default()
        };
        [
            margins.left * POINTS_PER_INCH,
            margins.right * POINTS_PER_INCH,
        ]
    }

    fn printable_size(&self) -> [f64; 2] {
        let margins = self.settings.margins;
        [
            self.paper_size[0] - (margins.left + margins.right) * POINTS_PER_INCH,
            self.paper_size[1] - (margins.top + margins.bottom) * POINTS_PER_INCH,
        ]
    }

    pub fn page(&self, index: usize) -> Option<PreviewPage> {
        let area_index = self.areas.partition_point(|area| area.end <= index);
        let area = self.areas.get(area_index)?;
        let local = index - area_index.checked_sub(1).map_or(0, |p| self.areas[p].end);
        let (row, column) = match self.settings.page_order {
            PrintPageOrder::DownThenOver => (local % area.rows.len(), local / area.rows.len()),
            PrintPageOrder::OverThenDown => {
                (local / area.columns.len(), local % area.columns.len())
            }
        };
        let row = &area.rows[row];
        let column = &area.columns[column];
        let margins = self.settings.margins;
        let [heading_width, heading_height] = self.heading_size();
        let available = self.printable_size();
        let centering = |axis: &Axis, page: &AxisPage, heading: f64, available: f64, enabled| {
            if enabled {
                let occupied =
                    (axis.length(&page.titles) + axis.length(&page.body) + heading) * self.scale;
                (available - occupied).max(0.) / 2.
            } else {
                0.
            }
        };
        Some(PreviewPage {
            number: i64::from(self.settings.first_page_number.unwrap_or(1)) + index as i64,
            body: GridRange {
                top: row.body.start,
                bottom: row.body.end - 1,
                left: column.body.start,
                right: column.body.end - 1,
            },
            rows: self.rows.lines(row, heading_height),
            columns: self.columns.lines(column, heading_width),
            origin: [
                margins.left * POINTS_PER_INCH
                    + centering(
                        &self.columns,
                        column,
                        heading_width,
                        available[0],
                        self.settings.center_horizontally,
                    ),
                margins.top * POINTS_PER_INCH
                    + centering(
                        &self.rows,
                        row,
                        heading_height,
                        available[1],
                        self.settings.center_vertically,
                    ),
            ],
        })
    }
}

impl Axis {
    fn new(mut sizes: Vec<f64>) -> Self {
        for size in &mut sizes {
            *size = if size.is_finite() { size.max(0.) } else { 0. };
        }
        // Uniform rows take very little space, while highly customized sheets
        // keep direct indexing with a dense prefix array.
        let max_runs = 1 + sizes.len() / 8;
        let mut runs = vec![AxisRun {
            start: 1,
            offset: 0.,
            size: 0.,
        }];
        let mut offset = 0.;
        for (index, &size) in sizes.iter().enumerate() {
            if runs.last().is_some_and(|run| run.size != size) {
                let start = index as i32 + 1;
                if start == 1 {
                    runs[0].size = size;
                } else if runs.len() >= max_runs {
                    let mut offset = 0.;
                    for size in &mut sizes {
                        let next = offset + *size;
                        *size = offset;
                        offset = next;
                    }
                    sizes.push(offset);
                    return Self::Dense(sizes);
                } else {
                    runs.push(AxisRun {
                        start,
                        offset,
                        size,
                    });
                }
            }
            offset += size;
        }
        Self::Runs(runs)
    }

    fn offset(&self, index: i32) -> f64 {
        match self {
            Self::Dense(offsets) => offsets[(index - 1) as usize],
            Self::Runs(runs) => {
                let run = &runs[runs.partition_point(|run| run.start <= index) - 1];
                run.offset + run.size * f64::from(index - run.start)
            }
        }
    }

    fn length(&self, span: &Range<i32>) -> f64 {
        self.offset(span.end) - self.offset(span.start)
    }

    fn visible_from(&self, span: Range<i32>) -> i32 {
        let origin = self.offset(span.start);
        if self.offset(span.end) == origin {
            return span.end;
        }
        if self.offset(span.start + 1) > origin {
            return span.start;
        }
        self.first_past(span, origin) - 1
    }

    fn last_visible(&self, span: &Range<i32>) -> i32 {
        self.first_past(
            span.start + 1..span.end + 1,
            self.offset(span.end).next_down(),
        ) - 1
    }

    fn first_past(&self, span: Range<i32>, target: f64) -> i32 {
        if let Self::Dense(offsets) = self {
            let limits = (span.start - 1) as usize..(span.end - 1) as usize;
            return span.start + offsets[limits].partition_point(|&offset| offset <= target) as i32;
        }
        let (mut first, mut end) = (span.start, span.end);
        while first < end {
            let mid = first + (end - first) / 2;
            if self.offset(mid) <= target {
                first = mid + 1;
            } else {
                end = mid;
            }
        }
        first
    }

    fn pages(
        &self,
        area: Range<i32>,
        title: Option<(i32, i32)>,
        capacity: f64,
        breaks: &[PageBreak],
        across: Range<i32>,
    ) -> Vec<AxisPage> {
        let mut pages = Vec::new();
        let mut start = self.visible_from(area.clone());
        let mut manual_start = None;
        let mut breaks = breaks
            .iter()
            .filter(|entry| entry.manual && entry.intersects(across.start, across.end - 1))
            .peekable();
        while start < area.end {
            while breaks.peek().is_some_and(|entry| entry.before <= start) {
                breaks.next();
            }
            let titles = title.map_or(1..1, |(first, last)| {
                if first >= area.end {
                    first..last + 1
                } else {
                    first..(last + 1).min(start).max(first)
                }
            });
            let limit = breaks
                .peek()
                .map_or(area.end, |entry| entry.before.min(area.end));
            let room = (capacity - self.length(&titles)).max(0.);
            let target = self.offset(start) + room + 1e-7;
            let last_fitting = self.first_past(start + 1..limit + 1, target) - 1;
            let end = self.visible_from(last_fitting.max(start + 1)..area.end);
            pages.push(AxisPage {
                body: start..end,
                titles,
                manual_start,
            });
            manual_start = (limit < area.end && limit <= end).then_some(limit);
            start = end;
        }
        pages
    }

    fn lines(&self, page: &AxisPage, heading: f64) -> Vec<PrintedLine> {
        let mut lines = Vec::new();
        let mut start = heading;
        for span in [&page.titles, &page.body] {
            let mut index = self.visible_from(span.clone());
            while index < span.end {
                let end = start + self.offset(index + 1) - self.offset(index);
                lines.push(PrintedLine { index, start, end });
                start = end;
                index = self.visible_from(index + 1..span.end);
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{PageBreakAction, PageBreakDirection, PrintScale, blank};

    #[test]
    fn page_break_grid_retains_manual_cuts_after_hidden_lines_and_skips_undisplayed_pages() {
        let mut book = blank();
        book.set_user_input(0, 250, 20, "Fim".into()).unwrap();
        let area = GridRange::between((1, 1), (250, 20));
        book.edit_print_area(0, Some(area)).unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((4, 1), (4, 16_384)),
            PageBreakAction::Insert,
        )
        .unwrap();
        let sheet = book.workbook.worksheet_mut(0).unwrap();
        for row in 4..=6 {
            sheet.set_row_hidden(row, true).unwrap();
        }
        let preview = book.print_preview(0).unwrap();
        let display = preview.grid_pages(&[1, 7, 249], &[2]);
        assert_eq!(display.len(), 3);
        assert_eq!(display[0].body.bottom, 3);
        assert_eq!(display[1].top, GridPageEdge::Manual { before: 4 });
        assert_eq!(display[1].body.top, 7);
        assert_eq!(display[2].top, GridPageEdge::Automatic);
        assert!(display[2].number > display[1].number + 1);
        let first = preview.page((display[1].number - 1) as usize).unwrap();
        assert_eq!(first.body.top, display[1].body.top);

        let mut moved = book
            .move_page_break(
                0,
                PageBreakDirection::Horizontal,
                area,
                7,
                Some(4),
                Some(10),
            )
            .unwrap()
            .unwrap();
        assert_eq!(book.page_breaks(0).0[0].before, 10);
        moved.swap(&mut book).unwrap();
        assert_eq!(book.page_breaks(0).0[0].before, 4);
    }

    #[test]
    fn moving_an_automatic_cut_creates_a_manual_cut_and_fit_preserves_it() {
        let mut book = blank();
        let area = GridRange::between((1, 1), (120, 4));
        book.edit_print_area(0, Some(area)).unwrap();
        let rows: Vec<_> = (1..=120).collect();
        let pages = book.print_preview(0).unwrap().grid_pages(&rows, &[1]);
        let cut = pages
            .iter()
            .find(|page| page.top == GridPageEdge::Automatic)
            .unwrap()
            .body
            .top;
        let shifted = cut - 3;
        assert!(
            book.move_page_break(0, PageBreakDirection::Horizontal, area, cut, None, None,)
                .unwrap()
                .is_none()
        );
        let mut moved = book
            .move_page_break(
                0,
                PageBreakDirection::Horizontal,
                area,
                cut,
                None,
                Some(shifted),
            )
            .unwrap()
            .unwrap();
        assert_eq!(book.page_breaks(0).0[0].before, shifted);
        assert_eq!(
            book.print_preview(0).unwrap().page(0).unwrap().body.bottom,
            shifted - 1
        );

        let mut settings = book.page_settings(0);
        settings.scale.mode = PrintScaleMode::FitPages;
        book.edit_print_configuration(0, settings, None).unwrap();
        assert!(
            book.move_page_break(
                0,
                PageBreakDirection::Horizontal,
                area,
                shifted,
                Some(shifted),
                None,
            )
            .unwrap()
            .is_none()
        );
        assert!(book.page_breaks(0).0[0].manual);
        moved.swap(&mut book).unwrap();
        assert!(book.page_breaks(0).0.is_empty());
    }

    #[test]
    fn workbook_keeps_sheet_order_paper_and_continuous_numbering_with_explicit_resets() {
        let mut book = blank();
        for name in ["Paisagem", "Oculta", "Vazia", "Final"] {
            book.add_sheet(name).unwrap();
        }
        for sheet in [0, 1, 2, 4] {
            book.set_user_input(sheet, 1, 1, format!("Dados {sheet}"))
                .unwrap();
        }
        book.workbook.worksheets[2].state = SheetState::VeryHidden;
        book.set_user_input(0, 8, 1, "Segunda página".into())
            .unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((5, 1), (5, 1)),
            PageBreakAction::Insert,
        )
        .unwrap();
        book.edit_page_settings(
            0,
            PageSettings {
                first_page_number: Some(7),
                ..Default::default()
            },
        )
        .unwrap();
        book.edit_page_settings(
            1,
            PageSettings {
                orientation: PageOrientation::Landscape,
                paper: PagePaper::Standard(5),
                ..Default::default()
            },
        )
        .unwrap();
        let document = book.print_document(PrintScope::Workbook, false).unwrap();
        let pages: Vec<_> = (0..document.page_count())
            .map(|index| document.page(index).unwrap())
            .collect();
        assert_eq!(
            pages
                .iter()
                .map(|page| page.preview.sheet())
                .collect::<Vec<_>>(),
            [0, 0, 1, 4]
        );
        assert_eq!(
            pages.iter().map(|page| page.number).collect::<Vec<_>>(),
            [7, 8, 9, 10]
        );
        assert_eq!(pages[2].preview.paper_size, [1008., 612.]);
        assert_eq!(pages[2].index, 0);
        assert_eq!(pages[2].total, 4);
        assert!(document.page(4).is_none());
        book.edit_page_settings(
            1,
            PageSettings {
                first_page_number: Some(20),
                ..book.page_settings(1)
            },
        )
        .unwrap();
        let document = book.print_document(PrintScope::Workbook, false).unwrap();
        assert_eq!(document.page(2).unwrap().number, 20);
        assert_eq!(document.page(3).unwrap().number, 21);
    }

    #[test]
    fn selection_respects_separate_areas_and_hidden_rows_with_saved_settings_intact() {
        let mut book = blank();
        book.set_user_input(0, 1, 1, "Título".into()).unwrap();
        book.set_user_input(0, 10, 3, "Primeira escolha".into())
            .unwrap();
        book.set_user_input(0, 20, 3, "Segunda escolha".into())
            .unwrap();
        let saved = GridRange::between((1, 1), (5, 1));
        book.edit_print_area(0, Some(saved)).unwrap();
        book.edit_print_titles(0, "$1:$1", "$A:$A").unwrap();
        book.edit_rows_hidden(0, 11, 11, true).unwrap();
        let chosen = [
            GridRange::between((10, 3), (11, 3)),
            GridRange::between((20, 3), (20, 3)),
        ];
        let document = book
            .print_document(
                PrintScope::Selection {
                    sheet: 0,
                    areas: &chosen,
                },
                false,
            )
            .unwrap();
        assert_eq!(document.page_count(), 2);
        let area = document.page(0).unwrap();
        let page = area.preview.page(area.index).unwrap();
        assert_eq!(
            page.rows.iter().map(|row| row.index).collect::<Vec<_>>(),
            [1, 10]
        );
        assert_eq!(
            page.columns.iter().map(|col| col.index).collect::<Vec<_>>(),
            [1, 3]
        );
        let second = document.page(1).unwrap();
        assert_eq!(second.preview.page(second.index).unwrap().body, chosen[1]);
        assert_eq!(book.print_area_reference(0).as_deref(), Some("$A$1:$A$5"));
        assert_eq!(book.print_title_references(0).unwrap(), ["$1:$1", "$A:$A"]);
        let document = book
            .print_document(PrintScope::ActiveSheet(0), true)
            .unwrap();
        let area = document.page(0).unwrap();
        assert_eq!(area.preview.page(area.index).unwrap().body.bottom, 20);
        let document = book
            .print_document(PrintScope::ActiveSheet(0), false)
            .unwrap();
        let area = document.page(0).unwrap();
        assert_eq!(area.preview.page(area.index).unwrap().body, saved);
        book.set_user_input(0, 500_000, 1, "Fora da coluna escolhida".into())
            .unwrap();
        book.set_user_input(0, 4, LAST_COLUMN, "Fora da linha escolhida".into())
            .unwrap();
        let column = [GridRange::between((1, 3), (LAST_ROW, 3))];
        let document = book
            .print_document(
                PrintScope::Selection {
                    sheet: 0,
                    areas: &column,
                },
                false,
            )
            .unwrap();
        assert_eq!(document.page_count(), 1);
        let area = document.page(0).unwrap();
        assert_eq!(area.preview.page(area.index).unwrap().body.bottom, 20);
        let row = [GridRange::between((10, 1), (10, LAST_COLUMN))];
        let document = book
            .print_document(
                PrintScope::Selection {
                    sheet: 0,
                    areas: &row,
                },
                false,
            )
            .unwrap();
        assert_eq!(document.page_count(), 1);
        let area = document.page(0).unwrap();
        assert_eq!(area.preview.page(area.index).unwrap().body.right, 3);
    }

    #[test]
    fn long_uniform_and_hidden_runs_allocate_only_a_few_offsets() {
        let mut heights = vec![15.; 1_000_000];
        heights[2..800_000].fill(0.);
        let axis = Axis::new(heights);
        assert!(matches!(&axis, Axis::Runs(runs) if runs.len() == 3));
        assert_eq!(axis.offset(1_000_001), 15. * 200_002.);
        assert_eq!(axis.visible_from(3..1_000_001), 800_001);
        let dense = Axis::new(vec![15., 0., 24., 0., 15., 0., 24., 0.]);
        assert!(matches!(dense, Axis::Dense(_)));
        assert_eq!(dense.visible_from(2..9), 3);
        assert_eq!(dense.visible_from(8..9), 9);
    }

    #[test]
    fn lays_out_pages_in_both_orders_with_repeated_titles_and_hidden_dimensions() {
        let mut book = blank();
        let area = GridRange::between((1, 1), (7, 6));
        book.edit_print_area(0, Some(area)).unwrap();
        book.edit_print_titles(0, "$1:$2", "$A:$A").unwrap();
        book.edit_rows_hidden(0, 3, 3, true).unwrap();
        book.edit_columns_hidden(0, 2, 2, true).unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((5, 4), (5, 4)),
            PageBreakAction::Insert,
        )
        .unwrap();
        let mut settings = PageSettings {
            first_page_number: Some(7),
            print_headings: true,
            ..Default::default()
        };
        book.edit_page_settings(0, settings).unwrap();
        let preview = book.print_preview(0).unwrap();
        assert_eq!(preview.page_count(), 4);
        assert!(preview.page(4).is_none());
        assert_eq!(preview.page(1).unwrap().number, 8);
        assert_eq!(
            preview.page(1).unwrap().body,
            GridRange::between((5, 1), (7, 3))
        );
        let page = preview.page(3).unwrap();
        assert_eq!(
            page.rows.iter().map(|row| row.index).collect::<Vec<_>>(),
            [1, 2, 5, 6, 7]
        );
        assert_eq!(
            page.columns.iter().map(|col| col.index).collect::<Vec<_>>(),
            [1, 4, 5, 6]
        );
        assert_eq!(page.rows[0].start, COLUMN_HEADING_HEIGHT);
        assert_eq!(page.columns[0].start, ROW_HEADING_WIDTH);
        settings.page_order = PrintPageOrder::OverThenDown;
        book.edit_page_settings(0, settings).unwrap();
        assert_eq!(
            book.print_preview(0).unwrap().page(1).unwrap().body,
            GridRange::between((1, 4), (4, 6))
        );
    }

    #[test]
    fn fit_shrinks_an_area_and_ignores_manual_breaks() {
        let mut book = blank();
        let area = GridRange::between((1, 1), (60, 24));
        book.edit_print_area(0, Some(area)).unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((3, 4), (3, 4)),
            PageBreakAction::Insert,
        )
        .unwrap();
        let settings = PageSettings {
            paper: PagePaper::Standard(9),
            orientation: PageOrientation::Landscape,
            scale: PrintScale {
                mode: PrintScaleMode::FitPages,
                ..PrintScale::default()
            },
            ..Default::default()
        };
        book.edit_page_settings(0, settings).unwrap();
        let preview = book.print_preview(0).unwrap();
        assert_eq!(preview.page_count(), 1);
        assert_eq!(preview.page(0).unwrap().body, area);
        assert!(preview.paper_size[0] > preview.paper_size[1]);
        assert!(preview.scale > 0.5 && preview.scale < 0.6);
        assert_eq!(book.page_breaks(0).0[0].before, 3);
        assert_eq!(book.page_breaks(0).1[0].before, 4);
        book.edit_print_area(0, Some(GridRange::between((1, 1), (5, 2))))
            .unwrap();
        assert_eq!(book.print_preview(0).unwrap().scale, 1.);
    }

    #[test]
    fn disjoint_areas_follow_the_saved_order_and_empty_sheets_have_no_pages() {
        let mut book = blank();
        assert_eq!(book.print_preview(0).unwrap().page_count(), 0);
        let sheet = book.workbook.worksheet(0).unwrap().name.clone();
        book.print_layouts
            .entry(0)
            .or_default()
            .ranges
            .read(
                "_xlnm.Print_Area",
                &format!("'{sheet}'!$K$3:$L$5,'{sheet}'!$B$2:$C$3"),
                &sheet,
            )
            .unwrap();
        let preview = book.print_preview(0).unwrap();
        assert_eq!(preview.page_count(), 2);
        assert_eq!(
            preview.page(0).unwrap().body,
            GridRange::between((3, 11), (5, 12))
        );
        assert_eq!(
            preview.page(1).unwrap().body,
            GridRange::between((2, 2), (3, 3))
        );
        book.edit_rows_hidden(0, 2, 5, true).unwrap();
        assert_eq!(book.print_preview(0).unwrap().page_count(), 0);
    }

    #[test]
    fn treats_print_errors_and_alternating_text_without_mutating_the_sheet() {
        let mut book = blank();
        book.set_user_input(0, 1, 1, "=1/0".into()).unwrap();
        book.evaluate();
        assert_eq!(
            book.print_cell_text(0, 1, 1, PrintCellErrors::Displayed),
            "#DIV/0!"
        );
        assert_eq!(book.print_cell_text(0, 1, 1, PrintCellErrors::Dash), "--");
        assert_eq!(book.print_cell_text(0, 1, 1, PrintCellErrors::Blank), "");
        assert_eq!(
            book.print_cell_text(0, 1, 1, PrintCellErrors::NotAvailable),
            "#N/D"
        );
        let mut header = HeaderFooterSettings {
            different_first: true,
            different_even: true,
            ..Default::default()
        };
        header.first.header.center = "Primeira".into();
        header.even.header.center = "Par".into();
        header.regular.header.center = "Regular".into();
        book.edit_print_configuration(0, book.page_settings(0), Some(&header))
            .unwrap();
        let preview = book.print_preview(0).unwrap();
        assert_eq!(preview.page_text(0).0.center, "Primeira");
        assert_eq!(preview.page_text(1).0.center, "Par");
        assert_eq!(preview.page_text(2).0.center, "Regular");
        assert_eq!(book.get_formatted_cell_value(0, 1, 1).unwrap(), "#DIV/0!");
    }

    #[test]
    fn paginates_half_a_million_rows_and_skips_large_hidden_spans() {
        let mut book = blank();
        book.edit_print_area(0, Some(GridRange::between((1, 1), (500_000, 2))))
            .unwrap();
        book.edit_rows_hidden(0, 2, 400_001, true).unwrap();
        let preview = book.print_preview(0).unwrap();
        assert!(preview.page_count() > 2_000 && preview.page_count() < 3_000);
        let page = preview.page(0).unwrap();
        assert_eq!(page.rows[0].index, 1);
        assert_eq!(page.rows[1].index, 400_002);
        let last = preview.page(preview.page_count() - 1).unwrap();
        assert_eq!(last.rows.last().unwrap().index, 500_000);
    }
}
