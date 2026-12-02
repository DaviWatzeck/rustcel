use super::egui;
use rustcel::book::{
    Book, GridRange, Result, Scenario, ScenarioValue, parse_scenario_cells, parse_scenario_results,
};

pub(super) enum Change {
    Save(Option<usize>, Scenario),
    Show(usize),
    Delete(usize),
    Merge(u32),
}

impl Change {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Save(..) => "Cenário salvo",
            Self::Show(_) => "Cenário aplicado",
            Self::Delete(_) => "Cenário excluído",
            Self::Merge(_) => "Cenários mesclados",
        }
    }
}

pub(super) enum Action {
    Change(Change),
    Summary(Vec<(i32, i32)>),
    Close,
}

enum Page {
    Manager,
    Definition {
        index: Option<usize>,
        draft: Scenario,
        references: String,
    },
    Values {
        index: Option<usize>,
        draft: Scenario,
        text: Vec<String>,
    },
    Merge(Option<u32>),
    Summary(String),
}

pub(super) struct Dialog {
    sheet: u32,
    selection: GridRange,
    selected: Option<usize>,
    page: Page,
    pub error: Option<String>,
}

fn address((row, column): (i32, i32)) -> String {
    format!(
        "{}{row}",
        super::number_to_column(column).expect("valid scenario column")
    )
}

fn references(scenario: &Scenario) -> String {
    scenario
        .inputs
        .iter()
        .map(|input| address(input.cell))
        .collect::<Vec<_>>()
        .join(" ")
}

fn open_values(
    book: &Book,
    sheet: u32,
    mut draft: Scenario,
    addresses: &str,
    index: Option<usize>,
) -> Result<Page> {
    let cells = parse_scenario_cells(addresses)?;
    if cells.is_empty() {
        return Err("Informe pelo menos uma célula variável.".into());
    }
    let existing = std::mem::take(&mut draft.inputs);
    for cell in cells {
        let mut input = book.scenario_input(sheet, cell)?;
        if let Some(previous) = existing.iter().find(|item| item.cell == cell) {
            input = previous.clone();
        }
        draft.inputs.push(input);
    }
    let text = draft
        .inputs
        .iter()
        .map(|input| input.value.entry_text())
        .collect();
    Ok(Page::Values { index, draft, text })
}

impl Dialog {
    pub fn new(sheet: u32, selection: GridRange, selected: Option<usize>) -> Self {
        Self {
            sheet,
            selection,
            selected,
            page: Page::Manager,
            error: None,
        }
    }

    pub fn committed(&mut self, selected: Option<usize>) {
        self.selected = selected;
        self.page = Page::Manager;
        self.error = None;
    }

