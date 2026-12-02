use super::{Book, SortTarget, egui, number_to_column};

pub(super) struct DuplicatesDialog {
    pub target: SortTarget,
    columns: Vec<Column>,
    pub result: Option<(usize, usize)>,
    pub error: Option<String>,
}

struct Column {
    number: i32,
    letter: String,
    heading: String,
    selected: bool,
}

pub(super) enum DuplicatesAction {
    Apply(Vec<i32>),
    Close,
}

pub(super) fn summary(removed: usize, remaining: usize) -> String {
    let removed = match removed {
        0 => "Nenhuma duplicata encontrada".into(),
        1 => "1 duplicata removida".into(),
        count => format!("{count} duplicatas removidas"),
    };
    let remaining = match remaining {
        1 => "1 registro único".into(),
        count => format!("{count} registros únicos"),
    };
    format!("{removed} · {remaining}")
}

impl DuplicatesDialog {
    pub fn new(book: &Book, sheet: u32, target: SortTarget) -> Self {
        let columns = (target.area.left..=target.area.right)
            .map(|number| Column {
                number,
                letter: number_to_column(number).unwrap(),
                heading: book
                    .get_formatted_cell_value(sheet, target.area.top, number)
                    .unwrap_or_default(),
                selected: true,
            })
            .collect();
        Self {
            target,
            columns,
            result: None,
            error: None,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<DuplicatesAction> {
        let modal = egui::Modal::new(egui::Id::new("remove_duplicates")).show(ctx, |ui| {
            ui.set_width(368.);
            ui.heading("Remover Duplicatas");
            if let Some((removed, remaining)) = self.result {
                ui.label(summary(removed, remaining));
                return ui.button("OK").clicked().then_some(DuplicatesAction::Close);
            }
            ui.label("Escolha as colunas que identificam registros duplicados.");
            if busy {
                ui.spinner();
                return None;
            }
            ui.add_enabled(
                !self.target.fixed_header,
                egui::Checkbox::new(&mut self.target.has_header, "Meus dados contêm cabeçalhos"),
            );
            ui.horizontal(|ui| {
                if ui.button("Selecionar tudo").clicked() {
                    for column in &mut self.columns {
                        column.selected = true;
                    }
                }
                if ui.button("Desmarcar tudo").clicked() {
                    for column in &mut self.columns {
                        column.selected = false;
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(238.)
                .show(ui, |ui| {
                    for column in &mut self.columns {
                        let label = if self.target.has_header && !column.heading.is_empty() {
                            format!("{} · {}", column.letter, column.heading)
                        } else {
                            format!("Coluna {}", column.letter)
                        };
                        ui.checkbox(&mut column.selected, label);
                    }
                });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                let enabled = self.columns.iter().any(|column| column.selected);
                if ui
                    .add_enabled(enabled, egui::Button::new("Remover duplicatas"))
                    .clicked()
                {
                    return Some(DuplicatesAction::Apply(
                        self.columns
                            .iter()
                            .filter(|column| column.selected)
                            .map(|column| column.number)
                            .collect(),
                    ));
                }
                ui.button("Cancelar")
                    .clicked()
                    .then_some(DuplicatesAction::Close)
            })
            .inner
        });
        let closed = !busy && modal.should_close();
        modal
            .inner
            .or_else(|| closed.then_some(DuplicatesAction::Close))
    }
}
