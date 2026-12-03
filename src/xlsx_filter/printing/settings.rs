use super::{HeaderFooterSettings, Reader, Result, header_footer};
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrintPageOrder {
    #[default]
    DownThenOver,
    OverThenDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrintCellErrors {
    #[default]
    Displayed,
    Blank,
    Dash,
    NotAvailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrintScaleMode {
    #[default]
    Percentage,
    FitPages,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintScale {
    pub mode: PrintScaleMode,
    pub percentage: u16,
    /// Zero leaves the page count unconstrained on this axis.
    pub width: u32,
    /// Zero leaves the page count unconstrained on this axis.
    pub height: u32,
}

impl Default for PrintScale {
    fn default() -> Self {
        Self {
            mode: PrintScaleMode::Percentage,
            percentage: 100,
            width: 1,
            height: 1,
        }
    }
}

impl PrintScale {
    pub fn valid_percentage(value: u16) -> bool {
        (10..=400).contains(&value)
    }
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
    pub scale: PrintScale,
    pub margins: PageMargins,
    pub center_horizontally: bool,
    pub center_vertically: bool,
    pub print_grid_lines: bool,
    pub print_headings: bool,
    pub first_page_number: Option<i32>,
    pub page_order: PrintPageOrder,
    pub cell_errors: PrintCellErrors,
    pub black_and_white: bool,
    pub draft: bool,
}

type Attributes = BTreeMap<String, String>;

#[derive(Clone, Default)]
pub(crate) struct PrintElements {
    setup_properties: Attributes,
    options: Attributes,
    margins: Attributes,
    setup: Attributes,
    header_footer: String,
}

impl PrintElements {
    pub fn is_empty(&self) -> bool {
        self.setup_properties.is_empty()
            && self.options.is_empty()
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
            "pageSetUpPr" => &mut self.setup_properties,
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

    pub fn fits_to_pages(&self) -> bool {
        matches!(
            self.setup_properties.get("fitToPage").map(String::as_str),
            Some("1" | "true")
        )
    }

    fn scale(&self) -> PrintScale {
        let default = PrintScale::default();
        let page_count = |name: &str, fallback| {
            self.setup
                .get(name)
                .and_then(|value| value.parse().ok())
                .unwrap_or(fallback)
        };
        PrintScale {
            mode: if self.fits_to_pages() {
                PrintScaleMode::FitPages
            } else {
                PrintScaleMode::Percentage
            },
            percentage: self
                .setup
                .get("scale")
                .and_then(|value| value.parse().ok())
                .filter(|value| PrintScale::valid_percentage(*value))
                .unwrap_or(default.percentage),
            width: page_count("fitToWidth", default.width),
            height: page_count("fitToHeight", default.height),
        }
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
        let option = |name: &str| boolean_attribute(&self.options, name);
        let first_page_number = self
            .setup
            .get("firstPageNumber")
            .filter(|_| boolean_attribute(&self.setup, "useFirstPageNumber"))
            .and_then(|value| value.parse::<u32>().ok())
            .map(|number| number as i32);
        PageSettings {
            orientation,
            paper,
            scale: self.scale(),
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
            first_page_number,
            page_order: match self.setup.get("pageOrder").map(String::as_str) {
                Some("overThenDown") => PrintPageOrder::OverThenDown,
                _ => PrintPageOrder::DownThenOver,
            },
            cell_errors: match self.setup.get("errors").map(String::as_str) {
                Some("blank") => PrintCellErrors::Blank,
                Some("dash") => PrintCellErrors::Dash,
                Some("NA") => PrintCellErrors::NotAvailable,
                _ => PrintCellErrors::Displayed,
            },
            black_and_white: boolean_attribute(&self.setup, "blackAndWhite"),
            draft: boolean_attribute(&self.setup, "draft"),
        }
    }

    pub fn header_footer_settings(&self) -> Result<HeaderFooterSettings> {
        header_footer::settings(&self.header_footer)
    }

    pub fn with_settings(
        &self,
        settings: PageSettings,
        header_footer: Option<&HeaderFooterSettings>,
    ) -> Result<Option<Self>> {
        let before = self.settings();
        let new_header_footer = header_footer
            .map(|settings| header_footer::replace(&self.header_footer, settings))
            .transpose()?
            .flatten();
        if before == settings && new_header_footer.is_none() {
            return Ok(None);
        }
        let mut next = self.clone();
        if let Some(xml) = new_header_footer {
            next.header_footer = xml;
        }
        next.set_scale(before.scale, settings.scale)?;
        next.set_output_options(before, settings);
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

    fn set_output_options(&mut self, before: PageSettings, next: PageSettings) {
        if before.first_page_number != next.first_page_number {
            if let Some(number) = next.first_page_number {
                // Excel stores signed page numbers as unsigned 32-bit values in XLSX.
                self.setup
                    .insert("firstPageNumber".into(), (number as u32).to_string());
                self.setup.insert("useFirstPageNumber".into(), "1".into());
            } else {
                self.setup.remove("useFirstPageNumber");
            }
        }
        if before.page_order != next.page_order {
            let order = match next.page_order {
                PrintPageOrder::DownThenOver => None,
                PrintPageOrder::OverThenDown => Some("overThenDown"),
            };
            set_attribute(&mut self.setup, "pageOrder", order);
        }
        if before.cell_errors != next.cell_errors {
            let value = match next.cell_errors {
                PrintCellErrors::Displayed => None,
                PrintCellErrors::Blank => Some("blank"),
                PrintCellErrors::Dash => Some("dash"),
                PrintCellErrors::NotAvailable => Some("NA"),
            };
            set_attribute(&mut self.setup, "errors", value);
        }
        for (name, original, value) in [
            (
                "blackAndWhite",
                before.black_and_white,
                next.black_and_white,
            ),
            ("draft", before.draft, next.draft),
        ] {
            if original != value {
                set_attribute(&mut self.setup, name, value.then_some("1"));
            }
        }
    }

    fn set_scale(&mut self, before: PrintScale, next: PrintScale) -> Result<()> {
        if !PrintScale::valid_percentage(next.percentage) {
            return Err("Informe uma escala de 10% a 400%.".into());
        }
        if before.mode != next.mode {
            if next.mode == PrintScaleMode::FitPages {
                self.setup_properties.insert("fitToPage".into(), "1".into());
            } else {
                self.setup_properties.remove("fitToPage");
            }
        }
        if before.percentage != next.percentage {
            self.setup
                .insert("scale".into(), next.percentage.to_string());
        }
        for (name, original, count) in [
            ("fitToWidth", before.width, next.width),
            ("fitToHeight", before.height, next.height),
        ] {
            if original != count {
                self.setup.insert(name.into(), count.to_string());
            }
        }
        Ok(())
    }

    pub fn render_sheet_properties(&self) -> String {
        let mut xml = String::new();
        write_element(&mut xml, "pageSetUpPr", &self.setup_properties);
        xml
    }

    pub fn render(&self) -> String {
        let mut xml = String::new();
        for (name, attributes) in [
            ("printOptions", &self.options),
            ("pageMargins", &self.margins),
            ("pageSetup", &self.setup),
        ] {
            write_element(&mut xml, name, attributes);
        }
        xml.push_str(&self.header_footer);
        xml
    }
}

fn boolean_attribute(attributes: &Attributes, name: &str) -> bool {
    matches!(attributes.get(name).map(String::as_str), Some("1" | "true"))
}

fn set_attribute(attributes: &mut Attributes, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        attributes.insert(name.into(), value.into());
    } else {
        attributes.remove(name);
    }
}

fn write_element(xml: &mut String, name: &str, attributes: &Attributes) {
    if attributes.is_empty() {
        return;
    }
    write!(xml, "<{name}").unwrap();
    for (key, value) in attributes {
        write!(xml, " {key}=\"{}\"", escape(value)).unwrap();
    }
    xml.push_str("/>");
}
