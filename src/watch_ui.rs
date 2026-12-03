use super::{App, INK, MUTED, SheetEdit, go_to, number_to_column, workspace_ui};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use ironcalc::base::types::SheetState;
use rustcel::book::{Book, GridRange, SearchAddress};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct WatchWindow {
    pub(super) open: bool,
    docked: bool,
    revision: Option<u64>,
    addresses: Vec<SearchAddress>,
    selected: BTreeSet<SearchAddress>,
    last_click: Option<(SearchAddress, f64)>,
    visible_entries: BTreeMap<SearchAddress, [String; 6]>,
    add: Option<Draft>,
}

struct Draft {
    address: String,
    error: Option<String>,
    focus: bool,
}

enum Action {
    Add,
    Delete,
    GoTo(SearchAddress),
    Dock,
    Close,
}

impl WatchWindow {
    fn sync(&mut self, model: Option<&Book>, revision: u64) {
        if let Some(book) = model
            && self.revision != Some(revision)
        {
            self.addresses = book.watch_addresses();
            self.selected
                .retain(|addr| self.addresses.binary_search(addr).is_ok());
            self.visible_entries.clear();
            self.last_click = None;
            self.revision = Some(revision);
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        model: Option<&Book>,
        title: &str,
        editable: bool,
        ready: bool,
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(editable, egui::Button::new("Adicionar inspeção…"))
                .clicked()
            {
                action = Some(Action::Add);
            }
            if ui
                .add_enabled(
                    editable && !self.selected.is_empty(),
                    egui::Button::new("Excluir inspeção"),
                )
                .clicked()
            {
                action = Some(Action::Delete);
            }
            let dock = if self.docked {
                "Desencaixar"
            } else {
                "Fixar no rodapé"
            };
            if ui.button(dock).clicked() {
                action = Some(Action::Dock);
            }
            if self.docked && ui.button("Fechar inspeção").clicked() {
                action = Some(Action::Close);
            }
        });
        ui.separator();
        if self.addresses.is_empty() {
            ui.label("Adicione uma célula ou um intervalo para acompanhar.");
            return action;
        }
        let size = (ui.available_width() - 13.).max(240.);
        let widths = [0.17, 0.15, 0.13, 0.09, 0.17, 0.29].map(|part| size * part);
        let header = ui
            .allocate_exact_size(Vec2::new(size, 22.), Sense::hover())
            .0;
        ui.painter().rect_filled(header, 3., workspace_ui::HEADER);
        paint_columns(
            ui,
            header,
            widths,
            &["Pasta", "Planilha", "Nome", "Célula", "Valor", "Fórmula"],
        );
        let mut shown = BTreeMap::new();
        egui::ScrollArea::vertical()
            .id_salt("inspected_cells")
            .max_height(ui.available_height().clamp(65., 390.))
            .auto_shrink([false, false])
            .show_rows(ui, 21., self.addresses.len(), |ui, rows| {
                for index in rows {
                    let address = self.addresses[index];
                    let cached = if let Some(book) = model {
                        shown
                            .entry(address)
                            .or_insert_with(|| watch_values(book, title, address))
                    } else {
                        let Some(entry) = self.visible_entries.get(&address) else {
                            continue;
                        };
                        entry
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(size, 21.), Sense::click());
                    if self.selected.contains(&address) {
                        ui.painter().rect_filled(rect, 2., super::ACCENT_BG);
                    } else if response.hovered() && ready {
                        ui.painter().rect_filled(rect, 2., Color32::from_gray(245));
                    }
                    paint_columns(ui, rect, widths, &cached.each_ref().map(String::as_str));
                    if ready && response.clicked() {
                        let (now, extend) = ui.input(|input| (input.time, input.modifiers.command));
                        let delay = ui
                            .ctx()
                            .options(|options| options.input_options.max_double_click_delay);
                        let double_click =
                            self.last_click.take().is_some_and(|(previous, when)| {
                                previous == address && now - when < delay
                            });
                        if extend {
                            if !self.selected.remove(&address) {
                                self.selected.insert(address);
                            }
                        } else {
                            self.selected = BTreeSet::from([address]);
                            if double_click {
                                action = Some(Action::GoTo(address));
                            } else {
                                self.last_click = Some((address, now));
                            }
                        }
                    }
                    if response.hovered() {
                        response
                            .on_hover_text([cached[3].as_str(), &cached[4], &cached[5]].join("\n"));
                    }
                }
            });
        if model.is_some() {
            self.visible_entries = shown;
        }
        action
    }
}

fn paint_columns(ui: &egui::Ui, row: Rect, widths: [f32; 6], items: &[&str; 6]) {
    let mut x = row.left();
    for (&text, width) in items.iter().zip(widths) {
        let rect = Rect::from_min_size(Pos2::new(x, row.top()), Vec2::new(width, row.height()));
        ui.painter_at(rect).text(
            rect.left_center() + Vec2::new(5., 0.),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(12.),
            INK,
        );
        x += width;
    }
    ui.painter().hline(
        row.x_range(),
        row.bottom(),
        Stroke::new(0.5, Color32::from_gray(222)),
    );
}

