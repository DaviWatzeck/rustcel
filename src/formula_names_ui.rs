use crate::{App, CellEditor, EditorStart, SelectedReference, go_to};
use eframe::egui::{self, Align, Button, Key, Layout, Modifiers, ScrollArea, TextEdit};
use rustcel::book::is_name_identifier;
use std::ops::Range;

struct Entry {
    name: String,
    filter: String,
    label: String,
    target: Option<go_to::Target>,
}

pub(crate) struct FormulaNames {
    entries: Vec<Entry>,
    replace: Option<Range<usize>>,
    query: String,
    selected: usize,
    focus: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Insert(usize),
    Close,
}

impl FormulaNames {
    fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let modal = egui::Modal::new("formula_names".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 32.).clamp(230., 480.));
            ui.spacing_mut().item_spacing.y = 7.;
            ui.heading("Inserir nome na fórmula");
            let (up, down, enter) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::ArrowUp),
                    input.consume_key(Modifiers::NONE, Key::ArrowDown),
                    input.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            let search = ui.add(
                TextEdit::singleline(&mut self.query)
                    .desired_width(f32::INFINITY)
                    .hint_text("Pesquisar nomes"),
            );
            if ui.is_visible() && std::mem::take(&mut self.focus) {
                search.request_focus();
            }
            let query = self.query.trim().to_lowercase();
            let matches: Vec<_> = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.filter.contains(&query))
                .map(|(index, _)| index)
                .collect();
            if search.changed() {
                self.selected = 0;
            } else if up {
                self.selected = self.selected.saturating_sub(1);
            } else if down {
                self.selected = (self.selected + 1).min(matches.len().saturating_sub(1));
            }
            let mut action = enter
                .then(|| matches.get(self.selected).copied().map(Action::Insert))
                .flatten();
            if matches.is_empty() {
                ui.label("Nenhum nome encontrado.");
            } else {
                let mut list = ScrollArea::vertical().max_height(215.);
                let row_height = 24.;
                if up || down || search.changed() {
                    list = list.vertical_scroll_offset(
                        self.selected.saturating_sub(4) as f32
                            * (row_height + ui.spacing().item_spacing.y),
                    );
                }
                list.show_rows(ui, row_height, matches.len(), |ui, rows| {
                    for row in rows {
                        let entry = &self.entries[matches[row]];
                        let button = ui
                            .add_sized(
                                [ui.available_width(), row_height],
                                Button::selectable(self.selected == row, &entry.label).truncate(),
                            )
                            .on_hover_text(&entry.label);
                        if button.clicked() {
                            let was_selected = self.selected == row;
                            self.selected = row;
                            if was_selected && button.double_clicked() {
                                action = Some(Action::Insert(matches[row]));
                            }
                        }
                    }
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!matches.is_empty(), Button::new("Inserir"))
                    .clicked()
                {
                    action = matches.get(self.selected).copied().map(Action::Insert);
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(Action::Close);
                }
            });
            action
        });
        modal
            .inner
            .or_else(|| modal.should_close().then_some(Action::Close))
    }
}

impl App {
    pub(crate) fn open_formula_names(&mut self, ctx: &egui::Context) {
        let Some(book) = &self.model else { return };
        let origin = self
            .cell_editor
            .as_ref()
            .map_or(self.sheet, |editor| editor.origin.sheet);
        let replace = if let Some(editor) = &self.cell_editor {
            let Some(range) = editor.insertion_range(ctx) else {
                self.status = "Posicione o cursor onde o nome deve entrar na fórmula.".into();
                return;
            };
            Some(range)
        } else {
            None
        };
        let mut entries: Vec<_> = go_to::names_in_scope(book, origin)
            .filter(|item| is_name_identifier(&item.name))
            .map(|item| {
                let scope = if item.sheet_id.is_some() {
                    "Nesta aba"
                } else {
                    "Pasta de trabalho"
                };
                let formula = item.formula.trim_start_matches('=');
                Entry {
                    name: item.name.clone(),
                    filter: item.name.to_lowercase(),
                    label: format!("{}  ·  {scope}  ·  {formula}", item.name),
                    target: go_to::resolve_reference(book, origin, &item.formula, true).ok(),
                }
            })
            .collect();
        if entries.is_empty() {
            self.status = "Nenhum nome disponível para esta fórmula.".into();
            return;
        }
        entries.sort_by(|a, b| a.filter.cmp(&b.filter));
        self.formula_names = Some(FormulaNames {
            entries,
            replace,
            query: String::new(),
            selected: 0,
            focus: true,
        });
        ctx.request_repaint();
    }

    pub(crate) fn show_formula_names(&mut self, ctx: &egui::Context) {
        let Some(action) = self
            .formula_names
            .as_mut()
            .and_then(|picker| picker.show(ctx))
        else {
            return;
        };
        let picker = self.formula_names.take().unwrap();
        if let Action::Insert(index) = action {
            let entry = &picker.entries[index];
            let range = match picker.replace {
                Some(range) => range,
                None => {
                    self.begin_cell_editor(ctx, EditorStart::Typed("=".into()));
                    1..1
                }
            };
            if let Some(editor) = &mut self.cell_editor {
                let reference = entry.target.map(|target| SelectedReference {
                    sheet: target.sheet,
                    anchor: (target.range.top, target.range.left),
                    end: (target.range.bottom, target.range.right),
                });
                editor.insert_name(ctx, range, &entry.name, reference);
                self.status = "Editando fórmula · Enter para confirmar · Esc para cancelar".into();
            }
        }
        if self.cell_editor.is_some() {
            ctx.memory_mut(|memory| memory.request_focus(CellEditor::id()));
        }
        ctx.request_repaint();
    }
}
