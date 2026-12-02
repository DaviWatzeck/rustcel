use eframe::egui::{self, Color32, RichText, TextEdit};
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::{GridRange, TextSplit};

pub(super) enum SplitAction {
    Prepare(TextSplit, (i32, i32), bool),
    Close,
}

pub(super) struct SplitDialog {
    pub source: GridRange,
    pub error: Option<String>,
    sample: Vec<(i32, String)>,
    fixed: bool,
    markers: String,
    separators: [bool; 4],
    custom: String,
    quote: Option<char>,
    combine: bool,
    as_text: bool,
    destination: String,
}

impl SplitDialog {
    pub fn new(source: GridRange, sample: Vec<(i32, String)>) -> Self {
        Self {
            source,
            error: None,
            sample,
            fixed: false,
            markers: String::new(),
            separators: [false, true, false, false],
            custom: String::new(),
            quote: Some('"'),
            combine: false,
            as_text: true,
            destination: format!("{}{}", number_to_column(source.left).unwrap(), source.top),
        }
    }

    fn options(&self) -> Result<TextSplit, String> {
        if self.fixed {
            let markers = self
                .markers
                .split_whitespace()
                .map(|value| value.parse::<usize>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Informe posições como 5 12.")?;
            return Ok(TextSplit::Fixed(markers));
        }
        let mut delimiters = self
            .separators
            .iter()
            .zip(['\t', ';', ',', ' '])
            .filter_map(|(&checked, delimiter)| checked.then_some(delimiter))
            .collect::<Vec<_>>();
        let mut custom = self.custom.chars();
        if let Some(delimiter) = custom.next() {
            if custom.next().is_some() {
                return Err("Informe um único caractere em Outro separador.".into());
            }
            delimiters.push(delimiter);
        }
        Ok(TextSplit::Delimited {
            delimiters,
            qualifier: self.quote,
            combine: self.combine,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<SplitAction> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("texto_para_colunas")).show(ctx, |ui| {
            ui.set_width(536.);
            ui.heading("Texto para Colunas");
            let column = number_to_column(self.source.left).unwrap();
            ui.label(format!(
                "Origem {column}{}:{column}{}",
                self.source.top, self.source.bottom
            ));
            let mut changed = false;
            ui.horizontal(|ui| {
                changed |= ui
                    .selectable_value(&mut self.fixed, false, "Delimitado")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.fixed, true, "Largura fixa")
                    .changed();
            });
            if self.fixed {
                ui.label("Separar após estas posições");
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.markers)
                            .hint_text("5 12")
                            .desired_width(200.),
                    )
                    .changed();
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (checked, label) in self.separators.iter_mut().zip([
                        "Tabulação",
                        "Ponto e vírgula",
                        "Vírgula",
                        "Espaço",
                    ]) {
                        changed |= ui.checkbox(checked, label).changed();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Outro separador");
                    changed |= ui
                        .add(TextEdit::singleline(&mut self.custom).desired_width(38.))
                        .changed();
                    ui.label("Qualificador");
                    egui::ComboBox::from_id_salt("qualificar_campos")
                        .selected_text(qualifier(self.quote))
                        .show_ui(ui, |ui| {
                            for quote in [Some('"'), Some('\''), None] {
                                changed |= ui
                                    .selectable_value(&mut self.quote, quote, qualifier(quote))
                                    .changed();
                            }
                        });
                });
                changed |= ui
                    .checkbox(&mut self.combine, "Agrupar separadores consecutivos")
                    .changed();
            }

            ui.add_space(6.);
            ui.label(RichText::new("Prévia").strong());
            let options = self.options();
            let preview = options.as_ref().map_err(Clone::clone).and_then(|split| {
                self.sample
                    .iter()
                    .map(|(row, text)| split.split(text).map(|fields| (*row, fields)))
                    .collect::<Result<Vec<_>, _>>()
            });
            let destination = super::go_to::cell(&self.destination, false);
            match &preview {
                Ok(rows) => preview_grid(ui, rows, destination.map(|(_, col)| col)),
                Err(error) => {
                    ui.colored_label(Color32::from_rgb(146, 44, 38), error);
                }
            }

            ui.add_space(7.);
            ui.horizontal(|ui| {
                ui.label("Destino");
                changed |= ui
                    .add(TextEdit::singleline(&mut self.destination).desired_width(77.))
                    .changed();
                ui.separator();
                ui.label("Formato");
                changed |= ui
                    .selectable_value(&mut self.as_text, true, "Texto")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.as_text, false, "Geral")
                    .on_hover_text("Reconhece números e datas no formato da planilha.")
                    .changed();
            });
            if changed {
                self.error = None;
            }
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(146, 44, 38), error);
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(preview.is_ok(), egui::Button::new("Converter"))
                    .clicked()
                {
                    match (options, super::go_to::cell(&self.destination, false)) {
                        (Ok(options), Some(destination)) => {
                            action = Some(SplitAction::Prepare(options, destination, self.as_text))
                        }
                        _ => {
                            self.error =
                                Some("Digite a primeira célula do destino, como C2.".into())
                        }
                    }
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(SplitAction::Close);
                }
            });
        });
        action.or_else(|| modal.should_close().then_some(SplitAction::Close))
    }
}

