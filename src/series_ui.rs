use super::egui;
use rustcel::book::{DateUnit, GridRange, SeriesKind, SeriesLayout, SeriesOptions};

pub(super) enum SeriesAction {
    Fill(SeriesOptions),
    Close,
}

pub(super) struct SeriesDialog {
    pub selection: GridRange,
    pub error: Option<String>,
    layout: SeriesLayout,
    kind: SeriesKind,
    unit: DateUnit,
    trend: bool,
    step: String,
    stop: String,
}

impl SeriesDialog {
    pub fn new(selection: GridRange, first_is_date: bool) -> Self {
        let layout = if selection.right - selection.left > selection.bottom - selection.top {
            SeriesLayout::Rows
        } else {
            SeriesLayout::Columns
        };
        Self {
            selection,
            error: None,
            layout,
            kind: if first_is_date {
                SeriesKind::Date(DateUnit::Day)
            } else {
                SeriesKind::Linear
            },
            unit: DateUnit::Day,
            trend: false,
            step: "1".into(),
            stop: String::new(),
        }
    }

    fn options(&self) -> Result<SeriesOptions, &'static str> {
        let kind = if matches!(self.kind, SeriesKind::Date(_)) {
            SeriesKind::Date(self.unit)
        } else {
            self.kind
        };
        let auto = kind == SeriesKind::Auto;
        let trend = self.trend && matches!(kind, SeriesKind::Linear | SeriesKind::Growth);
        let step = if auto || trend {
            1.
        } else {
            self.step
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or("Informe um incremento válido.")?
        };
        let stop = if auto || self.stop.trim().is_empty() {
            None
        } else {
            Some(SeriesOptions::parse_stop(kind, &self.stop).ok_or("Informe um limite válido.")?)
        };
        Ok(SeriesOptions {
            layout: self.layout,
            kind,
            step,
            stop,
            trend,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<SeriesAction> {
        let dialog = egui::Modal::new(egui::Id::new("preencher_serie")).show(ctx, |ui| {
            ui.set_width(350.);
            ui.heading("Série");
            if busy {
                ui.spinner();
                return None;
            }
            ui.horizontal_top(|ui| {
                ui.group(|ui| {
                    ui.set_min_width(82.);
                    ui.label("Série em");
                    ui.radio_value(&mut self.layout, SeriesLayout::Rows, "Linhas");
                    ui.radio_value(&mut self.layout, SeriesLayout::Columns, "Colunas");
                });
                ui.group(|ui| {
                    ui.set_min_width(104.);
                    ui.label("Tipo");
                    ui.radio_value(&mut self.kind, SeriesKind::Linear, "Linear");
                    ui.radio_value(&mut self.kind, SeriesKind::Growth, "Crescimento");
                    ui.radio_value(&mut self.kind, SeriesKind::Date(DateUnit::Day), "Data");
                    ui.radio_value(&mut self.kind, SeriesKind::Auto, "Autopreencher");
                });
                ui.add_enabled_ui(matches!(self.kind, SeriesKind::Date(_)), |ui| {
                    ui.group(|ui| {
                        ui.set_min_width(106.);
                        ui.label("Unidade de data");
                        ui.radio_value(&mut self.unit, DateUnit::Day, "Dia");
                        ui.radio_value(&mut self.unit, DateUnit::Weekday, "Dia útil");
                        ui.radio_value(&mut self.unit, DateUnit::Month, "Mês");
                        ui.radio_value(&mut self.unit, DateUnit::Year, "Ano");
                    });
                });
            });
            let trend_enabled = matches!(self.kind, SeriesKind::Linear | SeriesKind::Growth);
            ui.add_enabled(
                trend_enabled,
                egui::Checkbox::new(&mut self.trend, "Tendência"),
            );
            egui::Grid::new("series_parameters")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Incremento");
                    ui.add_enabled(
                        self.kind != SeriesKind::Auto && !(trend_enabled && self.trend),
                        egui::TextEdit::singleline(&mut self.step).desired_width(118.),
                    );
                    ui.end_row();
                    ui.label("Limite");
                    let hint = if matches!(self.kind, SeriesKind::Date(_)) {
                        "dd/mm/aaaa"
                    } else {
                        "Opcional"
                    };
                    ui.add_enabled(
                        self.kind != SeriesKind::Auto,
                        egui::TextEdit::singleline(&mut self.stop)
                            .desired_width(118.)
                            .hint_text(hint),
                    );
                    ui.end_row();
                });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Preencher série").clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    match self.options() {
                        Ok(options) => return Some(SeriesAction::Fill(options)),
                        Err(error) => self.error = Some(error.into()),
                    }
                }
                ui.button("Cancelar")
                    .clicked()
                    .then_some(SeriesAction::Close)
            })
            .inner
        });
        let closed = !busy && dialog.should_close();
        dialog
            .inner
            .or_else(|| closed.then_some(SeriesAction::Close))
    }
}
