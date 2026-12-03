use super::header_footer_ui;
use eframe::egui;
use rustcel::book::{
    HeaderFooterSettings, PageMargins, PageOrientation, PagePaper, PageSettings, PrintScale,
    PrintScaleMode,
};

const CENTIMETERS_PER_INCH: f64 = 2.54;
const MARGIN_LABELS: [&str; 6] = [
    "Superior",
    "Inferior",
    "Esquerda",
    "Direita",
    "Cabeçalho",
    "Rodapé",
];
const PAPER_SIZES: [(PagePaper, &str); 7] = [
    (PagePaper::PrinterDefault, "Padrão da impressora"),
    (PagePaper::Standard(9), "A4"),
    (PagePaper::Standard(8), "A3"),
    (PagePaper::Standard(11), "A5"),
    (PagePaper::Standard(1), "Carta"),
    (PagePaper::Standard(5), "Legal"),
    (PagePaper::Standard(3), "Tabloide"),
];

pub(super) struct Dialog {
    pub(super) sheet: u32,
    pub(super) settings: PageSettings,
    pub(super) error: Option<String>,
    margin_fields: [String; 6],
    percentage: String,
    pages_wide: String,
    pages_tall: String,
    tab: Tab,
    header_footer: Result<header_footer_ui::Editor, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Page,
    HeaderFooter,
}

pub(super) enum Action {
    Apply(PageSettings),
    Cancel,
}

impl Dialog {
    pub(super) fn new(
        sheet: u32,
        settings: PageSettings,
        header_footer: Result<HeaderFooterSettings, String>,
        tab: Tab,
    ) -> Self {
        Self {
            sheet,
            settings,
            error: None,
            margin_fields: margin_values(settings.margins).map(centimeters_label),
            percentage: settings.scale.percentage.to_string(),
            pages_wide: page_count_label(settings.scale.width),
            pages_tall: page_count_label(settings.scale.height),
            tab,
            header_footer: header_footer.map(header_footer_ui::Editor::new),
        }
    }

    pub(super) fn header_footer_settings(&self) -> Option<&HeaderFooterSettings> {
        self.header_footer
            .as_ref()
            .ok()
            .map(|editor| &editor.settings)
    }

    fn margins(&self) -> Result<PageMargins, String> {
        let mut values = margin_values(self.settings.margins);
        for (index, (original, field)) in values.iter_mut().zip(&self.margin_fields).enumerate() {
            if *field == centimeters_label(*original) {
                continue;
            }
            let cm = field.trim().replace(',', ".").parse::<f64>().ok();
            *original = cm
                .filter(|value| value.is_finite() && *value >= 0.)
                .ok_or_else(|| format!("Informe uma medida válida em {}.", MARGIN_LABELS[index]))?
                / CENTIMETERS_PER_INCH;
        }
        let [top, bottom, left, right, header, footer] = values;
        Ok(PageMargins {
            top,
            bottom,
            left,
            right,
            header,
            footer,
        })
    }

    fn scale(&self) -> Result<PrintScale, String> {
        let mut scale = self.settings.scale;
        match scale.mode {
            PrintScaleMode::Percentage => {
                scale.percentage = self
                    .percentage
                    .trim()
                    .parse()
                    .ok()
                    .filter(|value| PrintScale::valid_percentage(*value))
                    .ok_or("Informe uma escala de 10% a 400%.")?;
            }
            PrintScaleMode::FitPages => {
                scale.width = page_count(&self.pages_wide)
                    .ok_or("Informe a largura em páginas ou deixe em branco para automático.")?;
                scale.height = page_count(&self.pages_tall)
                    .ok_or("Informe a altura em páginas ou deixe em branco para automático.")?;
            }
        }
        Ok(scale)
    }

