use crate::{ACCENT, ACCENT_BG, App, Finished, go_to};
use eframe::egui::{self, Align, Button, Key, Label, ScrollArea, TextEdit};
use ironcalc::base::types::SheetState;
use rustcel::book::{Book, GridRange, NameChange, absolute_name_reference, is_user_defined_name};

pub(crate) struct NamesDialog {
    page: Page,
    selected: Option<usize>,
    reference: String,
    from_ribbon: bool,
    sheet: u32,
    error: Option<String>,
}

enum Page {
    List,
    Form {
        index: Option<usize>,
        name: String,
        scope: Option<u32>,
        reference: String,
        focus: bool,
    },
    Delete(usize),
}

enum Action {
    Close,
    Go(go_to::Target),
    Save(NameChange, String),
}

impl NamesDialog {
    fn start_form(&mut self, book: &Book, index: Option<usize>) {
        let selected = index.map(|index| &book.workbook.defined_names[index]);
        self.error = None;
        self.page = Page::Form {
            index,
            name: selected.map_or_else(String::new, |name| name.name.clone()),
            scope: selected.and_then(|name| scope_index(book, name.sheet_id)),
            reference: selected.map_or_else(
                || self.reference.clone(),
                |name| format!("={}", name.formula.trim_start_matches('=')),
            ),
            focus: true,
        };
    }

    fn back(&mut self) -> Option<Action> {
        if self.from_ribbon || matches!(self.page, Page::List) {
            return Some(Action::Close);
        }
        self.page = Page::List;
        self.error = None;
        None
    }

    pub(crate) fn finish(&mut self, error: Option<String>, selection: Option<usize>) -> bool {
        self.error = error;
        if self.error.is_some() {
            return false;
        }
        self.selected = selection;
        self.back().is_some()
    }

