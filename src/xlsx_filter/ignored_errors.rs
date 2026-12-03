use super::{GridRange, Result, attr, coordinate, number_to_column};
use crate::formula_rows::GridTransform;
use quick_xml::{Reader, events::Event};
use std::fmt::Write;

const EVALUATION: &str = "evalError";
const RULES: [&str; 9] = [
    EVALUATION,
    "twoDigitTextYear",
    "numberStoredAsText",
    "formula",
    "formulaRange",
    "unlockedFormula",
    "emptyCellReference",
    "listDataValidation",
    "calculatedColumn",
];

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct IgnoredErrors(Vec<Rule>);

#[derive(Clone, PartialEq, Eq)]
struct Rule {
    areas: Vec<GridRange>,
    flags: Vec<&'static str>,
}

impl IgnoredErrors {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn ignores_evaluation(&self, row: i32, column: i32) -> bool {
        self.0.iter().any(|rule| {
            rule.flags.contains(&EVALUATION)
                && rule.areas.iter().any(|area| area.contains(row, column))
        })
    }

    pub(crate) fn ignore_evaluation(&mut self, row: i32, column: i32) {
        let cell = (row, column);
        let area = GridRange::between(cell, cell);
        if let Some(rule) = self.0.iter_mut().find(|rule| rule.flags == [EVALUATION]) {
            rule.areas.push(area);
        } else {
            self.0.push(Rule {
                areas: vec![area],
                flags: vec![EVALUATION],
            });
        }
    }

    pub(crate) fn reset_evaluation(&mut self) {
        for rule in &mut self.0 {
            rule.flags.retain(|flag| *flag != EVALUATION);
        }
        self.0.retain(|rule| !rule.flags.is_empty());
    }

    pub(crate) fn remap(&self, transform: &GridTransform<'_>) -> Option<Self> {
        let mut updated = self.clone();
        for rule in &mut updated.0 {
            rule.areas = rule
                .areas
                .iter()
                .flat_map(|&area| transform.map_validation_area(area))
                .collect();
        }
        updated.0.retain(|rule| !rule.areas.is_empty());
        (updated != *self).then_some(updated)
    }

    pub(super) fn read(xml: &str) -> Result<Self> {
        let mut errors = Self::default();
        if !xml.contains("ignoredErrors") {
            return Ok(errors);
        }
        let mut reader = Reader::from_str(xml);
        let mut inside = false;
        loop {
            match reader.read_event().map_err(|error| error.to_string())? {
                Event::Start(tag) if tag.local_name().as_ref() == "ignoredErrors" => inside = true,
                Event::Start(tag) | Event::Empty(tag)
                    if inside && tag.local_name().as_ref() == "ignoredError" =>
                {
                    let refs = attr(&tag, "sqref")?.ok_or("Erros ignorados sem intervalo.")?;
                    let areas = refs
                        .split_ascii_whitespace()
                        .map(|address| {
                            let (first, last) =
                                address.split_once(':').unwrap_or((address, address));
                            let pair = coordinate(first).zip(coordinate(last));
                            pair.map(|(a, b)| GridRange::between(a, b))
                                .ok_or("Intervalo de erros ignorados inválido.")
                        })
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    if areas.is_empty() {
                        return Err("Erros ignorados sem intervalo.".into());
                    }
                    let mut flags = Vec::new();
                    for flag in RULES {
                        match attr(&tag, flag)?.as_deref() {
                            Some("1" | "true") => flags.push(flag),
                            None | Some("0" | "false") => {}
                            _ => return Err("Opção de verificação inválida no XLSX.".into()),
                        }
                    }
                    if !flags.is_empty() {
                        errors.0.push(Rule { areas, flags });
                    }
                }
                Event::End(tag) if tag.local_name().as_ref() == "ignoredErrors" => break,
                Event::Start(_) | Event::Empty(_) if inside => {
                    return Err("Extensão de erros ignorados ainda indisponível.".into());
                }
                Event::Eof => break,
                _ => {}
            }
        }
        Ok(errors)
    }

    pub(super) fn render(&self) -> String {
        let mut xml = "<ignoredErrors>".to_owned();
        let address = |row, column| format!("{}{row}", number_to_column(column).unwrap());
        for rule in &self.0 {
            let areas = rule
                .areas
                .iter()
                .map(|area| {
                    let first = address(area.top, area.left);
                    if (area.top, area.left) == (area.bottom, area.right) {
                        first
                    } else {
                        format!("{first}:{}", address(area.bottom, area.right))
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            write!(xml, r#"<ignoredError sqref="{areas}""#).unwrap();
            for flag in &rule.flags {
                write!(xml, r#" {flag}="1""#).unwrap();
            }
            xml.push_str("/>");
        }
        xml.push_str("</ignoredErrors>");
        xml
    }
}

#[test]
fn reads_native_ranges_and_keeps_other_rules_when_resetting_formula_errors() {
    let mut value = IgnoredErrors::read(r#"<worksheet><ignoredErrors><ignoredError sqref="A1:B5 D7" evalError="true" numberStoredAsText="1"/></ignoredErrors></worksheet>"#).unwrap();
    assert!(value.ignores_evaluation(4, 2) && value.ignores_evaluation(7, 4));
    assert!(!value.ignores_evaluation(6, 2));
    value.reset_evaluation();
    assert_eq!(
        value.render(),
        r#"<ignoredErrors><ignoredError sqref="A1:B5 D7" numberStoredAsText="1"/></ignoredErrors>"#
    );
}
