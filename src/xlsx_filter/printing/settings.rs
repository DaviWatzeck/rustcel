use super::{Reader, Result};
use quick_xml::{XmlVersion, escape::escape, events::Event};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageOrientation {
    #[default]
    PrinterDefault,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PagePaper {
    #[default]
    PrinterDefault,
    Standard(u32),
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMargins {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub header: f64,
    pub footer: f64,
}

impl Default for PageMargins {
    fn default() -> Self {
        Self {
            left: 0.7,
            right: 0.7,
            top: 0.75,
            bottom: 0.75,
            header: 0.3,
            footer: 0.3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageSettings {
    pub orientation: PageOrientation,
    pub paper: PagePaper,
    pub margins: PageMargins,
    pub center_horizontally: bool,
    pub center_vertically: bool,
    pub print_grid_lines: bool,
    pub print_headings: bool,
}

type Attributes = BTreeMap<String, String>;

#[derive(Clone, Default)]
pub(crate) struct PrintElements {
    options: Attributes,
    margins: Attributes,
    setup: Attributes,
    header_footer: String,
}

impl PrintElements {
    pub fn is_empty(&self) -> bool {
        self.options.is_empty()
            && self.margins.is_empty()
            && self.setup.is_empty()
            && self.header_footer.is_empty()
    }

    pub fn read(&mut self, name: &str, element: String) -> Result<()> {
        if name == "headerFooter" {
            self.header_footer = element;
            return Ok(());
        }
        let attributes = match name {
            "printOptions" => &mut self.options,
            "pageMargins" => &mut self.margins,
            "pageSetup" => &mut self.setup,
            _ => return Err("Elemento de impressão desconhecido.".into()),
        };
        let mut reader = Reader::from_str(&element);
        let (Event::Start(tag) | Event::Empty(tag)) =
            reader.read_event().map_err(|error| error.to_string())?
        else {
            return Err("Elemento de impressão inválido.".into());
        };
        for attribute in tag.attributes() {
            let attribute = attribute.map_err(|error| error.to_string())?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|error| error.to_string())?;
            attributes.insert(attribute.key.as_ref().to_owned(), value.into_owned());
        }
        Ok(())
    }

    pub fn settings(&self) -> PageSettings {
        let orientation = match self.setup.get("orientation").map(String::as_str) {
            Some("portrait") => PageOrientation::Portrait,
            Some("landscape") => PageOrientation::Landscape,
            _ => PageOrientation::PrinterDefault,
        };
        let paper =
            if self.setup.contains_key("paperHeight") || self.setup.contains_key("paperWidth") {
                PagePaper::Custom
            } else {
                self.setup
                    .get("paperSize")
                    .and_then(|value| value.parse().ok())
                    .map_or(PagePaper::PrinterDefault, PagePaper::Standard)
            };
        let margin = |name: &str, default| {
            self.margins
                .get(name)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.)
                .unwrap_or(default)
        };
        let defaults = PageMargins::default();
        let option = |name: &str| {
            matches!(
                self.options.get(name).map(String::as_str),
                Some("1" | "true")
            )
        };
        PageSettings {
            orientation,
            paper,
            margins: PageMargins {
                left: margin("left", defaults.left),
                right: margin("right", defaults.right),
                top: margin("top", defaults.top),
                bottom: margin("bottom", defaults.bottom),
                header: margin("header", defaults.header),
                footer: margin("footer", defaults.footer),
            },
            center_horizontally: option("horizontalCentered"),
            center_vertically: option("verticalCentered"),
            print_grid_lines: option("gridLines"),
            print_headings: option("headings"),
        }
    }

    pub fn with_settings(&self, settings: PageSettings) -> Result<Option<Self>> {
        let before = self.settings();
        if before == settings {
            return Ok(None);
        }
        let mut next = self.clone();
        if before.orientation != settings.orientation {
            let orientation = match settings.orientation {
                PageOrientation::PrinterDefault => "default",
                PageOrientation::Portrait => "portrait",
                PageOrientation::Landscape => "landscape",
            };
            next.setup.insert("orientation".into(), orientation.into());
        }
        if before.paper != settings.paper {
            match settings.paper {
                PagePaper::Custom => return Err("Escolha um tamanho de papel disponível.".into()),
                PagePaper::PrinterDefault => {
                    next.setup.remove("paperSize");
                }
                PagePaper::Standard(code) => {
                    next.setup.insert("paperSize".into(), code.to_string());
                }
            }
            for name in ["paperHeight", "paperWidth", "paperUnits"] {
                next.setup.remove(name);
            }
        }
        if before.margins != settings.margins {
            let margins = settings.margins;
            for (name, value) in [
                ("left", margins.left),
                ("right", margins.right),
                ("top", margins.top),
                ("bottom", margins.bottom),
                ("header", margins.header),
                ("footer", margins.footer),
            ] {
                if !value.is_finite() || value < 0. {
                    return Err(
                        "Informe margens com valores finitos maiores ou iguais a zero.".into(),
                    );
                }
                next.margins.insert(name.into(), value.to_string());
            }
        }
        for (name, previous, value) in [
            (
                "horizontalCentered",
                before.center_horizontally,
                settings.center_horizontally,
            ),
            (
                "verticalCentered",
                before.center_vertically,
                settings.center_vertically,
            ),
            (
                "gridLines",
                before.print_grid_lines,
                settings.print_grid_lines,
            ),
            ("headings", before.print_headings, settings.print_headings),
        ] {
            if previous != value {
                next.options
                    .insert(name.into(), if value { "1" } else { "0" }.into());
            }
        }
        if before.print_grid_lines != settings.print_grid_lines {
            next.options.insert("gridLinesSet".into(), "1".into());
        }
        Ok(Some(next))
    }

    pub fn render(&self) -> String {
        let mut xml = String::new();
        for (name, attributes) in [
            ("printOptions", &self.options),
            ("pageMargins", &self.margins),
            ("pageSetup", &self.setup),
        ] {
            if attributes.is_empty() {
                continue;
            }
            write!(xml, "<{name}").unwrap();
            for (key, value) in attributes {
                write!(xml, " {key}=\"{}\"", escape(value)).unwrap();
            }
            xml.push_str("/>");
        }
        xml.push_str(&self.header_footer);
        xml
    }
}
