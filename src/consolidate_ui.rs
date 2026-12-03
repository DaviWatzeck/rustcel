use super::{egui, go_to};
use rustcel::book::{
    Book, ConsolidationFunction, ConsolidationOptions, ConsolidationPlan, ConsolidationSource,
    absolute_name_reference,
};

pub(super) enum Action {
    Plan(Vec<ConsolidationSource>, ConsolidationOptions, (i32, i32)),
    Apply(ConsolidationPlan),
    Close,
}

pub(super) struct Dialog {
    source_sheet: u32,
    reference: String,
    sources: Vec<(ConsolidationSource, String)>,
    selected: Option<usize>,
    destination: String,
    options: ConsolidationOptions,
    pub review: Option<ConsolidationPlan>,
    pub error: Option<String>,
}

impl Dialog {
    pub fn new(sheet: u32, destination: String) -> Self {
        Self {
            source_sheet: sheet,
            reference: String::new(),
            sources: Vec::new(),
            selected: None,
            destination,
            options: ConsolidationOptions::default(),
            review: None,
            error: None,
        }
    }

    fn add_reference(&mut self, book: &Book) -> rustcel::book::Result<()> {
        let target = go_to::resolve_reference(book, self.source_sheet, &self.reference, false)?;
        let source = ConsolidationSource {
            sheet: target.sheet,
            range: target.range,
        };
        if let Some(index) = self.sources.iter().position(|(known, _)| *known == source) {
            self.selected = Some(index);
            return Err("Esse intervalo já está na lista.".into());
        }
        let name = &book.workbook.worksheet(target.sheet)?.name;
        self.selected = Some(self.sources.len());
        self.sources
            .push((source, absolute_name_reference(name, target.range)?));
        self.reference.clear();
        Ok(())
    }

    pub fn show(&mut self, ctx: &egui::Context, book: Option<&Book>) -> Option<Action> {
        let modal = egui::Modal::new(egui::Id::new("consolidar_dados")).show(ctx, |ui| {
            ui.set_width(464.);
            ui.heading("Consolidar dados");
            let Some(book) = book else {
                ui.spinner();
                return None;
            };
            if let Some(review) = &self.review {
                let range = super::workspace_ui::filter_range_address(review.area);
                ui.label(format!(
                    "A consolidação vai substituir dados em {range} ({} células preenchidas).",
                    review.overwrites
                ));
                return ui
                    .horizontal(|ui| {
                        if ui.button("Voltar").clicked() {
                            self.review = None;
                        }
                        if ui.button("Substituir dados").clicked()
                            && let Some(plan) = self.review.take()
                        {
                            return Some(Action::Apply(plan));
                        }
                        None
                    })
                    .inner;
            }

            ui.horizontal(|ui| {
                ui.label("Função");
                egui::ComboBox::from_id_salt("consolidation_function")
                    .selected_text(self.options.function.label())
                    .show_ui(ui, |ui| {
                        for f in ConsolidationFunction::ALL {
                            ui.selectable_value(&mut self.options.function, f, f.label());
                        }
                    });
            });
            ui.label("Intervalos de origem");
            ui.horizontal(|ui| {
                let name = &book.workbook.worksheets[self.source_sheet as usize].name;
                egui::ComboBox::from_id_salt("consolidation_sheet")
                    .width(132.)
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (index, sheet) in book.workbook.worksheets.iter().enumerate() {
                            ui.selectable_value(&mut self.source_sheet, index as u32, &sheet.name);
                        }
                    });
                let reference = ui.add(
                    egui::TextEdit::singleline(&mut self.reference)
                        .id(egui::Id::new("consolidation_reference"))
                        .desired_width(178.)
                        .hint_text("A1:D20"),
                );
                let enter =
                    reference.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.button("Adicionar").clicked() || enter {
                    self.error = self.add_reference(book).err();
                }
            });
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(94.).show(ui, |ui| {
                    ui.set_min_size(egui::vec2(438., 60.));
                    for (index, (_, label)) in self.sources.iter().enumerate() {
                        if ui
                            .selectable_label(self.selected == Some(index), label)
                            .clicked()
                        {
                            self.selected = Some(index);
                        }
                    }
                });
            });
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Remover"))
                .clicked()
                && let Some(index) = self.selected.take()
            {
                self.sources.remove(index);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Usar rótulos");
                ui.checkbox(&mut self.options.top_labels, "Linha superior");
                ui.checkbox(&mut self.options.left_labels, "Coluna esquerda");
            });
            ui.checkbox(
                &mut self.options.link_sources,
                "Criar vínculos com os dados de origem",
            );
            ui.horizontal(|ui| {
                ui.label("Destino na aba atual");
                ui.add(egui::TextEdit::singleline(&mut self.destination).desired_width(96.));
            });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::DARK_RED, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.sources.is_empty(), egui::Button::new("Consolidar"))
                    .clicked()
                {
                    if let Some(at) = go_to::cell(&self.destination, false) {
                        self.error = None;
                        return Some(Action::Plan(
                            self.sources.iter().map(|(source, _)| *source).collect(),
                            self.options,
                            at,
                        ));
                    }
                    self.error = Some("Informe a primeira célula do destino.".into());
                }
                ui.button("Cancelar").clicked().then_some(Action::Close)
            })
            .inner
        });
        let close = book.is_some() && modal.should_close();
        modal.inner.or_else(|| close.then_some(Action::Close))
    }
}
