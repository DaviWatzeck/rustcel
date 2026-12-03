use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{self, RichText, Sense};
use ironcalc::base::{
    formatter::format::format_number,
    locale::Locale,
    types::{Cell, FormulaValue, SpillValue, Worksheet},
};
use rustcel::book::{CellAreas, GridRange};

use crate::workspace_ui::MUTED;

const FRAME_BUDGET: Duration = Duration::from_millis(3);

pub(super) const DEFAULT_METRICS: [bool; 6] = [true, true, false, false, false, true];
const METRIC_NAMES: [&str; 6] = [
    "Média",
    "Contagem",
    "Contagem numérica",
    "Mínimo",
    "Máximo",
    "Soma",
];

#[derive(Default)]
struct Stats {
    filled: usize,
    numbers: usize,
    sum: f64,
    minimum: f64,
    maximum: f64,
}

impl Stats {
    fn add_cell(&mut self, cell: &Cell) {
        let number = match cell {
            Cell::EmptyCell { .. } => return,
            Cell::NumberCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Number(v),
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Number(v),
                ..
            }
            | Cell::SpillCell {
                v: SpillValue::Number(v),
                ..
            } => Some(*v),
            _ => None,
        };
        self.filled += 1;
        if let Some(value) = number {
            if self.numbers == 0 {
                self.minimum = value;
                self.maximum = value;
            } else {
                self.minimum = self.minimum.min(value);
                self.maximum = self.maximum.max(value);
            }
            self.numbers += 1;
            self.sum += value;
        }
    }
}

pub(super) struct SummaryScan {
    pub(super) areas: Option<Arc<CellAreas>>,
    range: GridRange,
    next_row: i32,
    hidden_columns: Vec<bool>,
    stats: Stats,
}

impl SummaryScan {
    pub(super) fn new(sheet: &Worksheet, range: GridRange) -> Self {
        let mut hidden_columns = vec![false; (range.right - range.left + 1) as usize];
        // Worksheet column lookups use the first matching definition.
        for column in sheet.cols.iter().rev() {
            let left = column.min.max(range.left);
            let right = column.max.min(range.right);
            if left <= right {
                hidden_columns[(left - range.left) as usize..=(right - range.left) as usize]
                    .fill(column.hidden);
            }
        }
        Self {
            areas: None,
            range,
            next_row: range.top,
            hidden_columns,
            stats: Stats::default(),
        }
    }

    /// Returns true when the complete result can be displayed.
    pub(super) fn advance(&mut self, sheet: &Worksheet, hidden_rows: &[i32]) -> bool {
        if self.next_row > self.range.bottom {
            return true;
        }
        let started = Instant::now();
        let rows_per_batch = (4096 / self.hidden_columns.len()).clamp(1, 128) as i32;
        let mut hidden = hidden_rows[hidden_rows.partition_point(|&row| row < self.next_row)..]
            .iter()
            .copied()
            .peekable();
        while self.next_row <= self.range.bottom {
            if let Some(areas) = &self.areas {
                let Some(next) = areas.next_row_at(self.next_row) else {
                    self.next_row = self.range.bottom + 1;
                    break;
                };
                if next != self.next_row {
                    self.next_row = next;
                    while hidden.peek().is_some_and(|row| *row < next) {
                        hidden.next();
                    }
                }
            }
            let end = (self.next_row + rows_per_batch).min(self.range.bottom + 1);
            for row in self.next_row..end {
                if hidden.next_if_eq(&row).is_some() {
                    continue;
                }
                for (column, cell) in
                    sheet
                        .sheet_data
                        .cells_in_row_between(row, self.range.left, self.range.right)
                {
                    if !self.hidden_columns[(column - self.range.left) as usize]
                        && self
                            .areas
                            .as_ref()
                            .is_none_or(|areas| areas.contains(row, column))
                    {
                        self.stats.add_cell(&cell);
                    }
                }
            }
            self.next_row = end;
            if started.elapsed() >= FRAME_BUDGET {
                break;
            }
        }
        self.next_row > self.range.bottom
    }

    pub(super) fn metrics(&self, enabled: &[bool; 6], locale: &Locale) -> Vec<Metric> {
        let stats = &self.stats;
        if stats.filled == 0 || self.next_row <= self.range.bottom {
            return Vec::new();
        }
        let numeric = |value: f64| (stats.numbers > 0 && value.is_finite()).then_some(value);
        let values = [
            numeric(stats.sum / stats.numbers as f64),
            Some(stats.filled as f64),
            Some(stats.numbers as f64),
            numeric(stats.minimum),
            numeric(stats.maximum),
            numeric(stats.sum),
        ];
        values
            .into_iter()
            .zip(METRIC_NAMES)
            .zip(enabled)
            .filter_map(|((value, name), &enabled)| {
                let value = value.filter(|_| enabled)?;
                Some(Metric {
                    name,
                    value: format_number(value, "General", locale).text,
                })
            })
            .collect()
    }
}

