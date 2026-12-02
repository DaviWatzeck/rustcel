use super::{egui, number_to_column, workspace_ui::filter_range_address};
use rustcel::book::{AdvancedFilterOptions, AdvancedFilterPlan, GridRange};

pub(super) struct CopyReview {
    pub plan: AdvancedFilterPlan,
    pub destination: GridRange,
    pub output: GridRange,
}

pub(super) enum Action {
    Apply(AdvancedFilterOptions, Option<GridRange>),
    Confirm,
    Back,
    Close,
}

pub(super) struct Dialog {
    list: String,
    criteria: String,
    destination: String,
    copy: bool,
    unique: bool,
    pub error: Option<String>,
    pub review: Option<CopyReview>,
}

fn address(range: GridRange) -> String {
    if range.top == range.bottom && range.left == range.right {
        format!("{}{}", number_to_column(range.left).unwrap(), range.top)
    } else {
        filter_range_address(range)
    }
}

impl Dialog {
    pub fn new(options: AdvancedFilterOptions) -> Self {
        Self {
            list: address(options.source),
            criteria: options.criteria.map(address).unwrap_or_default(),
            destination: String::new(),
            copy: false,
            unique: options.unique,
            error: None,
            review: None,
        }
    }

    fn action(&self) -> Result<Action, &'static str> {
        let source = AdvancedFilterOptions::parse_range(&self.list)
            .ok_or("Informe o intervalo da lista, como A1:D100.")?;
        let criteria = if self.criteria.trim().is_empty() {
            None
        } else {
            Some(
                AdvancedFilterOptions::parse_range(&self.criteria)
                    .ok_or("Informe o intervalo de critérios, como F1:G3.")?,
            )
        };
        let destination = if self.copy {
            Some(
                AdvancedFilterOptions::parse_range(&self.destination)
                    .ok_or("Informe uma célula ou uma linha de cabeçalhos de destino.")?,
            )
        } else {
            None
        };
        Ok(Action::Apply(
            AdvancedFilterOptions {
                source,
                criteria,
                unique: self.unique,
            },
            destination,
        ))
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::new("filtro_avancado")).show(ctx, |ui| {
            ui.set_width(379.);
            ui.heading("Filtro Avançado");
            if busy {
                ui.spinner();
                return None;
            }
            if let Some(review) = &self.review {
                ui.label(format!(
                    "A cópia vai substituir dados em {}.",
                    address(review.output)
                ));
                return ui
                    .horizontal(|ui| {
                        if ui.button("Substituir dados").clicked() {
                            Some(Action::Confirm)
                        } else {
                            ui.button("Voltar").clicked().then_some(Action::Back)
                        }
                    })
                    .inner;
            }
            ui.radio_value(&mut self.copy, false, "Filtrar a lista no local");
            ui.radio_value(&mut self.copy, true, "Copiar para outro local");
            ui.separator();
            egui::Grid::new("intervalos_filtro_avancado")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Intervalo da lista");
                    ui.add(egui::TextEdit::singleline(&mut self.list).desired_width(172.));
                    ui.end_row();
                    ui.label("Intervalo de critérios");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.criteria)
                            .id(egui::Id::new("advanced_filter_criteria"))
                            .desired_width(172.)
                            .hint_text("F1:G3"),
                    );
                    ui.end_row();
                    ui.label("Copiar para");
                    ui.add_enabled(
                        self.copy,
                        egui::TextEdit::singleline(&mut self.destination)
                            .desired_width(172.)
                            .hint_text("J1"),
                    );
                    ui.end_row();
                });
            ui.checkbox(&mut self.unique, "Somente registros exclusivos");
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Aplicar filtro avançado").clicked() {
                    match self.action() {
                        Ok(action) => return Some(action),
                        Err(error) => self.error = Some(error.into()),
                    }
                }
                ui.button("Cancelar").clicked().then_some(Action::Close)
            })
            .inner
        });
        let closed = !busy && modal.should_close();
        modal.inner.or_else(|| closed.then_some(Action::Close))
    }
}
