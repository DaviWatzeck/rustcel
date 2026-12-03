use eframe::egui;
use rustcel::book::{SubtotalFunction, SubtotalOptions};
use std::collections::BTreeSet;

pub(super) enum Action {
    Apply(SubtotalOptions, Option<(i32, i32)>),
    Remove((i32, i32)),
    Cancel,
}

pub(super) struct Dialog {
    options: SubtotalOptions,
    headers: Vec<(i32, String)>,
    columns: BTreeSet<i32>,
    replacing: Option<(i32, i32)>,
}

impl Dialog {
    pub(super) fn new(
        options: SubtotalOptions,
        headers: Vec<(i32, String)>,
        replacing: Option<(i32, i32)>,
    ) -> Self {
        Self {
            columns: options.columns.iter().copied().collect(),
            options,
            headers,
            replacing,
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("subtotal")).show(ctx, |ui| {
            ui.set_width(365.);
            ui.heading("Subtotal");
            action = self.show_options(ui);
        });
        if modal.should_close() {
            Some(Action::Cancel)
        } else {
            action
        }
    }
    fn show_options(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        let options = &mut self.options;
        let label = |column| {
            self.headers
                .iter()
                .find(|(index, _)| *index == column)
                .map(|(_, name)| name.as_str())
                .unwrap_or_default()
        };
        ui.label("A cada alteração em");
        egui::ComboBox::from_id_salt("subtotal_group")
            .width(260.)
            .selected_text(label(options.group_by))
            .show_ui(ui, |ui| {
                for (column, name) in &self.headers {
                    ui.selectable_value(&mut options.group_by, *column, name);
                }
            });
        if options.subgroup_by == Some(options.group_by) {
            options.subgroup_by = None;
        }
        ui.label("Segunda categoria");
        egui::ComboBox::from_id_salt("subtotal_subgroup")
            .width(260.)
            .selected_text(options.subgroup_by.map_or("Nenhuma", label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut options.subgroup_by, None, "Nenhuma");
                for (column, name) in &self.headers {
                    if *column != options.group_by {
                        ui.selectable_value(&mut options.subgroup_by, Some(*column), name);
                    }
                }
            });
        ui.label("Usar função");
        egui::ComboBox::from_id_salt("subtotal_function")
            .width(260.)
            .selected_text(options.function.label())
            .show_ui(ui, |ui| {
                for function in SubtotalFunction::OPTIONS {
                    ui.selectable_value(&mut options.function, function, function.label());
                }
            });
        self.columns.remove(&options.group_by);
        if let Some(column) = options.subgroup_by {
            self.columns.remove(&column);
        }
        ui.label("Adicionar subtotal a");
        egui::ScrollArea::vertical()
            .max_height(156.)
            .show(ui, |ui| {
                for (column, name) in &self.headers {
                    if *column == options.group_by || options.subgroup_by == Some(*column) {
                        continue;
                    }
                    let mut included = self.columns.contains(column);
                    if ui.checkbox(&mut included, name).changed() {
                        if included {
                            self.columns.insert(*column);
                        } else {
                            self.columns.remove(column);
                        }
                    }
                }
            });
        ui.checkbox(
            &mut options.page_break_between_groups,
            "Quebra de página entre grupos",
        );
        ui.checkbox(&mut options.summary_below, "Resumo abaixo dos dados");
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.columns.is_empty(),
                    egui::Button::new(if self.replacing.is_some() {
                        "Substituir subtotais"
                    } else {
                        "Inserir subtotais"
                    }),
                )
                .clicked()
            {
                action = Some(Action::Apply(
                    SubtotalOptions {
                        columns: self.columns.iter().copied().collect(),
                        ..options.clone()
                    },
                    self.replacing,
                ));
            }
            if let Some(active) = self.replacing
                && ui.button("Remover todos").clicked()
            {
                action = Some(Action::Remove(active));
            }
            if ui.button("Cancelar").clicked() {
                action = Some(Action::Cancel);
            }
        });
        action
    }
}
