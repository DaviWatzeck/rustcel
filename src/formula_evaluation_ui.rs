use super::{App, Finished, book, number_to_column};
use eframe::egui::{self, RichText};
use ironcalc::base::{expressions::types::CellReferenceIndex, formula_steps::FormulaSteps};

struct Frame {
    cell: CellReferenceIndex,
    label: String,
    trace: FormulaSteps,
    applied: usize,
}

pub(super) struct Dialog {
    revision: u64,
    frames: Vec<Frame>,
    error: Option<String>,
}

enum Action {
    Evaluate,
    Enter(CellReferenceIndex),
    Leave,
    Restart,
    Close,
}

impl App {
    pub(super) fn start_formula_evaluation(
        &mut self,
        ctx: &egui::Context,
        cell: CellReferenceIndex,
        enter: bool,
    ) {
        let Some(mut model) = self.model.take() else {
            return;
        };
        if !enter {
            self.formula_evaluation = None;
        }
        self.start(ctx.clone(), "Avaliando fórmula…", move || {
            let result = model.evaluate_formula_steps(cell);
            Finished::FormulaEvaluated(model, cell, enter, result)
        });
    }

    pub(super) fn finish_formula_evaluation(
        &mut self,
        cell: CellReferenceIndex,
        enter: bool,
        result: book::Result<FormulaSteps>,
    ) {
        match result {
            Ok(trace) => {
                let sheet = self.model.as_ref().unwrap().workbook.worksheet(cell.sheet);
                let tab = sheet.map_or("", |sheet| sheet.name.as_str());
                let label = format!(
                    "{tab}!{}{}",
                    number_to_column(cell.column).unwrap(),
                    cell.row
                );
                let frame = Frame {
                    cell,
                    label,
                    trace,
                    applied: 0,
                };
                if enter {
                    if let Some(dialog) = &mut self.formula_evaluation {
                        dialog.error = None;
                        dialog.frames.push(frame);
                    }
                } else {
                    self.formula_evaluation = Some(Dialog {
                        revision: self.history.current,
                        frames: vec![frame],
                        error: None,
                    });
                }
            }
            Err(error) if enter => {
                if let Some(dialog) = &mut self.formula_evaluation {
                    dialog.error = Some(error);
                }
            }
            Err(error) => self.status = error,
        }
    }

    pub(super) fn show_formula_evaluation(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.formula_evaluation else {
            return;
        };
        if dialog.revision != self.history.current {
            self.formula_evaluation = None;
            return;
        }
        let frame = dialog.frames.last().unwrap();
        let awaiting = self.task.is_some();
        let next = frame.trace.steps.get(frame.applied);
        let reference = next
            .and_then(|step| step.reference)
            .filter(|cell| dialog.frames.iter().all(|frame| frame.cell != *cell));
        let mut open = true;
        let mut action = None;
        egui::Window::new("Avaliar fórmula")
            .id(egui::Id::new("evaluate_formula"))
            .open(&mut open)
            .default_width(480.)
            .show(ctx, |ui| {
                ui.set_width(450.);
                ui.heading(&frame.label);
                egui::ScrollArea::vertical()
                    .id_salt("original_formula")
                    .max_height(70.)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&frame.trace.formula).monospace());
                    });
                ui.separator();
                if let Some(step) = frame
                    .applied
                    .checked_sub(1)
                    .and_then(|i| frame.trace.steps.get(i))
                {
                    ui.label(RichText::new("Última etapa").strong());
                    egui::ScrollArea::vertical()
                        .id_salt("applied_step")
                        .max_height(84.)
                        .show(ui, |ui| {
                            ui.label(RichText::new(&step.expression).monospace());
                            ui.label(RichText::new(&step.value).monospace().italics());
                        });
                }
                if let Some(step) = next {
                    ui.label(
                        RichText::new(format!(
                            "Etapa {} de {}",
                            frame.applied + 1,
                            frame.trace.steps.len()
                        ))
                        .strong(),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt("next_step")
                        .max_height(70.)
                        .show(ui, |ui| {
                            ui.label(RichText::new(&step.expression).monospace().underline());
                        });
                } else {
                    ui.label(RichText::new("Resultado").strong());
                    ui.label(RichText::new(&frame.trace.result).monospace().italics());
                    if frame.trace.truncated {
                        ui.label("A fórmula tem mais etapas intermediárias do que a janela exibe.");
                    }
                }
                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!awaiting && next.is_some(), egui::Button::new("Avaliar"))
                        .clicked()
                    {
                        action = Some(Action::Evaluate);
                    }
                    if ui
                        .add_enabled(
                            !awaiting && reference.is_some(),
                            egui::Button::new("Entrar na referência"),
                        )
                        .clicked()
                    {
                        action = reference.map(Action::Enter);
                    }
                    if ui
                        .add_enabled(
                            !awaiting && dialog.frames.len() > 1,
                            egui::Button::new("Sair da referência"),
                        )
                        .clicked()
                    {
                        action = Some(Action::Leave);
                    }
                    if ui
                        .add_enabled(
                            !awaiting && (frame.applied > 0 || dialog.frames.len() > 1),
                            egui::Button::new("Reiniciar"),
                        )
                        .clicked()
                    {
                        action = Some(Action::Restart);
                    }
                    if ui.button("Fechar").clicked() {
                        action = Some(Action::Close);
                    }
                });
            });
        if !open || matches!(action, Some(Action::Close)) {
            self.formula_evaluation = None;
            return;
        }
        match action {
            Some(Action::Evaluate) => {
                dialog.error = None;
                dialog.frames.last_mut().unwrap().applied += 1;
            }
            Some(Action::Enter(cell)) => self.start_formula_evaluation(ctx, cell, true),
            Some(Action::Leave) => {
                dialog.error = None;
                dialog.frames.pop();
            }
            Some(Action::Restart) => {
                dialog.error = None;
                dialog.frames.truncate(1);
                dialog.frames[0].applied = 0;
            }
            None | Some(Action::Close) => {}
        }
    }
}
