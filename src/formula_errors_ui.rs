use super::{App, Finished, GridRange, SearchAddress, SheetEdit, book, go_to, number_to_column};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use ironcalc::base::expressions::token::Error;

pub(super) const MARKER: Color32 = Color32::from_rgb(26, 135, 71);

pub(super) struct Checker {
    sheet: u32,
    cells: Vec<SearchAddress>,
    index: usize,
}

impl Checker {
    fn current(&self) -> Option<SearchAddress> {
        self.cells.get(self.index).copied()
    }
}

enum Action {
    Previous,
    Next,
    Retry,
    Ignore,
    Reset,
    Edit,
    Trace,
}

fn description(error: &Error) -> &'static str {
    match error {
        Error::DIV => "A fórmula tentou dividir por zero.",
        Error::REF => "A fórmula contém uma referência inválida.",
        Error::NAME => "A fórmula contém um nome que o RUSTCEL não reconheceu.",
        Error::VALUE => "A fórmula recebeu um tipo de valor incompatível.",
        Error::NA => "O valor solicitado pela fórmula não está disponível.",
        Error::NUM => "A fórmula encontrou um valor numérico inválido.",
        Error::NULL => "Os intervalos referenciados não se cruzam.",
        Error::SPILL => "A fórmula precisa de espaço para exibir todos os resultados.",
        Error::CIRC => "A fórmula faz parte de uma referência circular.",
        Error::NIMPL => "Uma função da fórmula ainda não está disponível.",
        Error::ERROR | Error::CALC => "A fórmula encontrou um erro de cálculo.",
    }
}

pub(super) fn mark(ui: &egui::Ui, rect: Rect, zoom: f32) {
    let size = (7. * zoom)
        .clamp(5., 11.)
        .min(rect.height())
        .min(rect.width());
    let Pos2 { x, y } = rect.left_top();
    ui.painter_at(rect).add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(x, y),
            Pos2::new(x + size, y),
            Pos2::new(x, y + size),
        ],
        MARKER,
        Stroke::NONE,
    ));
}

