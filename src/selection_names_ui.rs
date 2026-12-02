use crate::{App, Finished};
use eframe::egui::{self, Align, Button, Label, Layout, ScrollArea};
use rustcel::book::{GridRange, NameEdges, NamesFromSelection};

pub(crate) struct SelectionNamesDialog {
    sheet: u32,
    source: GridRange,
    edges: NameEdges,
    overwrite: bool,
    pub(crate) preview: Option<NamesFromSelection>,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Copy)]
enum Action {
    Preview,
    Back,
    Apply,
    Close,
}

impl SelectionNamesDialog {
    fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let modal = egui::Modal::new("selection_names".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 32.).clamp(240., 540.));
            ui.spacing_mut().item_spacing.y = 8.;
            ui.heading("Criar a partir da Seleção");
            let mut action = None;
            if let Some(preview) = &self.preview {
                if preview.conflicts {
                    ui.checkbox(
                        &mut self.overwrite,
                        "Substituir nomes existentes e usar o último rótulo repetido",
                    );
                }
                if preview.ignored != 0 {
                    ui.label(format!("Rótulos ignorados · {}", preview.ignored));
                }
                let count = preview.pending(self.overwrite);
                if preview.entries.is_empty() {
                    ui.label("Nenhum rótulo utilizável nas bordas escolhidas.");
                } else {
                    ui.separator();
                    ui.label(egui::RichText::new("Nome e intervalo").strong());
                    ScrollArea::vertical().max_height(210.).show_rows(
                        ui,
                        21.,
                        preview.entries.len(),
                        |ui, rows| {
                            for item in &preview.entries[rows] {
                                ui.horizontal(|ui| {
                                    let width = ui.available_width();
                                    let reference = item.preview_reference(self.overwrite);
                                    let notice = if item.table {
                                        "Em uso por tabela"
                                    } else if !item.changes(self.overwrite) {
                                        "Manter existente"
                                    } else if item.existing() {
                                        "Substituir"
                                    } else if item.repeated() {
                                        "Rótulo repetido"
                                    } else {
                                        ""
                                    };
                                    ui.add_sized(
                                        [width * 0.27, 21.],
                                        Label::new(&item.name).truncate(),
                                    )
                                    .on_hover_text(&item.name);
                                    ui.add_sized(
                                        [width * 0.43, 21.],
                                        Label::new(reference).truncate(),
                                    )
                                    .on_hover_text(reference);
                                    ui.add(Label::new(notice).truncate());
                                });
                            }
                        },
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            count != 0,
                            Button::new(if count == 1 {
                                "Aplicar 1 nome".into()
                            } else {
                                format!("Aplicar {count} nomes")
                            }),
                        )
                        .clicked()
                    {
                        action = Some(Action::Apply);
                    }
                    if ui.button("Voltar").clicked() {
                        action = Some(Action::Back);
                    }
                    if ui.button("Cancelar").clicked() {
                        action = Some(Action::Close);
                    }
                });
            } else {
                ui.label("Onde estão os rótulos na seleção?");
                egui::Grid::new("name_edges").num_columns(2).show(ui, |ui| {
                    ui.add_enabled_ui(self.source.top < self.source.bottom, |ui| {
                        ui.checkbox(&mut self.edges.top, "Linha superior");
                    });
                    ui.add_enabled_ui(self.source.left < self.source.right, |ui| {
                        ui.checkbox(&mut self.edges.left, "Coluna à esquerda");
                    });
                    ui.end_row();
                    ui.add_enabled_ui(self.source.top < self.source.bottom, |ui| {
                        ui.checkbox(&mut self.edges.bottom, "Linha inferior");
                    });
                    ui.add_enabled_ui(self.source.left < self.source.right, |ui| {
                        ui.checkbox(&mut self.edges.right, "Coluna à direita");
                    });
                    ui.end_row();
                });
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(self.edges.any(), Button::new("Pré-visualizar"))
                        .clicked()
                    {
                        action = Some(Action::Preview);
                    }
                    if ui.button("Cancelar").clicked() {
                        action = Some(Action::Close);
                    }
                });
            }
            action
        });
        modal
            .inner
            .or_else(|| modal.should_close().then_some(Action::Close))
    }
}

impl App {
    pub(crate) fn open_selection_names(&mut self) {
        if !self.require_single_area() {
            return;
        }
        let source = self.selection();
        let top = source.top < source.bottom;
        if !top && source.left == source.right {
            self.status = "Selecione os dados junto com os rótulos.".into();
            return;
        }
        self.selection_names_dialog = Some(SelectionNamesDialog {
            sheet: self.sheet,
            source,
            edges: NameEdges {
                top,
                left: !top,
                bottom: false,
                right: false,
            },
            overwrite: false,
            preview: None,
            error: None,
        });
    }

    pub(crate) fn show_selection_names(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.selection_names_dialog else {
            return;
        };
        if self.model.is_none() {
            return;
        }
        match dialog.show(ctx) {
            Some(Action::Close) => self.selection_names_dialog = None,
            Some(Action::Back) => {
                dialog.preview = None;
                dialog.error = None;
            }
            Some(Action::Preview) => {
                let (sheet, source, edges) = (dialog.sheet, dialog.source, dialog.edges);
                let book = self.model.take().unwrap();
                self.start(
                    ctx.clone(),
                    "Lendo os rótulos da seleção…",
                    move || {
                        let result = book.names_from_selection(sheet, source, edges);
                        Finished::SelectionNamesPreview(book, result)
                    },
                );
            }
            Some(Action::Apply) => {
                let preview = dialog.preview.take().unwrap();
                let overwrite = dialog.overwrite;
                let mut book = self.model.take().unwrap();
                self.start(ctx.clone(), "Criando nomes definidos…", move || {
                    let (edit, added, replaced) =
                        book.apply_names_from_selection(preview, overwrite);
                    Finished::SelectionNamesApplied(book, edit, added, replaced)
                });
            }
            None => {}
        }
    }
}