fn watch_values(
    book: &Book,
    title: &str,
    SearchAddress { sheet, row, column }: SearchAddress,
) -> [String; 6] {
    let range = GridRange::between((row, column), (row, column));
    let tab = &book.workbook.worksheets[sheet as usize];
    let formula = book
        .data_table_formula_label(sheet, (row, column))
        .or_else(|| {
            let cell = tab.cell(row, column)?;
            cell.has_formula()
                .then(|| book.get_localized_cell_content(sheet, row, column).ok())
                .flatten()
        })
        .unwrap_or_default();
    [
        title.into(),
        tab.name.clone(),
        go_to::selection_name(book, sheet, range)
            .unwrap_or_default()
            .into(),
        format!("${}${row}", number_to_column(column).unwrap()),
        book.get_formatted_cell_value(sheet, row, column)
            .unwrap_or_default(),
        formula,
    ]
}

impl App {
    pub(super) fn show_watch_panel(&mut self, ctx: &egui::Context, docked: bool) {
        if !self.watch_window.open || self.watch_window.docked != docked {
            return;
        }
        let ready = self.model.is_some() && self.task.is_none() && self.cell_editor.is_none();
        let editable = ready && self.limitations.is_empty();
        self.watch_window
            .sync(self.model.as_ref(), self.history.current);
        let mut open = true;
        let show = |ui: &mut egui::Ui| {
            self.watch_window
                .show(ui, self.model.as_ref(), &self.title, editable, ready)
        };
        let action = if docked {
            egui::TopBottomPanel::bottom("watch_dock")
                .resizable(true)
                .default_height(164.)
                .height_range(105. ..=360.)
                .show(ctx, show)
                .inner
        } else {
            egui::Window::new("Janela de Inspeção")
                .id(egui::Id::new("watch_window"))
                .open(&mut open)
                .default_width(685.)
                .default_height(210.)
                .min_width(385.)
                .show(ctx, show)
                .and_then(|result| result.inner)
                .flatten()
        };
        if !open {
            self.watch_window.open = false;
        }
        match action {
            Some(Action::Close) => self.watch_window.open = false,
            Some(Action::Dock) => {
                self.watch_window.docked = !docked;
                self.watch_window.last_click = None;
                ctx.request_repaint();
            }
            Some(Action::Add) => {
                let address = if self.selection_areas.is_some() {
                    String::new()
                } else {
                    workspace_ui::filter_range_address(self.selection())
                };
                self.watch_window.add = Some(Draft {
                    address,
                    error: None,
                    focus: true,
                });
            }
            Some(Action::Delete) => {
                if let Some(edit) = self
                    .model
                    .as_mut()
                    .unwrap()
                    .remove_watches(std::mem::take(&mut self.watch_window.selected))
                {
                    self.history.record(Some(SheetEdit::Watches(edit)));
                    self.status = "Inspeções excluídas · Ctrl+Z para desfazer".into();
                }
            }
            Some(Action::GoTo(SearchAddress { sheet, row, column })) => {
                let range = GridRange::between((row, column), (row, column));
                let result = if self.model.as_ref().unwrap().workbook.worksheets[sheet as usize]
                    .state
                    == SheetState::Visible
                {
                    self.go_to_target(go_to::Target { sheet, range })
                } else {
                    Err("Reexiba essa planilha para ir até a célula.".into())
                };
                if let Err(error) = result {
                    self.status = error;
                }
            }
            None => {}
        }
    }

    pub(super) fn show_add_watch(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.watch_window.add else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("add_watch")).show(ctx, |ui| {
            ui.set_width(310.);
            ui.heading("Adicionar inspeção");
            let label = ui.label("Célula ou intervalo");
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut draft.address)
                        .id(egui::Id::new("watch_address"))
                        .hint_text("Seleção atual")
                        .desired_width(300.),
                )
                .labelled_by(label.id);
            if std::mem::take(&mut draft.focus) {
                edit.request_focus();
                go_to::select_text(&edit, &draft.address);
            }
            if let Some(error) = &draft.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            } else {
                ui.colored_label(MUTED, "Use um endereço da planilha ou um nome definido.");
            }
            ui.horizontal(|ui| {
                confirm = ui.button("Adicionar").clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Enter));
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if confirm {
            let draft = self.watch_window.add.take().unwrap();
            match self.add_watch_entries(&draft.address) {
                Ok((count, Some(edit))) => {
                    self.history.record(Some(SheetEdit::Watches(edit)));
                    self.status = format!("{count} células adicionadas à inspeção");
                }
                Ok(_) => self.status = "As células já estão na inspeção.".into(),
                Err(error) => {
                    self.watch_window.add = Some(Draft {
                        error: Some(error),
                        focus: true,
                        ..draft
                    })
                }
            }
        } else if cancel || modal.should_close() {
            self.watch_window.add = None;
        }
    }

    pub(super) fn adding_watch(&self) -> bool {
        self.watch_window.add.is_some()
    }

    fn add_watch_entries(
        &mut self,
        input: &str,
    ) -> rustcel::book::Result<(usize, Option<rustcel::book::WatchEdit>)> {
        let range = self.selection();
        let Some(book) = &mut self.model else {
            return Err("A pasta ainda está em processamento.".into());
        };
        let input = input.trim();
        if input.is_empty()
            && let Some(areas) = &self.selection_areas
        {
            return book.add_watches(self.sheet, areas.coordinates());
        }
        let go_to::Target { sheet, range } = if input.is_empty() {
            go_to::Target {
                sheet: self.sheet,
                range,
            }
        } else {
            go_to::resolve(book, self.sheet, input)?
        };
        let cells = (range.top..=range.bottom)
            .flat_map(|row| (range.left..=range.right).map(move |col| (row, col)));
        book.add_watches(sheet, cells)
    }
}
