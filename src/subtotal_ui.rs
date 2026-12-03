use eframe::egui;
use rustcel::book::{GridRange, SubtotalFunction, SubtotalOptions};
use std::collections::BTreeSet;

pub(super) enum Action {
    Apply(SubtotalOptions),
    Remove((i32, i32)),
    Cancel,
}

pub(super) enum Dialog {
    Insert(Options),
    Remove { active: (i32, i32), count: usize },
}

pub(super) struct Options {
    area: GridRange,
    headers: Vec<(i32, String)>,
    group_by: i32,
    subgroup_by: Option<i32>,
    columns: BTreeSet<i32>,
    function: SubtotalFunction,
    summary_below: bool,
}

impl Dialog {
    pub(super) fn new(area: GridRange, headers: Vec<(i32, String)>, summary_below: bool) -> Self {
        Self::Insert(Options {
            area,
            headers,
            group_by: area.left,
            subgroup_by: None,
            columns: [area.right].into(),
            function: SubtotalFunction::Sum,
            summary_below,
        })
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("subtotal")).show(ctx, |ui| {
            ui.set_width(365.);
            ui.heading("Subtotal");
            match self {
                Self::Insert(options) => action = options.show(ui),
                Self::Remove { active, count } => {
                    ui.label(format!(
                        "A lista contém {} subtotais e um total geral.",
                        *count - 1
                    ));
                    ui.label("Os detalhes da lista serão mantidos.");
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Remover todos").clicked() {
                            action = Some(Action::Remove(*active));
                        }
                        if ui.button("Cancelar").clicked() {
                            action = Some(Action::Cancel);
                        }
                    });
                }
            }
        });
        if modal.should_close() {
            Some(Action::Cancel)
        } else {
            action
        }
    }
}

impl Options {
    fn show(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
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
            .selected_text(label(self.group_by))
            .show_ui(ui, |ui| {
                for (column, name) in &self.headers {
                    ui.selectable_value(&mut self.group_by, *column, name);
                }
            });
        if self.subgroup_by == Some(self.group_by) {
            self.subgroup_by = None;
        }
        ui.label("Segunda categoria");
        egui::ComboBox::from_id_salt("subtotal_subgroup")
            .width(260.)
            .selected_text(self.subgroup_by.map_or("Nenhuma", label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.subgroup_by, None, "Nenhuma");
                for (column, name) in &self.headers {
                    if *column != self.group_by {
                        ui.selectable_value(&mut self.subgroup_by, Some(*column), name);
                    }
                }
            });
        ui.label("Usar função");
        egui::ComboBox::from_id_salt("subtotal_function")
            .width(260.)
            .selected_text(self.function.label())
            .show_ui(ui, |ui| {
                for function in SubtotalFunction::OPTIONS {
                    ui.selectable_value(&mut self.function, function, function.label());
                }
            });
        self.columns.remove(&self.group_by);
        if let Some(column) = self.subgroup_by {
            self.columns.remove(&column);
        }
        ui.label("Adicionar subtotal a");
        egui::ScrollArea::vertical()
            .max_height(156.)
            .show(ui, |ui| {
                for (column, name) in &self.headers {
                    if *column == self.group_by || self.subgroup_by == Some(*column) {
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
        ui.checkbox(&mut self.summary_below, "Resumo abaixo dos dados");
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.columns.is_empty(),
                    egui::Button::new("Inserir subtotais"),
                )
                .clicked()
            {
                action = Some(Action::Apply(SubtotalOptions {
                    area: self.area,
                    group_by: self.group_by,
                    subgroup_by: self.subgroup_by,
                    columns: self.columns.iter().copied().collect(),
                    function: self.function,
                    summary_below: self.summary_below,
                }));
            }
            if ui.button("Cancelar").clicked() {
                action = Some(Action::Cancel);
            }
        });
        action
    }
}
