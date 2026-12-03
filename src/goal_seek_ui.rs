use super::{egui, go_to, number_to_column};
use ironcalc::base::number_format::format_number;
use rustcel::book::{GoalSeekPlan, GoalSeekRequest};

pub(super) enum Action {
    Search(GoalSeekRequest),
    Apply(GoalSeekPlan),
    Close,
}

pub(super) struct Dialog {
    sheet: u32,
    formula: String,
    target: String,
    input: String,
    locale: String,
    pub plan: Option<GoalSeekPlan>,
    pub error: Option<String>,
}

fn address((row, column): (i32, i32)) -> String {
    format!("{}{row}", number_to_column(column).expect("valid column"))
}

impl Dialog {
    pub fn new(sheet: u32, formula: (i32, i32), locale: String) -> Self {
        Self {
            sheet,
            formula: address(formula),
            target: String::new(),
            input: String::new(),
            locale,
            plan: None,
            error: None,
        }
    }

    fn request(&self) -> rustcel::book::Result<GoalSeekRequest> {
        Ok(GoalSeekRequest {
            sheet: self.sheet,
            formula: go_to::cell(&self.formula, false)
                .ok_or("Informe o endereço da fórmula, como B4.")?,
            input: go_to::cell(&self.input, false)
                .ok_or("Informe o endereço da célula a alterar, como B3.")?,
            target: GoalSeekRequest::parse_target(&self.target)?,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::new("atingir_meta")).show(ctx, |ui| {
            ui.set_width(394.);
            ui.heading("Atingir Meta");
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Calculando o resultado…");
                });
                return None;
            }
            if let Some(plan) = &self.plan {
                let request = plan.request();
                let format = |value| format_number(value, "general", &self.locale).text;
                let status = match plan.estimate {
                    Some(value) if value.reached => "Meta atingida",
                    Some(_) => "Melhor aproximação encontrada",
                    None if plan.already_reached => "A fórmula já retorna a meta",
                    None => "A busca terminou sem uma proposta",
                };
                ui.label(egui::RichText::new(status).strong());
                egui::Grid::new("goal_seek_summary")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("Meta solicitada");
                        ui.label(format(request.target));
                        ui.end_row();
                        if let Some(before) = plan.initial_result {
                            ui.label(format!("Resultado atual em {}", address(request.formula)));
                            ui.label(format(before));
                            ui.end_row();
                        }
                        if let Some(value) = plan.estimate {
                            ui.label(format!("Valor sugerido para {}", address(request.input)));
                            ui.label(format(value.input));
                            ui.end_row();
                            ui.label("Resultado previsto");
                            ui.label(format(value.output));
                            ui.end_row();
                        }
                    });
                ui.separator();
                let can_apply = plan.estimate.is_some();
                return ui
                    .horizontal(|ui| {
                        if can_apply && ui.button("Aplicar valor").clicked() {
                            return self.plan.take().map(Action::Apply);
                        }
                        if ui.button("Voltar").clicked() {
                            self.plan = None;
                        }
                        ui.button("Fechar").clicked().then_some(Action::Close)
                    })
                    .inner;
            }
            egui::Grid::new("goal_seek_fields")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Definir célula");
                    ui.add(egui::TextEdit::singleline(&mut self.formula).desired_width(159.));
                    ui.end_row();
                    ui.label("Até o valor");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.target)
                            .id(egui::Id::new("goal_seek_target"))
                            .desired_width(159.),
                    );
                    ui.end_row();
                    ui.label("Alterando a célula");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.input)
                            .id(egui::Id::new("goal_seek_input"))
                            .desired_width(159.),
                    );
                    ui.end_row();
                });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Buscar valor").clicked() {
                    match self.request() {
                        Ok(request) => {
                            self.error = None;
                            return Some(Action::Search(request));
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                ui.button("Cancelar").clicked().then_some(Action::Close)
            })
            .inner
        });
        let close = !busy && modal.should_close();
        modal.inner.or_else(|| close.then_some(Action::Close))
    }
}