impl App {
    pub(super) fn start_formula_check(&mut self, ctx: &egui::Context, sheet: u32) {
        let Some(model) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Verificando fórmulas…", move || {
            let result = model.scan_formula_errors(sheet);
            Finished::FormulaChecked(model, sheet, result)
        });
    }

    pub(super) fn finish_formula_check(
        &mut self,
        sheet: u32,
        result: book::Result<Vec<SearchAddress>>,
    ) {
        match result {
            Ok(cells) => {
                let first = if sheet == self.sheet {
                    cells.partition_point(|at| (at.row, at.column) < self.active)
                } else {
                    0
                };
                self.formula_checker = Some(Checker {
                    sheet,
                    index: if first < cells.len() { first } else { 0 },
                    cells,
                });
                self.reveal_formula_issue();
            }
            Err(error) => self.status = error,
        }
    }

    fn reveal_formula_issue(&mut self) -> bool {
        let Some(at) = self.formula_checker.as_ref().and_then(Checker::current) else {
            self.status = "Verificação de erros concluída nesta aba.".into();
            return false;
        };
        let Some(model) = &self.model else {
            return false;
        };
        let Ok(sheet) = model.workbook.worksheet(at.sheet) else {
            return false;
        };
        if sheet.state != super::SheetState::Visible
            || sheet.is_row_hidden(at.row).unwrap_or(false)
            || sheet.is_column_hidden(at.column).unwrap_or(false)
        {
            self.status = "Reexiba a aba, linha ou coluna para ir até esta fórmula.".into();
            return false;
        }
        let cell = (at.row, at.column);
        if let Err(error) = self.go_to_target(go_to::Target {
            sheet: at.sheet,
            range: GridRange::between(cell, cell),
        }) {
            self.status = error;
            return false;
        }
        true
    }

    pub(super) fn show_formula_checker(&mut self, ctx: &egui::Context) {
        let Some(checker) = &self.formula_checker else {
            return;
        };
        let model = self.model.as_ref();
        let live = model.is_some() && self.task.is_none() && self.cell_editor.is_none();
        let editable = live && self.limitations.is_empty();
        let current = checker.current();
        let mut open = true;
        let mut action = None;
        egui::Window::new("Verificação de Erros")
            .id(egui::Id::new("formula_error_checker"))
            .open(&mut open)
            .default_width(380.)
            .show(ctx, |ui| {
                ui.set_width(376.);
                if let (Some(model), Some(at)) = (model, current) {
                    let title = model
                        .workbook
                        .worksheet(at.sheet)
                        .map_or("", |tab| tab.name.as_str());
                    ui.heading(format!(
                        "{title}!{}{}",
                        number_to_column(at.column).unwrap(),
                        at.row
                    ));
                    let error = model
                        .formula_error_at(at.sheet, at.row, at.column)
                        .filter(|_| !model.formula_error_is_ignored(at.sheet, at.row, at.column));
                    if let Some(error) = &error {
                        let code = model
                            .get_formatted_cell_value(at.sheet, at.row, at.column)
                            .unwrap_or_else(|_| error.to_string());
                        ui.colored_label(ui.visuals().error_fg_color, code);
                        ui.label(description(error));
                        let formula = model
                            .data_table_formula_label(at.sheet, (at.row, at.column))
                            .or_else(|| {
                                model
                                    .get_localized_cell_content(at.sheet, at.row, at.column)
                                    .ok()
                            });
                        if let Some(formula) = formula {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&formula).monospace())
                                    .truncate(),
                            )
                            .on_hover_text(formula);
                        }
                    } else {
                        ui.label("O erro já foi corrigido ou ignorado.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                editable && error.is_some(),
                                egui::Button::new("Editar fórmula"),
                            )
                            .clicked()
                        {
                            action = Some(Action::Edit);
                        }
                        if ui
                            .add_enabled(
                                live && error.is_some(),
                                egui::Button::new("Rastrear erro"),
                            )
                            .clicked()
                        {
                            action = Some(Action::Trace);
                        }
                        if ui
                            .add_enabled(
                                editable && error.is_some(),
                                egui::Button::new("Ignorar erro"),
                            )
                            .clicked()
                        {
                            action = Some(Action::Ignore);
                        }
                    });
                } else if self.task.is_some() {
                    ui.label("Processando a planilha…");
                } else {
                    ui.label("Nenhum erro de fórmula encontrado nesta aba.");
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(live && checker.index > 0, egui::Button::new("Anterior"))
                        .clicked()
                    {
                        action = Some(Action::Previous);
                    }
                    if ui
                        .add_enabled(
                            live && checker.index + 1 < checker.cells.len(),
                            egui::Button::new("Próximo"),
                        )
                        .clicked()
                    {
                        action = Some(Action::Next);
                    }
                    if ui
                        .add_enabled(live, egui::Button::new("Verificar novamente"))
                        .clicked()
                    {
                        action = Some(Action::Retry);
                    }
                });
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new("Restaurar erros de fórmula ignorados"),
                    )
                    .clicked()
                {
                    action = Some(Action::Reset);
                }
            });
        if !open {
            self.formula_checker = None;
            return;
        }
        let sheet = checker.sheet;
        match action {
            Some(Action::Previous | Action::Next) => {
                let checker = self.formula_checker.as_mut().unwrap();
                if matches!(action, Some(Action::Previous)) {
                    checker.index -= 1;
                } else {
                    checker.index += 1;
                }
                self.reveal_formula_issue();
            }
            Some(Action::Retry) => self.start_formula_check(ctx, sheet),
            Some(Action::Ignore) => {
                let Some(at) = current else {
                    return;
                };
                match self.model.as_mut().unwrap().ignore_formula_error(at) {
                    Ok(Some(edit)) => {
                        self.history.record(Some(SheetEdit::FormulaErrors(edit)));
                        let checker = self.formula_checker.as_mut().unwrap();
                        checker.cells.remove(checker.index);
                        checker.index = checker.index.min(checker.cells.len().saturating_sub(1));
                        self.reveal_formula_issue();
                        self.status = "Erro ignorado · Ctrl+Z para desfazer".into();
                    }
                    Ok(None) => {}
                    Err(error) => self.status = error,
                }
            }
            Some(Action::Reset) => {
                if let Some(edit) = self.model.as_mut().unwrap().reset_ignored_formula_errors() {
                    self.history.record(Some(SheetEdit::FormulaErrors(edit)));
                }
                self.start_formula_check(ctx, sheet);
            }
            Some(Action::Edit) if self.reveal_formula_issue() => {
                self.begin_cell_editor(ctx, super::EditorStart::Existing(None))
            }
            Some(Action::Trace) if self.reveal_formula_issue() => {
                self.trace_formula(ctx, book::AuditDirection::Precedents)
            }
            _ => {}
        }
    }
}
