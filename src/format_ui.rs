use eframe::egui::{self, Color32, RichText};
use ironcalc::base::{
    expressions::utils::number_to_column,
    types::{HorizontalAlignment, Style},
};
use rustcel::book::{FormatPatch, GridRange, NumberFormat, NumberPreset, TextOrientation};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ColorMode {
    #[default]
    Keep,
    Remove,
    Custom,
}

struct FormatColor {
    mode: ColorMode,
    value: Color32,
}

impl FormatColor {
    fn show(&mut self, ui: &mut egui::Ui, id: &str, none: &str) {
        egui::ComboBox::from_id_salt(id)
            .selected_text(match self.mode {
                ColorMode::Keep => "Manter",
                ColorMode::Remove => none,
                ColorMode::Custom => "Cor personalizada",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.mode, ColorMode::Keep, "Manter");
                ui.selectable_value(&mut self.mode, ColorMode::Remove, none);
                ui.selectable_value(&mut self.mode, ColorMode::Custom, "Cor personalizada");
            });
        if self.mode == ColorMode::Custom {
            let mut rgb = [self.value.r(), self.value.g(), self.value.b()];
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                self.value = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            }
        }
    }

    fn to_patch(&self) -> Option<String> {
        match self.mode {
            ColorMode::Keep => None,
            ColorMode::Remove => Some(String::new()),
            ColorMode::Custom => Some(format!(
                "#{:02X}{:02X}{:02X}",
                self.value.r(),
                self.value.g(),
                self.value.b()
            )),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrientationMode {
    Keep,
    Angle,
    Stacked,
}

pub(crate) struct FormatDialog {
    pub range: GridRange,
    current_format: String,
    preset: Option<NumberPreset>,
    decimals: u8,
    grouping: bool,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    alignment: Option<HorizontalAlignment>,
    orientation: OrientationMode,
    current_orientation: TextOrientation,
    angle: i16,
    fill: FormatColor,
    text: FormatColor,
}

pub(crate) enum FormatAction {
    Apply(FormatPatch),
    Cancel,
}

impl FormatDialog {
    pub(crate) fn new(range: GridRange, current: Style, fill: Color32, text: Color32) -> Self {
        let current_orientation = TextOrientation::from_xlsx(
            current
                .alignment
                .as_ref()
                .map_or(0, |style| style.text_rotation),
        );
        let angle = match current_orientation {
            TextOrientation::Degrees(degrees) => degrees,
            TextOrientation::Stacked => 0,
        };
        Self {
            range,
            current_format: current.num_fmt,
            preset: None,
            decimals: 2,
            grouping: false,
            bold: None,
            italic: None,
            underline: None,
            alignment: None,
            orientation: OrientationMode::Keep,
            current_orientation,
            angle,
            fill: FormatColor {
                mode: ColorMode::Keep,
                value: fill,
            },
            text: FormatColor {
                mode: ColorMode::Keep,
                value: text,
            },
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<FormatAction> {
        let modal = egui::Modal::new(egui::Id::new("format_cells")).show(ctx, |ui| {
            ui.set_min_width(350.);
            let range = self.range;
            let first = format!(
                "{}{row}",
                number_to_column(range.left).unwrap(),
                row = range.top
            );
            let last = format!(
                "{}{row}",
                number_to_column(range.right).unwrap(),
                row = range.bottom
            );
            let address = if first == last {
                first
            } else {
                format!("{first}:{last}")
            };
            ui.heading(format!("Formatar {address}"));
            ui.label(format!("Formato da célula ativa · {}", self.current_format));
            ui.add_space(6.);
            egui::Grid::new("cell_format_fields")
                .num_columns(2)
                .spacing([16., 9.])
                .show(ui, |ui| {
                    ui.label("Formato numérico");
                    egui::ComboBox::from_id_salt("number_preset")
                        .selected_text(self.preset.map_or("Manter", preset_name))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.preset, None, "Manter");
                            use NumberPreset::*;
                            for preset in [
                                General, Number, Currency, Percentage, Date, DateTime, Time, Text,
                            ] {
                                ui.selectable_value(
                                    &mut self.preset,
                                    Some(preset),
                                    preset_name(preset),
                                );
                            }
                        });
                    ui.end_row();
                    if matches!(
                        self.preset,
                        Some(
                            NumberPreset::Number
                                | NumberPreset::Currency
                                | NumberPreset::Percentage
                        )
                    ) {
                        ui.label("Casas decimais");
                        ui.add(egui::DragValue::new(&mut self.decimals).range(0..=10));
                        ui.end_row();
                        if self.preset == Some(NumberPreset::Number) {
                            ui.label("Milhares");
                            ui.checkbox(&mut self.grouping, "Usar separador");
                            ui.end_row();
                        }
                    }
                    ui.label("Negrito");
                    toggle(ui, "bold", &mut self.bold);
                    ui.end_row();
                    ui.label("Itálico");
                    toggle(ui, "italic", &mut self.italic);
                    ui.end_row();
                    ui.label("Sublinhado");
                    toggle(ui, "underline", &mut self.underline);
                    ui.end_row();
                    ui.label("Alinhamento");
                    egui::ComboBox::from_id_salt("cell_alignment")
                        .selected_text(self.alignment.as_ref().map_or("Manter", alignment_name))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.alignment, None, "Manter");
                            use HorizontalAlignment::*;
                            for option in [General, Left, Center, Right] {
                                let label = alignment_name(&option);
                                ui.selectable_value(&mut self.alignment, Some(option), label);
                            }
                        });
                    ui.end_row();
                    ui.label("Orientação");
                    ui.horizontal(|ui| {
                        let keep = match self.current_orientation {
                            TextOrientation::Degrees(degrees) => format!("Manter ({degrees}°)"),
                            TextOrientation::Stacked => "Manter (vertical)".to_owned(),
                        };
                        egui::ComboBox::from_id_salt("cell_orientation")
                            .selected_text(match self.orientation {
                                OrientationMode::Keep => keep.as_str(),
                                OrientationMode::Angle => "Ângulo",
                                OrientationMode::Stacked => "Texto vertical",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.orientation,
                                    OrientationMode::Keep,
                                    &keep,
                                );
                                ui.selectable_value(
                                    &mut self.orientation,
                                    OrientationMode::Angle,
                                    "Ângulo",
                                );
                                ui.selectable_value(
                                    &mut self.orientation,
                                    OrientationMode::Stacked,
                                    "Texto vertical",
                                );
                            });
                        if self.orientation == OrientationMode::Angle {
                            ui.add(
                                egui::DragValue::new(&mut self.angle)
                                    .range(-90..=90)
                                    .suffix("°"),
                            )
                            .on_hover_text("Valores positivos inclinam o texto para cima");
                        }
                    });
                    ui.end_row();
                    ui.label("Preenchimento");
                    ui.horizontal(|ui| self.fill.show(ui, "cell_fill", "Sem preenchimento"));
                    ui.end_row();
                    ui.label("Cor do texto");
                    ui.horizontal(|ui| self.text.show(ui, "cell_text", "Automática"));
                    ui.end_row();
                });
            ui.add_space(6.);
            ui.separator();
            ui.horizontal(|ui| {
                let patch = FormatPatch {
                    number: self.preset.map(|preset| NumberFormat {
                        preset,
                        decimals: self.decimals,
                        grouping: self.grouping,
                    }),
                    bold: self.bold,
                    italic: self.italic,
                    underline: self.underline,
                    alignment: self.alignment.clone(),
                    orientation: match self.orientation {
                        OrientationMode::Keep => None,
                        OrientationMode::Angle => Some(TextOrientation::Degrees(self.angle)),
                        OrientationMode::Stacked => Some(TextOrientation::Stacked),
                    },
                    fill: self.fill.to_patch(),
                    text_color: self.text.to_patch(),
                    ..Default::default()
                };
                if ui
                    .add_enabled(
                        !patch.is_empty(),
                        egui::Button::new(RichText::new("Aplicar").strong()),
                    )
                    .clicked()
                {
                    Some(FormatAction::Apply(patch))
                } else if ui.button("Cancelar").clicked() {
                    Some(FormatAction::Cancel)
                } else {
                    None
                }
            })
            .inner
        });
        let closed = modal.should_close();
        modal
            .inner
            .or_else(|| closed.then_some(FormatAction::Cancel))
    }
}

fn toggle(ui: &mut egui::Ui, id: &str, value: &mut Option<bool>) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(match value {
            Some(true) => "Ativar",
            Some(false) => "Desativar",
            None => "Manter",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "Manter");
            ui.selectable_value(value, Some(true), "Ativar");
            ui.selectable_value(value, Some(false), "Desativar");
        });
}

pub(crate) fn preset_name(preset: NumberPreset) -> &'static str {
    match preset {
        NumberPreset::General => "Geral",
        NumberPreset::Number => "Número",
        NumberPreset::Currency => "Moeda (R$)",
        NumberPreset::Percentage => "Porcentagem",
        NumberPreset::Date => "Data",
        NumberPreset::DateTime => "Data e hora",
        NumberPreset::Time => "Hora",
        NumberPreset::Text => "Texto",
    }
}

fn alignment_name(alignment: &HorizontalAlignment) -> &'static str {
    match alignment {
        HorizontalAlignment::Left => "Esquerda",
        HorizontalAlignment::Center => "Centro",
        HorizontalAlignment::Right => "Direita",
        _ => "Geral",
    }
}
