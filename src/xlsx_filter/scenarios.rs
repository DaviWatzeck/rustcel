use super::{GridRange, Result, attr, coordinate};
use ironcalc::{export::escape_xml, import::decode_xlsx_escapes};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::fmt::Write;

pub(crate) const MAX_INPUTS: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum ScenarioValue {
    Blank,
    Number(f64),
    Boolean(bool),
    Text(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_worksheet_scenario_elements_and_round_trips_excel_attributes() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><scenarios current="1" show="0" sqref="B4 D4:E4"><scenario name="Melhor &amp; cedo" count="2" locked="1" user="Equipe" comment="Dia 1_x000A_Dia 2"><inputCells r="B2" val="151.5" numFmtId="37"/><inputCells r="B3" val="11" undone="1"/></scenario><scenario name="Pior" hidden="1"><inputCells r="B2" val="9" deleted="1"/></scenario></scenarios></worksheet>"#;
        let set = ScenarioSet::read(xml).unwrap().unwrap();
        assert_eq!(set.current, Some(1));
        assert_eq!(set.shown, Some(0));
        assert_eq!(set.results.len(), 2);
        assert_eq!(set.entries[0].comment, "Dia 1\nDia 2");
        assert_eq!(set.entries[0].inputs[0].number_format, Some(37));
        assert!(set.entries[0].inputs[1].undone && set.entries[1].inputs[0].deleted);
        assert_eq!(
            ScenarioSet::read(&format!("<worksheet>{}</worksheet>", set.render())).unwrap(),
            Some(set)
        );
    }
}

impl ScenarioValue {
    fn read(text: String) -> Self {
        match text.as_str() {
            "" => Self::Blank,
            "TRUE" => Self::Boolean(true),
            "FALSE" => Self::Boolean(false),
            text if text.starts_with('\'') => Self::Text(text[1..].to_owned()),
            _ => match text.parse::<f64>() {
                Ok(value) if value.is_finite() => Self::Number(value),
                _ => Self::Text(text),
            },
        }
    }

    pub(crate) fn encoded(&self) -> String {
        match self {
            Self::Blank => String::new(),
            Self::Number(value) => value.to_string(),
            Self::Boolean(value) => String::from(if *value { "TRUE" } else { "FALSE" }),
            Self::Text(text) if Self::read(text.clone()) != *self || text.starts_with('=') => {
                format!("'{text}")
            }
            Self::Text(text) => text.clone(),
        }
    }

    pub fn from_entry(text: &str) -> Self {
        let value = text.trim();
        if let Some(literal) = text.strip_prefix('\'') {
            return Self::Text(literal.into());
        }
        if value.is_empty() {
            return Self::Blank;
        }
        match value.to_uppercase().as_str() {
            "TRUE" | "VERDADEIRO" => Self::Boolean(true),
            "FALSE" | "FALSO" => Self::Boolean(false),
            _ => match crate::book::GoalSeekRequest::parse_target(value) {
                Ok(number) => Self::Number(number),
                Err(_) => Self::Text(text.into()),
            },
        }
    }