pub(super) struct Metric {
    name: &'static str,
    value: String,
}

impl Metric {
    fn label(&self) -> String {
        format!("{}  {}", self.name, self.value)
    }

    fn show(&self, ui: &mut egui::Ui, enabled: &mut [bool; 6]) {
        let response = ui
            .add(
                egui::Button::new(RichText::new(self.label()).size(12.)).frame_when_inactive(false),
            )
            .on_hover_text(format!("Copiar {}", self.name.to_lowercase()));
        if response.clicked() {
            ui.ctx().copy_text(self.value.clone());
        }
        response.context_menu(|ui| menu(ui, enabled));
    }
}

pub(super) fn menu(ui: &mut egui::Ui, enabled: &mut [bool; 6]) {
    ui.set_min_width(155.);
    ui.label(RichText::new("Resumo da seleção").strong());
    for (label, enabled) in METRIC_NAMES.into_iter().zip(enabled) {
        ui.checkbox(enabled, label);
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    status: &str,
    metrics: &[Metric],
    pending: bool,
    enabled: &mut [bool; 6],
    dimensions: (i32, i32),
    zoom: impl FnOnce(&mut egui::Ui),
) {
    let font = egui::FontId::proportional(12.);
    let text_width = |ui: &egui::Ui, text: String| {
        ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font.clone(), MUTED).size().x)
    };
    let dimensions = (dimensions != (1, 1)).then(|| format!("{} × {}", dimensions.0, dimensions.1));
    let dimensions_width = dimensions
        .as_ref()
        .map_or(0., |text| text_width(ui, text.clone()) + 21.);
    let pending_text = "Calculando seleção…";
    let summary_width = if pending {
        text_width(ui, pending_text.into()) + 14.
    } else {
        metrics
            .iter()
            .map(|metric| text_width(ui, metric.label()) + 15.)
            .sum()
    };
    let available = ui.available_width();
    let controls_width = 236.;
    let fixed = controls_width + 16. + dimensions_width;
    let compact = summary_width > (available - fixed - 140.).max(92.);
    let summary_width = if compact { 86. } else { summary_width };

    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 20.;
        ui.allocate_ui_with_layout(
            egui::vec2((available - fixed - summary_width).max(60.), 20.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(status).size(12.).color(MUTED))
                        .truncate()
                        .sense(Sense::click()),
                )
                .on_hover_text(status)
                .context_menu(|ui| menu(ui, enabled));
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(controls_width, 20.),
                egui::Layout::left_to_right(egui::Align::Center),
                zoom,
            );
            if let Some(dimensions) = dimensions {
                ui.separator();
                ui.label(RichText::new(dimensions).size(12.).color(MUTED))
                    .on_hover_text("Linhas × colunas da seleção");
            }
            if pending {
                ui.label(RichText::new(pending_text).size(12.).color(MUTED));
            } else if compact {
                let button = ui.button("Resumo");
                egui::Popup::menu(&button)
                    .id(button.id.with("summary_values"))
                    .show(|ui| {
                        for metric in metrics {
                            metric.show(ui, enabled);
                        }
                    });
                button.context_menu(|ui| menu(ui, enabled));
            } else {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.;
                    ui.spacing_mut().button_padding.x = 5.;
                    for metric in metrics.iter().rev() {
                        metric.show(ui, enabled);
                    }
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironcalc::base::locale::get_locale;

    const LAST_ROW: i32 = 1_048_576;

    #[test]
    fn summary_scans_a_full_sparse_column_without_counting_styled_blanks() {
        let mut book = rustcel::book::blank();
        let sheet = &mut book.workbook.worksheets[0];
        sheet
            .sheet_data
            .set_row(1, [(2, Cell::NumberCell { v: 3., s: 0 })]);
        sheet
            .sheet_data
            .set_row(50, [(2, Cell::EmptyCell { s: 1 })]);
        sheet
            .sheet_data
            .set_row(100, [(2, Cell::NumberCell { v: 99., s: 0 })]);
        sheet
            .sheet_data
            .set_row(LAST_ROW, [(2, Cell::NumberCell { v: 7., s: 0 })]);
        let mut scan = SummaryScan::new(sheet, GridRange::between((1, 2), (LAST_ROW, 2)));
        while !scan.advance(sheet, &[100]) {}
        let locale = get_locale(&book.workbook.settings.locale).unwrap();
        let metrics = scan.metrics(&[true; 6], locale);
        assert_eq!(
            metrics
                .iter()
                .map(|metric| metric.value.as_str())
                .collect::<Vec<_>>(),
            ["5", "2", "2", "3", "7", "10"],
        );
    }
}