fn qualifier(quote: Option<char>) -> &'static str {
    match quote {
        Some('"') => "Aspas duplas",
        Some('\'') => "Aspas simples",
        _ => "Nenhum",
    }
}

fn preview_grid(ui: &mut egui::Ui, rows: &[(i32, Vec<String>)], start: Option<i32>) {
    const WIDTH: f32 = 120.;
    const HEIGHT: f32 = 25.;
    let columns = rows
        .iter()
        .map(|(_, fields)| fields.len())
        .max()
        .unwrap_or(0);
    egui::ScrollArea::horizontal()
        .max_width(536.)
        .show_viewport(ui, |ui, view| {
            let origin = ui.cursor().min;
            ui.set_min_size(egui::vec2(
                WIDTH * (columns + 1) as f32,
                HEIGHT * (rows.len() + 1) as f32,
            ));
            let first = (view.left() / WIDTH).max(0.) as usize;
            let last = ((view.right() / WIDTH).ceil() as usize).min(columns + 1);
            for column in first..last {
                let heading = if column == 0 {
                    "Linha".into()
                } else {
                    start
                        .and_then(|start| number_to_column(start + column as i32 - 1))
                        .unwrap_or_else(|| format!("Campo {column}"))
                };
                for index in 0..=rows.len() {
                    let text = match (index, column) {
                        (0, _) => heading.clone(),
                        (_, 0) => rows[index - 1].0.to_string(),
                        _ => rows[index - 1]
                            .1
                            .get(column - 1)
                            .cloned()
                            .unwrap_or_default(),
                    };
                    let rect = egui::Rect::from_min_size(
                        origin + egui::vec2(column as f32 * WIDTH, index as f32 * HEIGHT),
                        egui::vec2(WIDTH, HEIGHT),
                    );
                    let background = if index == 0 {
                        super::workspace_ui::HEADER
                    } else if index % 2 == 0 {
                        super::workspace_ui::TABLE_STRIPE
                    } else {
                        super::PAPER
                    };
                    ui.painter().rect_filled(rect, 0., background);
                    let font = if index == 0 {
                        super::grid_style::bold_font(12.)
                    } else {
                        egui::FontId::proportional(12.)
                    };
                    let mut job =
                        egui::text::LayoutJob::simple(text.clone(), font, super::INK, WIDTH - 12.);
                    job.wrap.max_rows = 1;
                    let galley = ui.painter().layout_job(job);
                    let point =
                        egui::pos2(rect.left() + 6., rect.center().y - galley.size().y / 2.);
                    ui.painter().galley(point, galley, super::INK);
                    if !text.is_empty() {
                        ui.interact(
                            rect,
                            ui.id().with(("previa", column, index)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(text);
                    }
                }
            }
        });
}