    pub fn show(&mut self, ctx: &egui::Context, book: Option<&Book>) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::new("gerenciador_cenarios")).show(ctx, |ui| {
            ui.set_width(470.);
            ui.heading(match &self.page {
                Page::Manager => "Gerenciador de Cenários",
                Page::Definition { index: None, .. } => "Adicionar cenário",
                Page::Definition { .. } => "Editar cenário",
                Page::Values { .. } => "Valores do cenário",
                Page::Merge(_) => "Mesclar cenários",
                Page::Summary(_) => "Resumo de Cenários",
            });
            let Some(book) = book else {
                ui.spinner();
                return None;
            };
            let mut next = None;
            let mut action = None;
            match &mut self.page {
                Page::Manager => {
                    let scenarios = book.scenarios(self.sheet);
                    self.selected = self.selected.filter(|&index| index < scenarios.len());
                    if self.selected.is_none() && !scenarios.is_empty() {
                        self.selected = Some(0);
                    }
                    let shown = book.shown_scenario(self.sheet);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(126.)
                            .show(ui, |ui| {
                                ui.set_min_size(egui::vec2(447., 85.));
                                if scenarios.is_empty() {
                                    ui.label("Nenhum cenário salvo nesta aba.");
                                }
                                for (index, item) in scenarios.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .selectable_label(
                                                self.selected == Some(index),
                                                &item.name,
                                            )
                                            .clicked()
                                        {
                                            self.selected = Some(index);
                                        }
                                        if shown == Some(index) {
                                            ui.weak("Último aplicado");
                                        }
                                    });
                                }
                            });
                    });
                    let scenario = self.selected.and_then(|index| scenarios.get(index));
                    if let Some(item) = scenario {
                        ui.label(format!("Células variáveis: {}", references(item)));
                        if !item.comment.is_empty() {
                            ui.label(&item.comment);
                        }
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        let selected = self.selected;
                        if ui
                            .add_enabled(selected.is_some(), egui::Button::new("Mostrar"))
                            .clicked()
                            && let Some(index) = selected
                        {
                            action = Some(Action::Change(Change::Show(index)));
                        }
                        if ui.button("Adicionar…").clicked() {
                            let first = (self.selection.top, self.selection.left);
                            let last = (self.selection.bottom, self.selection.right);
                            let selection = if first == last {
                                address(first)
                            } else {
                                format!("{}:{}", address(first), address(last))
                            };
                            let references = parse_scenario_cells(&selection)
                                .ok()
                                .map_or_else(String::new, |_| selection);
                            next = Some(Page::Definition {
                                index: None,
                                draft: Scenario::new(String::new(), Vec::new()),
                                references,
                            });
                        }
                        if ui
                            .add_enabled(selected.is_some(), egui::Button::new("Editar…"))
                            .clicked()
                            && let Some(item) = scenario
                        {
                            next = Some(Page::Definition {
                                index: selected,
                                draft: item.clone(),
                                references: references(item),
                            });
                        }
                        if ui
                            .add_enabled(selected.is_some(), egui::Button::new("Excluir"))
                            .clicked()
                            && let Some(index) = selected
                        {
                            action = Some(Action::Change(Change::Delete(index)));
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let workbook = &book.workbook.worksheets;
                        let can_merge = (0..workbook.len() as u32)
                            .any(|index| index != self.sheet && !book.scenarios(index).is_empty());
                        if ui
                            .add_enabled(can_merge, egui::Button::new("Mesclar…"))
                            .clicked()
                        {
                            next = Some(Page::Merge(None));
                        }
                        if ui
                            .add_enabled(!scenarios.is_empty(), egui::Button::new("Resumo…"))
                            .clicked()
                        {
                            next = Some(Page::Summary(book.scenario_result_references(self.sheet)));
                        }
                        if ui.button("Fechar").clicked() {
                            action = Some(Action::Close);
                        }
                    });
                }
                Page::Definition {
                    index,
                    draft,
                    references,
                } => {
                    egui::Grid::new("scenario_definition")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label("Nome do cenário");
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.name)
                                    .id(egui::Id::new("scenario_name"))
                                    .desired_width(285.),
                            );
                            ui.end_row();
                            ui.label("Células variáveis");
                            ui.add(
                                egui::TextEdit::singleline(references)
                                    .id(egui::Id::new("scenario_references"))
                                    .hint_text("B2 B3 ou B2:B3")
                                    .desired_width(285.),
                            );
                            ui.end_row();
                            ui.label("Comentário");
                            ui.add(
                                egui::TextEdit::multiline(&mut draft.comment)
                                    .desired_rows(2)
                                    .desired_width(285.),
                            );
                            ui.end_row();
                        });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut draft.locked, "Impedir alterações");
                        ui.checkbox(&mut draft.hidden, "Ocultar quando a aba estiver protegida");
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Avançar").clicked() {
                            if draft.name.trim().is_empty() {
                                self.error = Some("Informe o nome do cenário.".into());
                            } else {
                                match open_values(
                                    book,
                                    self.sheet,
                                    draft.clone(),
                                    references,
                                    *index,
                                ) {
                                    Ok(page) => next = Some(page),
                                    Err(error) => self.error = Some(error),
                                }
                            }
                        }
                        if ui.button("Cancelar").clicked() {
                            next = Some(Page::Manager);
                        }
                    });
                }
                Page::Values { index, draft, text } => {
                    egui::ScrollArea::vertical()
                        .max_height(240.)
                        .show(ui, |ui| {
                            egui::Grid::new("scenario_values")
                                .num_columns(2)
                                .show(ui, |ui| {
                                    for (offset, (input, value)) in
                                        draft.inputs.iter().zip(text.iter_mut()).enumerate()
                                    {
                                        ui.label(address(input.cell));
                                        ui.add(
                                            egui::TextEdit::singleline(value)
                                                .id(egui::Id::new(("scenario_value", offset)))
                                                .desired_width(284.),
                                        );
                                        ui.end_row();
                                    }
                                });
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Salvar cenário").clicked() {
                            let mut updated = draft.clone();
                            for (input, value) in updated.inputs.iter_mut().zip(text.iter()) {
                                input.value = ScenarioValue::from_entry(value);
                            }
                            action = Some(Action::Change(Change::Save(*index, updated)));
                        }
                        if ui.button("Voltar").clicked() {
                            let mut updated = draft.clone();
                            for (input, value) in updated.inputs.iter_mut().zip(text.iter()) {
                                input.value = ScenarioValue::from_entry(value);
                            }
                            next = Some(Page::Definition {
                                index: *index,
                                references: references(&updated),
                                draft: updated,
                            });
                        }
                    });
                }
                Page::Merge(source) => {
                    ui.label("Aba de origem na pasta atual");
                    for (index, sheet) in book.workbook.worksheets.iter().enumerate() {
                        let index = index as u32;
                        let count = book.scenarios(index).len();
                        if index != self.sheet && count > 0 {
                            ui.radio_value(
                                source,
                                Some(index),
                                format!("{} · {count}", sheet.name),
                            );
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(source.is_some(), egui::Button::new("Mesclar cenários"))
                            .clicked()
                            && let Some(source) = *source
                        {
                            action = Some(Action::Change(Change::Merge(source)));
                        }
                        if ui.button("Voltar").clicked() {
                            next = Some(Page::Manager);
                        }
                    });
                }
                Page::Summary(results) => {
                    ui.label("Células de resultado (opcional)");
                    ui.add(
                        egui::TextEdit::singleline(results)
                            .id(egui::Id::new("scenario_results"))
                            .hint_text("B4 B5")
                            .desired_width(300.),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Gerar resumo").clicked() {
                            match parse_scenario_results(results) {
                                Ok(cells) => action = Some(Action::Summary(cells)),
                                Err(error) => self.error = Some(error),
                            }
                        }
                        if ui.button("Voltar").clicked() {
                            next = Some(Page::Manager);
                        }
                    });
                }
            }
            if let Some(page) = next {
                self.page = page;
                self.error = None;
            }
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            action
        });
        let closed = book.is_some() && modal.should_close();
        modal.inner.or_else(|| closed.then_some(Action::Close))
    }
}