    fn show_scale(&mut self, ui: &mut egui::Ui) {
        ui.strong("Dimensionamento");
        ui.horizontal(|ui| {
            for (mode, label) in [
                (PrintScaleMode::Percentage, "Percentual"),
                (PrintScaleMode::FitPages, "Ajustar a páginas"),
            ] {
                if ui
                    .radio_value(&mut self.settings.scale.mode, mode, label)
                    .changed()
                {
                    self.error = None;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let fields = match self.settings.scale.mode {
                PrintScaleMode::Percentage => {
                    &mut [("Escala (%)", &mut self.percentage, "100")][..]
                }
                PrintScaleMode::FitPages => &mut [
                    ("Largura (páginas)", &mut self.pages_wide, "Automático"),
                    ("Altura (páginas)", &mut self.pages_tall, "Automático"),
                ][..],
            };
            for (label, value, placeholder) in fields {
                let caption = ui.label(*label);
                if ui
                    .add(
                        egui::TextEdit::singleline(*value)
                            .hint_text(*placeholder)
                            .desired_width(74.),
                    )
                    .labelled_by(caption.id)
                    .changed()
                {
                    self.error = None;
                }
            }
        });
        if self.settings.scale.mode == PrintScaleMode::FitPages {
            ui.label("Deixe o campo vazio para usar a quantidade de páginas necessária.");
        }
    }

    fn show_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Orientação");
            let label = match self.settings.orientation {
                PageOrientation::PrinterDefault => "Padrão da impressora",
                PageOrientation::Portrait => "Retrato",
                PageOrientation::Landscape => "Paisagem",
            };
            egui::ComboBox::from_id_salt("page_orientation")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for (orientation, label) in [
                        (PageOrientation::PrinterDefault, "Padrão da impressora"),
                        (PageOrientation::Portrait, "Retrato"),
                        (PageOrientation::Landscape, "Paisagem"),
                    ] {
                        ui.selectable_value(&mut self.settings.orientation, orientation, label);
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("Tamanho do papel");
            let label = PAPER_SIZES
                .iter()
                .find(|(paper, _)| *paper == self.settings.paper)
                .map_or_else(
                    || match self.settings.paper {
                        PagePaper::Standard(code) => format!("Papel do arquivo ({code})"),
                        _ => "Personalizado no arquivo".into(),
                    },
                    |(_, label)| (*label).to_owned(),
                );
            egui::ComboBox::from_id_salt("page_paper")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for (paper, label) in PAPER_SIZES {
                        ui.selectable_value(&mut self.settings.paper, paper, label);
                    }
                });
        });
        ui.separator();
        self.show_scale(ui);
        ui.separator();
        ui.strong("Margens em cm");
        egui::Grid::new("page_margins")
            .spacing(egui::vec2(11., 4.))
            .show(ui, |ui| {
                for (index, (label, field)) in MARGIN_LABELS
                    .iter()
                    .zip(&mut self.margin_fields)
                    .enumerate()
                {
                    let label = ui.label(*label);
                    let input = ui
                        .add(egui::TextEdit::singleline(field).desired_width(65.))
                        .labelled_by(label.id);
                    if input.changed() {
                        self.error = None;
                    }
                    if index % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        ui.separator();
        ui.strong("Centralizar na página");
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.settings.center_horizontally, "Horizontalmente");
            ui.checkbox(&mut self.settings.center_vertically, "Verticalmente");
        });
        ui.checkbox(
            &mut self.settings.print_grid_lines,
            "Imprimir linhas de grade",
        );
        ui.checkbox(
            &mut self.settings.print_headings,
            "Imprimir letras das colunas e números das linhas",
        );
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("page_setup")).show(ctx, |ui| {
            ui.set_width(if self.tab == Tab::Page { 410. } else { 500. });
            ui.heading("Configurar página");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Page, "Página");
                ui.selectable_value(&mut self.tab, Tab::HeaderFooter, "Cabeçalho e rodapé");
            });
            ui.separator();
            match self.tab {
                Tab::Page => self.show_page(ui),
                Tab::HeaderFooter => match &mut self.header_footer {
                    Ok(editor) => {
                        if editor.show(ui) {
                            self.error = None;
                        }
                    }
                    Err(error) => {
                        ui.label(error.as_str());
                    }
                },
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    match self.scale().and_then(|scale| {
                        self.margins().map(|margins| PageSettings {
                            scale,
                            margins,
                            ..self.settings
                        })
                    }) {
                        Ok(settings) => action = Some(Action::Apply(settings)),
                        Err(error) => self.error = Some(error),
                    }
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(Action::Cancel);
                }
            });
        });
        if modal.should_close() {
            Some(Action::Cancel)
        } else {
            action
        }
    }
}

fn page_count_label(value: u32) -> String {
    if value == 0 {
        String::new()
    } else {
        value.to_string()
    }
}

fn page_count(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() {
        Some(0)
    } else {
        text.parse().ok()
    }
}

fn margin_values(margins: PageMargins) -> [f64; 6] {
    [
        margins.top,
        margins.bottom,
        margins.left,
        margins.right,
        margins.header,
        margins.footer,
    ]
}

fn centimeters_label(inches: f64) -> String {
    format!("{:.3}", inches * CENTIMETERS_PER_INCH)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_accept_decimal_commas_and_preserve_untouched_precision() {
        let settings = PageSettings {
            margins: PageMargins {
                right: 0.511811024,
                ..PageMargins::default()
            },
            ..PageSettings::default()
        };
        let mut dialog = Dialog::new(0, settings, Ok(HeaderFooterSettings::default()), Tab::Page);
        assert_eq!(dialog.margins().unwrap(), settings.margins);
        dialog.margin_fields[0] = "1,27".into();
        assert_eq!(dialog.margins().unwrap().top, 0.5);
        dialog.margin_fields[0] = "NaN".into();
        assert!(dialog.margins().is_err());
        dialog.margin_fields[0] = "-0,01".into();
        assert!(dialog.margins().is_err());
    }

    #[test]
    fn print_scale_validates_only_the_active_mode_and_accepts_automatic_axes() {
        let mut dialog = Dialog::new(
            0,
            PageSettings::default(),
            Ok(HeaderFooterSettings::default()),
            Tab::Page,
        );
        dialog.percentage = "400".into();
        dialog.pages_wide = "-1".into();
        assert_eq!(dialog.scale().unwrap().percentage, 400);
        dialog.percentage = "401".into();
        assert!(dialog.scale().is_err());
        dialog.settings.scale.mode = PrintScaleMode::FitPages;
        assert!(dialog.scale().is_err());
        dialog.pages_wide = "2".into();
        dialog.pages_tall.clear();
        assert_eq!(
            dialog.scale().unwrap(),
            PrintScale {
                mode: PrintScaleMode::FitPages,
                width: 2,
                height: 0,
                ..PrintScale::default()
            }
        );
    }
}