    fn show(&mut self, ctx: &egui::Context, book: &Book, editable: bool) -> Option<Action> {
        let mut action = None;
        let mut back = false;
        let modal = egui::Modal::new("defined_names".into()).show(ctx, |ui| {
            let width = ui.ctx().content_rect().width();
            ui.set_width((width - 32.).clamp(230., 570.));
            ui.spacing_mut().item_spacing.y = 8.;
            match &mut self.page {
                Page::List => {
                    ui.heading("Gerenciador de Nomes");
                    let items = &book.workbook.defined_names;
                    let mut indices: Vec<_> = (0..items.len())
                        .filter(|&index| is_user_defined_name(&items[index].name))
                        .collect();
                    indices.sort_by_cached_key(|&index| {
                        (items[index].name.to_lowercase(), items[index].sheet_id)
                    });
                    let selected = self.selected.filter(|&index| items.get(index).is_some());
                    self.selected = selected;
                    let mut open = None;
                    let mut double_click = None;
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(editable, Button::new("Novo…")).clicked() {
                            open = Some(None);
                        }
                        if ui
                            .add_enabled(
                                editable && selected.is_some(),
                                Button::new("Alterar referência…"),
                            )
                            .clicked()
                        {
                            open = Some(selected);
                        }
                        if ui
                            .add_enabled(editable && selected.is_some(), Button::new("Excluir…"))
                            .clicked()
                        {
                            self.page = Page::Delete(selected.unwrap());
                            self.error = None;
                        }
                    });
                    let row = |ui: &mut egui::Ui, name: &str, scope: &str, reference: &str| {
                        let width = ui.available_width();
                        let scope_width = (width * 0.24).floor();
                        let name_width = (width * 0.26).floor();
                        ui.add_sized([name_width, 19.], Label::new(name).truncate());
                        ui.add_sized([scope_width, 19.], Label::new(scope).truncate());
                        ui.add_sized(
                            [ui.available_width(), 19.],
                            Label::new(reference).truncate(),
                        );
                    };
                    egui::Frame::new()
                        .fill(crate::workspace_ui::CHROME)
                        .inner_margin(egui::Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.spacing_mut().interact_size.y = 19.;
                            ui.horizontal(|ui| row(ui, "Nome", "Escopo", "Refere-se a"));
                        });
                    if indices.is_empty() {
                        ui.label("Nenhum nome definido. Use Novo para nomear a seleção.");
                    } else {
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            ScrollArea::vertical()
                                .id_salt("name_list")
                                .max_height(216.)
                                .show_rows(ui, 21., indices.len(), |ui, rows| {
                                    for &index in &indices[rows] {
                                        let item = &items[index];
                                        let scope =
                                            scope_label(book, scope_index(book, item.sheet_id));
                                        let active = self.selected == Some(index);
                                        let labels =
                                            format!("{} · {} · {}", item.name, scope, item.formula);
                                        let frame = egui::Frame::new()
                                            .fill(if active {
                                                ACCENT_BG
                                            } else {
                                                egui::Color32::TRANSPARENT
                                            })
                                            .inner_margin(egui::Margin::symmetric(6, 1))
                                            .show(ui, |ui| {
                                                ui.spacing_mut().interact_size.y = 19.;
                                                ui.horizontal(|ui| {
                                                    row(ui, &item.name, scope, &item.formula)
                                                });
                                            });
                                        let response = ui
                                            .interact(
                                                frame.response.rect,
                                                ui.id().with(index),
                                                egui::Sense::click(),
                                            )
                                            .on_hover_text(labels.clone());
                                        response.widget_info(|| {
                                            egui::WidgetInfo::selected(
                                                egui::WidgetType::SelectableLabel,
                                                true,
                                                active,
                                                labels.as_str(),
                                            )
                                        });
                                        if response.has_focus() || response.hovered() {
                                            ui.painter().rect_stroke(
                                                response.rect,
                                                2.,
                                                egui::Stroke::new(1_f32, ACCENT),
                                                egui::StrokeKind::Inside,
                                            );
                                        }
                                        if response.clicked() {
                                            self.selected = Some(index);
                                        }
                                        if active && response.double_clicked() {
                                            double_click = Some(index);
                                        }
                                    }
                                });
                        });
                    }
                    if let Some(index) = open {
                        self.start_form(book, index);
                    }
                    let target = self.selected.and_then(|index| {
                        let target =
                            go_to::resolve_reference(book, self.sheet, &items[index].formula, true)
                                .ok()?;
                        (book.workbook.worksheet(target.sheet).ok()?.state == SheetState::Visible)
                            .then_some(target)
                    });
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(target.is_some(), Button::new("Ir para intervalo"))
                            .clicked()
                            || (double_click.is_some() && double_click == self.selected)
                        {
                            action = target.map(Action::Go);
                        }
                        back = ui.button("Fechar").clicked();
                    });
                }
                Page::Form {
                    index,
                    name,
                    scope,
                    reference,
                    focus,
                } => {
                    ui.heading(if index.is_some() {
                        "Alterar referência"
                    } else {
                        "Novo Nome"
                    });
                    ui.label("Nome");
                    let field = ui.add_enabled(
                        index.is_none(),
                        TextEdit::singleline(name).desired_width(f32::INFINITY),
                    );
                    let submit_name = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.label("Escopo");
                    ui.add_enabled_ui(index.is_none(), |ui| {
                        egui::ComboBox::from_id_salt("name_scope")
                            .selected_text(scope_label(book, *scope))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(scope, None, "Pasta de trabalho");
                                for (index, sheet) in book.workbook.worksheets.iter().enumerate() {
                                    ui.selectable_value(scope, Some(index as u32), &sheet.name);
                                }
                            });
                    });
                    ui.label("Refere-se a");
                    let target =
                        ui.add(TextEdit::singleline(reference).desired_width(f32::INFINITY));
                    if *focus && ui.is_visible() {
                        if index.is_some() {
                            target.request_focus();
                            go_to::select_text(&target, reference);
                        } else {
                            field.request_focus();
                        }
                        *focus = false;
                    }
                    let submit_target =
                        target.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let enabled =
                            editable && !name.trim().is_empty() && !reference.trim().is_empty();
                        let save = ui.add_enabled(enabled, Button::new("Salvar")).clicked();
                        back = ui.button("Cancelar").clicked();
                        if enabled && (save || submit_name || submit_target) {
                            let change = index.map_or_else(
                                || NameChange::Create {
                                    name: name.clone(),
                                    scope: *scope,
                                },
                                NameChange::ReferTo,
                            );
                            action = Some(Action::Save(change, reference.clone()));
                        }
                    });
                }
                Page::Delete(index) => {
                    ui.heading("Excluir nome?");
                    ui.label(format!(
                        "As fórmulas que usam “{}” podem mudar de resultado.",
                        book.workbook.defined_names[*index].name
                    ));
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    ui.horizontal(|ui| {
                        back = ui.button("Cancelar").clicked();
                        if ui
                            .add_enabled(editable, Button::new("Excluir nome"))
                            .clicked()
                        {
                            action = Some(Action::Save(NameChange::Delete(*index), String::new()));
                        }
                    });
                }
            }
        });
        if action.is_none() && (back || modal.should_close()) {
            return self.back();
        }
        action
    }
}

