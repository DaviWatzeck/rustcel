use super::{egui, go_to, number_to_column};
use rustcel::book::{AdvancedFilterOptions, DataTableOptions, DataTablePlan, GridRange, Result};

pub(super) enum Action {
    Prepare(DataTableOptions),
    Apply(DataTablePlan),
    Remove((i32, i32)),
    Close,
}

pub(super) struct Dialog {
    selected: String,
    row: String,
    column: String,
    existing: Option<(i32, i32)>,
    pub review: Option<DataTablePlan>,
    pub error: Option<String>,
}

fn address((row, column): (i32, i32)) -> String {
    format!(
        "{}{row}",
        number_to_column(column).expect("valid data-table column")
    )
}

impl Dialog {
    pub fn new(options: DataTableOptions, existing: Option<(i32, i32)>) -> Self {
        let GridRange {
            top,
            left,
            bottom,
            right,
        } = options.range;
        let first = address((top, left));
        let selected = if (top, left) == (bottom, right) {
            first
        } else {
            format!("{first}:{}", address((bottom, right)))
        };
        Self {
            selected,
            row: options.row_input.map(address).unwrap_or_default(),
            column: options.column_input.map(address).unwrap_or_default(),
            existing,
            review: None,
            error: None,
        }
    }

    fn options(&self) -> Result<DataTableOptions> {
        let coordinate = |value: &str| {
            if value.trim().is_empty() {
                Ok(None)
            } else {
                go_to::cell(value, false)
                    .map(Some)
                    .ok_or("Informe um endereço de célula, como B4.")
            }
        };
        Ok(DataTableOptions {
            range: AdvancedFilterOptions::parse_range(&self.selected)
                .ok_or("Informe o intervalo da tabela, incluindo os cabeçalhos.")?,
            row_input: coordinate(&self.row)?,
            column_input: coordinate(&self.column)?,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::new("tabela_de_dados")).show(ctx, |ui| {
            ui.set_width(427.);
            ui.heading("Tabela de Dados");
            if busy {
                ui.spinner();
                return None;
            }
            if let Some(plan) = &self.review {
                let range = super::workspace_ui::filter_range_address(plan.body);
                ui.label(format!(
                    "A tabela vai substituir {} células de {range}.",
                    plan.overwrites
                ));
                return ui
                    .horizontal(|ui| {
                        if ui.button("Voltar").clicked() {
                            self.review = None;
                        }
                        if ui.button("Substituir e calcular").clicked() {
                            return self.review.take().map(Action::Apply);
                        }
                        None
                    })
                    .inner;
            }
            egui::Grid::new("entradas_tabela_de_dados")
                .num_columns(2)
                .show(ui, |ui| {
                    for (id, name, value) in [
                        (
                            "data_table_area",
                            "Intervalo selecionado",
                            &mut self.selected,
                        ),
                        (
                            "data_table_row",
                            "Célula de entrada da linha",
                            &mut self.row,
                        ),
                        (
                            "data_table_column",
                            "Célula de entrada da coluna",
                            &mut self.column,
                        ),
                    ] {
                        ui.label(name);
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .id(egui::Id::new(id))
                                .desired_width(139.),
                        );
                        ui.end_row();
                    }
                });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Calcular tabela").clicked() {
                    match self.options() {
                        Ok(options) => {
                            self.error = None;
                            return Some(Action::Prepare(options));
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                if let Some(anchor) = self.existing
                    && ui.button("Remover tabela").clicked()
                {
                    return Some(Action::Remove(anchor));
                }
                ui.button("Cancelar").clicked().then_some(Action::Close)
            })
            .inner
        });
        let closed = !busy && modal.should_close();
        modal.inner.or_else(|| closed.then_some(Action::Close))
    }
}