    pub fn entry_text(&self) -> String {
        match self {
            Self::Blank => String::new(),
            Self::Number(value) => value.to_string().replace('.', ","),
            Self::Boolean(value) => String::from(if *value { "VERDADEIRO" } else { "FALSO" }),
            Self::Text(text) if Self::from_entry(text) != *self => format!("'{text}"),
            Self::Text(text) => text.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioInput {
    pub cell: (i32, i32),
    pub value: ScenarioValue,
    pub(crate) number_format: Option<u32>,
    pub(crate) deleted: bool,
    pub(crate) undone: bool,
}

impl ScenarioInput {
    pub fn new(cell: (i32, i32), value: ScenarioValue) -> Self {
        Self {
            cell,
            value,
            number_format: None,
            deleted: false,
            undone: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    pub name: String,
    pub comment: String,
    pub inputs: Vec<ScenarioInput>,
    pub locked: bool,
    pub hidden: bool,
    pub(crate) user: Option<String>,
}

impl Scenario {
    pub fn new(name: String, inputs: Vec<ScenarioInput>) -> Self {
        Self {
            name,
            inputs,
            comment: String::new(),
            locked: true,
            hidden: false,
            user: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScenarioSet {
    pub(crate) entries: Vec<Scenario>,
    pub(crate) current: Option<usize>,
    pub(crate) shown: Option<usize>,
    pub(crate) results: Vec<GridRange>,
}

pub(crate) fn address((row, column): (i32, i32)) -> String {
    let column = ironcalc::base::expressions::utils::number_to_column(column)
        .expect("valid scenario column");
    format!("{column}{row}")
}

fn read_text(tag: &BytesStart<'_>, key: &str) -> Result<Option<String>> {
    Ok(attr(tag, key)?.map(|value| decode_xlsx_escapes(&value)))
}

fn flag(tag: &BytesStart<'_>, key: &str) -> Result<bool> {
    Ok(attr(tag, key)?.is_some_and(|text| matches!(text.as_str(), "1" | "true")))
}

fn index(tag: &BytesStart<'_>, key: &str) -> Result<Option<usize>> {
    attr(tag, key)?
        .map(|text| {
            text.parse()
                .map_err(|_| "Índice de cenário inválido.".into())
        })
        .transpose()
}

fn xml_text(value: &str) -> String {
    escape_xml(value).replace('\t', "&#x9;")
}

impl ScenarioSet {
    pub(crate) fn read(xml: &str) -> Result<Option<Self>> {
        if !xml.contains("scenarios") {
            return Ok(None);
        }
        let mut reader = Reader::from_str(xml);
        reader.config_mut().expand_empty_elements = true;
        let mut depth = 0usize;
        let mut set = None::<Self>;
        let mut entry = None::<Scenario>;
        let mut cells = std::collections::HashSet::new();
        loop {
            match reader.read_event().map_err(|error| error.to_string())? {
                Event::Start(tag) => {
                    match (depth, tag.local_name().as_ref()) {
                        (1, b"scenarios") => {
                            let results = attr(&tag, "sqref")?.unwrap_or_default();
                            let mut ranges = Vec::new();
                            for reference in results.split_whitespace() {
                                let range =
                                    crate::book::AdvancedFilterOptions::parse_range(reference)
                                        .ok_or("Referência de resultado de cenário inválida.")?;
                                ranges.push(range);
                            }
                            set = Some(Self {
                                current: index(&tag, "current")?,
                                shown: index(&tag, "show")?,
                                results: ranges,
                                ..Self::default()
                            });
                        }
                        (2, b"scenario") if set.is_some() => {
                            cells.clear();
                            entry = Some(Scenario {
                                name: read_text(&tag, "name")?.ok_or("Cenário sem nome.")?,
                                comment: read_text(&tag, "comment")?.unwrap_or_default(),
                                inputs: Vec::new(),
                                locked: flag(&tag, "locked")?,
                                hidden: flag(&tag, "hidden")?,
                                user: read_text(&tag, "user")?,
                            });
                        }
                        (3, b"inputCells") if let Some(scenario) = &mut entry => {
                            let cell = attr(&tag, "r")?
                                .and_then(|text| coordinate(&text))
                                .ok_or("Endereço de entrada de cenário inválido.")?;
                            if !cells.insert(cell) || scenario.inputs.len() == MAX_INPUTS {
                                return Err("O cenário contém entradas repetidas ou acima do limite de 32 células.".into());
                            }
                            let value =
                                ScenarioValue::read(read_text(&tag, "val")?.unwrap_or_default());
                            let number_format = attr(&tag, "numFmtId")?
                                .map(|text| {
                                    text.parse()
                                        .map_err(|_| "Formato de entrada de cenário inválido.")
                                })
                                .transpose()?;
                            scenario.inputs.push(ScenarioInput {
                                cell,
                                value,
                                number_format,
                                deleted: flag(&tag, "deleted")?,
                                undone: flag(&tag, "undone")?,
                            });
                        }
                        _ if set.is_some() => {
                            return Err(
                                "O formato contém elementos de cenário desconhecidos.".into()
                            );
                        }
                        _ => {}
                    }
                    depth += 1;
                }
                Event::End(tag) => {
                    depth = depth.saturating_sub(1);
                    match (depth, tag.local_name().as_ref()) {
                        (2, b"scenario") if let Some(scenario) = entry.take() => {
                            if scenario.inputs.is_empty() {
                                return Err(
                                    "O cenário importado está sem células de entrada.".into()
                                );
                            }
                            set.as_mut()
                                .expect("scenario container")
                                .entries
                                .push(scenario);
                        }
                        (1, b"scenarios") if let Some(mut set) = set => {
                            set.current = set.current.filter(|&index| index < set.entries.len());
                            set.shown = set.shown.filter(|&index| index < set.entries.len());
                            return Ok(Some(set));
                        }
                        _ => {}
                    }
                }
                Event::Eof => return Ok(None),
                _ => {}
            }
        }
    }

    pub(crate) fn render(&self) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let mut xml = String::from("<scenarios");
        if let Some(current) = self.current {
            write!(xml, r#" current="{current}""#).unwrap();
        }
        if let Some(shown) = self.shown {
            write!(xml, r#" show="{shown}""#).unwrap();
        }
        if !self.results.is_empty() {
            let ranges = self
                .results
                .iter()
                .map(|range| {
                    let first = address((range.top, range.left));
                    if range.top == range.bottom && range.left == range.right {
                        first
                    } else {
                        format!("{first}:{}", address((range.bottom, range.right)))
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            write!(xml, r#" sqref="{ranges}""#).unwrap();
        }
        xml.push('>');
        for item in &self.entries {
            write!(
                xml,
                r#"<scenario name="{}" count="{}""#,
                xml_text(&item.name),
                item.inputs.len()
            )
            .unwrap();
            if item.locked {
                xml.push_str(r#" locked="1""#);
            }
            if item.hidden {
                xml.push_str(r#" hidden="1""#);
            }
            if !item.comment.is_empty() {
                write!(xml, r#" comment="{}""#, xml_text(&item.comment)).unwrap();
            }
            if let Some(user) = &item.user {
                write!(xml, r#" user="{}""#, xml_text(user)).unwrap();
            }
            xml.push('>');
            for input in &item.inputs {
                write!(
                    xml,
                    r#"<inputCells r="{}" val="{}""#,
                    address(input.cell),
                    xml_text(&input.value.encoded())
                )
                .unwrap();
                if let Some(format) = input.number_format {
                    write!(xml, r#" numFmtId="{format}""#).unwrap();
                }
                if input.deleted {
                    xml.push_str(r#" deleted="1""#);
                }
                if input.undone {
                    xml.push_str(r#" undone="1""#);
                }
                xml.push_str("/>");
            }
            xml.push_str("</scenario>");
        }
        xml.push_str("</scenarios>");
        xml
    }
}
