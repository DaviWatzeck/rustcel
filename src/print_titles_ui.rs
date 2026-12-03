use eframe::egui;
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::GridRange;

#[derive(Clone, Copy)]
enum Axis {
    Rows,
    Columns,
}

impl Axis {
    fn reference(self, selection: GridRange) -> String {
        match self {
            Self::Rows => format!("${}:${}", selection.top, selection.bottom),
            Self::Columns => format!(
                "${}:${}",
                number_to_column(selection.left).unwrap(),
                number_to_column(selection.right).unwrap()
            ),
        }
    }
}

pub(super) enum Action {
    Apply,
    Cancel,
}

pub(super) struct Dialog {
    pub(super) sheet: u32,
    pub(super) rows: String,
    pub(super) columns: String,
    pub(super) error: Option<String>,
    existing_invalid: bool,
    pick: Option<Axis>,
}

impl Dialog {
    pub(super) fn new(sheet: u32, references: Option<[String; 2]>) -> Self {
        let existing_invalid = references.is_none();
        let [rows, columns] = references.unwrap_or_default();
        Self {
            sheet,
            rows,
            columns,
            error: None,
            existing_invalid,
            pick: None,
        }
    }

    pub(super) fn picking(&self) -> bool {
        self.pick.is_some()
    }

    pub(super) fn show_picker(&mut self, ctx: &egui::Context, selection: GridRange) {
        let Some(axis) = self.pick else { return };
        let reference = axis.reference(selection);
        let confirm =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let cancel =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        egui::TopBottomPanel::top("print_titles_picker")
            .frame(super::band(super::CHROME, 6))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(match axis {
                        Axis::Rows => "Selecione na grade as linhas a repetir",
                        Axis::Columns => "Selecione na grade as colunas a repetir",
                    });
                    ui.strong(&reference);
                    if ui.button("Confirmar seleção").clicked() || confirm {
                        match axis {
                            Axis::Rows => self.rows = reference,
                            Axis::Columns => self.columns = reference,
                        }
                        self.error = None;
                        self.pick = None;
                    }
                    if ui.button("Voltar").clicked() || cancel {
                        self.pick = None;
                    }
                });
            });
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        let mut changed = false;
        let modal = egui::Modal::new(egui::Id::new("print_titles")).show(ctx, |ui| {
            ui.set_width(405.);
            ui.heading("Imprimir títulos");
            ui.label("As linhas e colunas escolhidas se repetem em cada página.");
            if self.existing_invalid {
                ui.label("Redefina os intervalos de títulos gravados nesta aba.");
            }
            for (axis, label, hint, button, value) in [
                (
                    Axis::Rows,
                    "Linhas a repetir no topo",
                    "$1:$3",
                    "Selecionar linhas",
                    &mut self.rows,
                ),
                (
                    Axis::Columns,
                    "Colunas a repetir à esquerda",
                    "$A:$B",
                    "Selecionar colunas",
                    &mut self.columns,
                ),
            ] {
                ui.label(label);
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(value)
                                .hint_text(hint)
                                .desired_width(199.),
                        )
                        .changed();
                    if ui.button(button).clicked() {
                        self.pick = Some(axis);
                    }
                });
            }
            if !changed && let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    action = Some(Action::Apply);
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(Action::Cancel);
                }
            });
        });
        if changed {
            self.error = None;
        }
        if modal.should_close() {
            Some(Action::Cancel)
        } else {
            action
        }
    }
}