fn scope_index(book: &Book, sheet_id: Option<u32>) -> Option<u32> {
    let sheet_id = sheet_id?;
    book.workbook
        .worksheets
        .iter()
        .position(|sheet| sheet.sheet_id == sheet_id)
        .map(|index| index as u32)
}

fn scope_label(book: &Book, scope: Option<u32>) -> &str {
    scope
        .and_then(|index| book.workbook.worksheets.get(index as usize))
        .map_or("Pasta de trabalho", |sheet| sheet.name.as_str())
}

impl App {
    pub(crate) fn open_names(&mut self, create: bool) {
        if create && !self.require_single_area() {
            return;
        }
        let Some(book) = &self.model else { return };
        let worksheet = &book.workbook.worksheets[self.sheet as usize];
        let reference = absolute_name_reference(&worksheet.name, self.selection());
        let mut dialog = NamesDialog {
            page: Page::List,
            selected: None,
            reference: reference.map_or_else(|_| String::new(), |value| format!("={value}")),
            from_ribbon: create,
            sheet: self.sheet,
            error: None,
        };
        if create {
            dialog.start_form(book, None);
        }
        self.names_dialog = Some(dialog);
    }

    pub(crate) fn show_names(&mut self, ctx: &egui::Context) {
        let (Some(dialog), Some(book)) = (&mut self.names_dialog, &self.model) else {
            return;
        };
        let editable = self.limitations.is_empty();
        match dialog.show(ctx, book, editable) {
            Some(Action::Close) => self.names_dialog = None,
            Some(Action::Go(target)) => {
                self.names_dialog = None;
                if let Err(error) = self.go_to_target(target) {
                    self.status = error;
                }
            }
            Some(Action::Save(change, input)) if editable => {
                let (target, message, selection) = match change {
                    NameChange::Delete(_) => (None, "Nome excluído", None),
                    _ => {
                        let target = match go_to::resolve_reference(book, self.sheet, &input, false)
                        {
                            Ok(target) => target,
                            Err(error) => {
                                dialog.error = Some(error);
                                return;
                            }
                        };
                        let (message, index) = match change {
                            NameChange::Create { .. } => {
                                ("Nome definido", book.workbook.defined_names.len())
                            }
                            NameChange::ReferTo(index) => ("Referência atualizada", index),
                            NameChange::Delete(_) => unreachable!(),
                        };
                        (Some((target.sheet, target.range)), message, Some(index))
                    }
                };
                self.start_name_change(ctx, change, target, message, selection);
            }
            _ => {}
        }
    }

    pub(crate) fn start_name_change(
        &mut self,
        ctx: &egui::Context,
        change: NameChange,
        target: Option<(u32, GridRange)>,
        message: &'static str,
        selection: Option<usize>,
    ) {
        let Some(mut book) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Atualizando nomes definidos…", move || {
            let result = book.edit_defined_name(change, target);
            Finished::Names(book, result, message, selection)
        });
    }
}
