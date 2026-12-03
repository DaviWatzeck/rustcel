use super::{
    Book, GridRange, HeaderFooterSections, HeaderFooterSettings, PageBreak, PageOrientation,
    PagePaper, PageSettings, PrintCellErrors, PrintPageOrder, PrintScaleMode, Result,
    evaluated_formula_error,
};
use ironcalc::base::types::{Cell, SpillValue};
use std::ops::Range;

const POINTS_PER_INCH: f64 = 72.;
const ROW_HEADING_WIDTH: f64 = 24.;
const COLUMN_HEADING_HEIGHT: f64 = 15.;

pub struct PrintPreview {
    sheet: u32,
    pub settings: PageSettings,
    pub paper_name: &'static str,
    pub paper_size: [f64; 2],
    pub scale: f64,
    header_footer: HeaderFooterSettings,
    rows: Axis,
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

#[derive(Default)]
struct Axis {
    offsets: Vec<f64>,
}

#[derive(Clone)]
struct AxisPage {
    body: Range<i32>,
    titles: Range<i32>,
}

struct AreaPages {
    rows: Vec<AxisPage>,
    columns: Vec<AxisPage>,
    end: usize,
}

impl Book {
    pub fn print_preview(&self, sheet: u32) -> Result<PrintPreview> {
        let worksheet = self.workbook.worksheet(sheet)?;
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
        let ranges = self.print_layouts.get(&sheet).map(|layout| &layout.ranges);
        let [row_titles, column_titles] =
            ranges.map_or([None; 2], |ranges| ranges.preview_titles());
        let used = (ranges.is_none_or(|ranges| ranges.preview_needs_used_size())
            && !worksheet.sheet_data.is_empty())
        .then(|| worksheet.dimension());
        let last_row = used.as_ref().map_or(1, |size| size.max_row);
        let last_column = used.as_ref().map_or(1, |size| size.max_column);
        let mut areas = ranges
            .map(|ranges| ranges.preview_areas(last_row, last_column))
            .transpose()?
            .unwrap_or_default();
        if areas.is_empty()
            && let Some(used) = used
        {
            areas.push(GridRange {
                top: 1,
                bottom: used.max_row,
                left: 1,
                right: used.max_column,
            });
        }

        let max_row = areas.iter().map(|area| area.bottom).max().unwrap_or(0);
        let max_column = areas.iter().map(|area| area.right).max().unwrap_or(0);
        let row_count = max_row.max(row_titles.map_or(0, |(_, last)| last)) as usize;
        let column_count = max_column.max(column_titles.map_or(0, |(_, last)| last)) as usize;
        let mut rows = vec![15.; row_count];
        for row in &worksheet.rows {
            if let Some(height) = rows.get_mut((row.r - 1) as usize) {
                *height = if row.hidden { 0. } else { row.height };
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
                Some(AreaPages { rows, columns, end })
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
    fn new(sizes: Vec<f64>) -> Self {
        let mut offsets = Vec::with_capacity(sizes.len() + 1);
        offsets.push(0.);
        for size in sizes {
            let size = if size.is_finite() { size.max(0.) } else { 0. };
            offsets.push(offsets.last().unwrap() + size);
        }
        Self { offsets }
    }

    fn offset(&self, index: i32) -> f64 {
        self.offsets[(index - 1) as usize]
    }

    fn length(&self, span: &Range<i32>) -> f64 {
        self.offset(span.end) - self.offset(span.start)
    }

    fn visible_from(&self, span: Range<i32>) -> i32 {
        let start = (span.start - 1) as usize;
        let end = (span.end - 1) as usize;
        span.start
            + self.offsets[start..end].partition_point(|&offset| offset == self.offsets[start])
                as i32
            - i32::from(start < end && self.length(&span) > 0.)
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
            let first = start as usize;
            let target = self.offset(start) + room + 1e-7;
            let fitting =
                self.offsets[first..limit as usize].partition_point(|&offset| offset <= target);
            let end = self.visible_from((start + (fitting as i32).max(1))..area.end);
            pages.push(AxisPage {
                body: start..end,
                titles,
            });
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
    use crate::book::{PageBreakAction, PrintScale, blank};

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
