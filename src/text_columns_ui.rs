use eframe::egui::{self, Color32, RichText, TextEdit};
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::{GridRange, SplitColumnFormat, SplitDateOrder, TextSplit};

pub(super) enum SplitAction {
    Prepare(TextSplit, (i32, i32), Vec<SplitColumnFormat>),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Source,
    Separators,
    Formats,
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
    step: Step,
    active_field: usize,
    formats: Vec<SplitColumnFormat>,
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
            step: Step::Source,
            active_field: 0,
            formats: Vec::new(),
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
            let (step, title) = match self.step {
                Step::Source => (1, "Tipo dos dados"),
                Step::Separators => (2, "Separação dos campos"),
                Step::Formats => (3, "Formatos e destino"),
            };
            ui.heading("Texto para Colunas");
            let column = number_to_column(self.source.left).unwrap();
            ui.horizontal(|ui| {
                ui.label(format!("Etapa {step} de 3 · {title}"));
                ui.separator();
                ui.label(format!(
                    "Origem {column}{}:{column}{}",
                    self.source.top, self.source.bottom
                ));
            });
            let mut changed = false;
            if self.step == Step::Source {
                changed |= ui
                    .radio_value(&mut self.fixed, false, "Delimitado")
                    .changed();
                changed |= ui
                    .radio_value(&mut self.fixed, true, "Largura fixa")
                    .changed();
            } else if self.step == Step::Separators && self.fixed {
                ui.label("Separar após estas posições");
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.markers)
                            .hint_text("5 12")
                            .desired_width(200.),
                    )
                    .changed();
            } else if self.step == Step::Separators {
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
            if changed {
                self.formats.clear();
                self.active_field = 0;
            }

            ui.add_space(6.);
            ui.label(
                RichText::new(if self.step == Step::Formats {
                    "Prévia · Selecione um campo para definir o formato"
                } else {
                    "Prévia"
                })
                .strong(),
            );
            let options = self.options();
            let preview = if self.step == Step::Source {
                Ok(self
                    .sample
                    .iter()
                    .map(|(row, text)| (*row, vec![text.clone()]))
                    .collect())
            } else {
                options.as_ref().map_err(Clone::clone).and_then(|split| {
                    self.sample
                        .iter()
                        .map(|(row, text)| split.split(text).map(|fields| (*row, fields)))
                        .collect::<Result<Vec<_>, _>>()
                })
            };
            match &preview {
                Ok(rows) => {
                    if self.step == Step::Formats {
                        let width = rows
                            .iter()
                            .map(|(_, fields)| fields.len())
                            .max()
                            .unwrap_or(0);
                        self.formats
                            .resize(self.formats.len().max(width), SplitColumnFormat::General);
                        if let Some(field) =
                            preview_grid(ui, rows, Some((&self.formats, self.active_field)))
                        {
                            self.active_field = field;
                        }
                    } else {
                        preview_grid(ui, rows, None);
                    }
                }
                Err(error) => {
                    ui.colored_label(Color32::from_rgb(146, 44, 38), error);
                }
            }

            if self.step == Step::Formats {
                ui.add_space(7.);
                ui.horizontal(|ui| {
                    ui.label("Destino");
                    changed |= ui
                        .add(TextEdit::singleline(&mut self.destination).desired_width(77.))
                        .changed();
                    ui.separator();
                    ui.label("Campo");
                    let mut field = self.active_field + 1;
                    ui.add(egui::DragValue::new(&mut field).range(1..=16_384))
                        .on_hover_text("Informe a posição do campo, mesmo além da prévia.");
                    self.active_field = field - 1;
                    let mut format = self
                        .formats
                        .get(self.active_field)
                        .copied()
                        .unwrap_or_default();
                    ui.label("Formato");
                    egui::ComboBox::from_id_salt("formato_do_campo")
                        .selected_text(format.label())
                        .show_ui(ui, |ui| {
                            for option in [SplitColumnFormat::General, SplitColumnFormat::Text]
                                .into_iter()
                                .chain(SplitDateOrder::ALL.into_iter().map(SplitColumnFormat::Date))
                                .chain([SplitColumnFormat::Skip])
                            {
                                if ui
                                    .selectable_value(&mut format, option, option.label())
                                    .changed()
                                {
                                    self.formats.resize(
                                        self.formats.len().max(field),
                                        SplitColumnFormat::General,
                                    );
                                    self.formats[self.active_field] = format;
                                    changed = true;
                                }
                            }
                        });
                });
            }
            if changed {
                self.error = None;
            }
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(146, 44, 38), error);
            }
            ui.horizontal(|ui| {
                if ui.button("Cancelar").clicked() {
                    action = Some(SplitAction::Close);
                }
                if self.step != Step::Source && ui.button("Voltar").clicked() {
                    self.step = match self.step {
                        Step::Formats => Step::Separators,
                        _ => Step::Source,
                    };
                    self.error = None;
                    return;
                }
                if self.step != Step::Formats {
                    if ui
                        .add_enabled(preview.is_ok(), egui::Button::new("Avançar"))
                        .clicked()
                    {
                        self.step = if self.step == Step::Source {
                            Step::Separators
                        } else {
                            Step::Formats
                        };
                    }
                    return;
                }
                if ui
                    .add_enabled(preview.is_ok(), egui::Button::new("Concluir"))
                    .clicked()
                {
                    match (options, super::go_to::cell(&self.destination, false)) {
                        (Ok(options), Some(destination)) => {
                            action = Some(SplitAction::Prepare(
                                options,
                                destination,
                                self.formats.clone(),
                            ))
                        }
                        _ => {
                            self.error =
                                Some("Digite a primeira célula do destino, como C2.".into())
                        }
                    }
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

fn preview_grid(
    ui: &mut egui::Ui,
    rows: &[(i32, Vec<String>)],
    formats: Option<(&[SplitColumnFormat], usize)>,
) -> Option<usize> {
    const WIDTH: f32 = 120.;
    const HEIGHT: f32 = 25.;
    let columns = rows
        .iter()
        .map(|(_, fields)| fields.len())
        .max()
        .unwrap_or(0);
    let mut selected = None;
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
                } else if let Some((formats, _)) = formats {
                    format!("{} · {}", column, formats[column - 1].label())
                } else {
                    format!("Campo {column}")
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
                    let active =
                        column > 0 && formats.is_some_and(|(_, active)| active + 1 == column);
                    let background = if active {
                        Color32::from_rgb(218, 235, 226)
                    } else if index == 0 {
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
                    if column > 0 && formats.is_some() {
                        let response = ui.interact(
                            rect,
                            ui.id().with(("campo", column, index)),
                            egui::Sense::click(),
                        );
                        if response.clicked() {
                            selected = Some(column - 1);
                        }
                        response.on_hover_text(text);
                    } else if !text.is_empty() {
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
    selected
}
