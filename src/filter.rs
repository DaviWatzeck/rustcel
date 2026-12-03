use chrono::NaiveDate;
use ironcalc::base::cf_types::{CellIcon, ExcelIcon, ExcelIconSet};
use ironcalc::base::{
    cell::CellValue,
    formatter::{
        dates::{date_to_serial_number, excel_calendar_date},
        parser::{ParsePart, Parser, TextToken},
    },
};
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

mod dynamic;
pub use dynamic::{DatePeriod, DynamicFilter};
pub(crate) use dynamic::{DynamicBounds, iso_dynamic_serial};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FilterDate {
    year: i32,
    month: u32,
    day: u32,
}

impl FilterDate {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        ((1900..=9999).contains(&year)
            && ((year, month, day) == (1900, 2, 29)
                || NaiveDate::from_ymd_opt(year, month, day).is_some()))
        .then_some(Self { year, month, day })
    }

    pub(crate) fn from_serial(value: f64) -> Option<Self> {
        // AutoFilter groups by the calendar day after rounding to a whole second.
        let days = ((value * 86_400.0).round() / 86_400.0).floor();
        if !(1.0..=2_958_465.0).contains(&days) {
            return None;
        }
        let (year, month, day) = excel_calendar_date(days as i64)?;
        Some(Self { year, month, day })
    }

    pub fn label(self) -> String {
        format!("{:02}/{:02}/{}", self.day, self.month, self.year)
    }

    pub fn year(self) -> DateGroup {
        DateGroup::Year(self.year)
    }

    pub fn month(self) -> DateGroup {
        DateGroup::Month(self.year, self.month)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DateGroup {
    Year(i32),
    Month(i32, u32),
    Day(FilterDate),
}

impl DateGroup {
    pub fn new(year: i32, month: Option<u32>, day: Option<u32>) -> Option<Self> {
        match (month, day) {
            (None, None) => FilterDate::new(year, 1, 1).map(FilterDate::year),
            (Some(month), None) => FilterDate::new(year, month, 1).map(FilterDate::month),
            (Some(month), Some(day)) => FilterDate::new(year, month, day).map(Self::Day),
            _ => None,
        }
    }

    pub fn parts(self) -> (i32, Option<u32>, Option<u32>) {
        match self {
            Self::Year(year) => (year, None, None),
            Self::Month(year, month) => (year, Some(month), None),
            Self::Day(date) => (date.year, Some(date.month), Some(date.day)),
        }
    }

    pub fn includes(groups: &HashSet<Self>, date: FilterDate) -> bool {
        groups.contains(&Self::Day(date))
            || groups.contains(&date.month())
            || groups.contains(&date.year())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterSelection {
    pub values: Vec<String>,
    pub dates: Vec<DateGroup>,
}

impl FilterSelection {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.dates.is_empty()
    }
}

pub(crate) fn uses_calendar_date(format: &str) -> bool {
    let mut parsed = Parser::new(format);
    parsed.parse();
    matches!(parsed.parts.first(), Some(ParsePart::Date(part)) if part.tokens.iter().any(TextToken::is_calendar_component))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterData {
    Number,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Greater,
    AtLeast,
    Less,
    AtMost,
    Between,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFilterOperator {
    Equal,
    NotEqual,
    StartsWith,
    NotStartsWith,
    EndsWith,
    NotEndsWith,
    Contains,
    NotContains,
}

impl TextFilterOperator {
    pub const ALL: [Self; 8] = [
        Self::Equal,
        Self::NotEqual,
        Self::StartsWith,
        Self::NotStartsWith,
        Self::EndsWith,
        Self::NotEndsWith,
        Self::Contains,
        Self::NotContains,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "Igual a",
            Self::NotEqual => "Diferente de",
            Self::StartsWith => "Começa com",
            Self::NotStartsWith => "Não começa com",
            Self::EndsWith => "Termina com",
            Self::NotEndsWith => "Não termina com",
            Self::Contains => "Contém",
            Self::NotContains => "Não contém",
        }
    }

    fn to_bound(self, query: &str) -> Result<TextBound, String> {
        use TextFilterOperator::*;
        let pattern = match self {
            Equal | NotEqual => query.to_owned(),
            StartsWith | NotStartsWith => format!("{query}*"),
            EndsWith | NotEndsWith => format!("*{query}"),
            Contains | NotContains => format!("*{query}*"),
        };
        let negated = matches!(self, NotEqual | NotStartsWith | NotEndsWith | NotContains);
        TextBound::new(pattern, negated)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TextBound {
    pub pattern: String,
    pub negated: bool,
    expression: Regex,
    wildcard: bool,
}

impl PartialEq for TextBound {
    fn eq(&self, other: &Self) -> bool {
        self.negated == other.negated && self.pattern == other.pattern
    }
}

impl TextBound {
    pub(crate) fn new(pattern: String, negated: bool) -> Result<Self, String> {
        let query = pattern.trim_end_matches(' ');
        let wildcard = query.contains(['*', '?']);
        let expression = if wildcard {
            crate::wildcard::compile(query, false, true)
        } else {
            crate::wildcard::compile_literal(query)
        }
        .map_err(|error| format!("O critério de texto é muito complexo. {error}"))?;
        Ok(Self {
            pattern,
            negated,
            expression,
            wildcard,
        })
    }

    pub(crate) fn matches(&self, value: &CellValue, formatted: Option<&str>) -> bool {
        let text = match value {
            CellValue::String(text) => Some(text.trim_matches(' ')),
            CellValue::None if !self.wildcard => Some(""),
            CellValue::Number(_) | CellValue::Boolean(_) if !self.wildcard => formatted,
            _ => None,
        };
        self.negated != text.is_some_and(|text| self.expression.is_match(text))
    }

    fn editor_input(&self) -> (TextFilterOperator, String) {
        let operator = if self.negated {
            TextFilterOperator::NotEqual
        } else {
            TextFilterOperator::Equal
        };
        (operator, self.pattern.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextCondition {
    pub(crate) first: TextBound,
    pub(crate) second: Option<TextBound>,
    pub(crate) and: bool,
}

impl TextCondition {
    pub fn from_input(
        operator: TextFilterOperator,
        first: &str,
        second: Option<(TextFilterOperator, &str)>,
        and: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            first: operator.to_bound(first)?,
            second: second
                .map(|(operator, text)| operator.to_bound(text))
                .transpose()?,
            and,
        })
    }

    pub fn first_input(&self) -> (TextFilterOperator, String) {
        self.first.editor_input()
    }

    pub fn second_input(&self) -> Option<(TextFilterOperator, String)> {
        self.second.as_ref().map(TextBound::editor_input)
    }

    pub fn requires_both(&self) -> bool {
        self.and
    }

    pub(crate) fn needs_formatted(&self) -> bool {
        !self.first.wildcard || self.second.as_ref().is_some_and(|bound| !bound.wildcard)
    }

    pub(crate) fn matches(&self, value: &CellValue, formatted: Option<&str>) -> bool {
        let first = self.first.matches(value, formatted);
        match &self.second {
            Some(second) if self.and => first && second.matches(value, formatted),
            Some(second) => first || second.matches(value, formatted),
            None => first,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Relation {
    Greater,
    AtLeast,
    Less,
    AtMost,
}

impl Relation {
    pub(crate) fn from_xml(value: &str) -> Option<Self> {
        match value {
            "greaterThan" => Some(Self::Greater),
            "greaterThanOrEqual" => Some(Self::AtLeast),
            "lessThan" => Some(Self::Less),
            "lessThanOrEqual" => Some(Self::AtMost),
            _ => None,
        }
    }

    pub(crate) fn as_xml(self) -> &'static str {
        match self {
            Self::Greater => "greaterThan",
            Self::AtLeast => "greaterThanOrEqual",
            Self::Less => "lessThan",
            Self::AtMost => "lessThanOrEqual",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bound(pub Relation, pub f64);

impl Bound {
    fn matches(self, value: f64) -> bool {
        match self.0 {
            Relation::Greater => value > self.1,
            Relation::AtLeast => value >= self.1,
            Relation::Less => value < self.1,
            Relation::AtMost => value <= self.1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterCondition {
    pub(crate) first: Bound,
    pub(crate) second: Option<Bound>,
    pub(crate) and: bool,
}

impl FilterCondition {
    pub fn from_input(
        data: FilterData,
        operator: FilterOperator,
        first: &str,
        second: &str,
    ) -> Result<Self, String> {
        let parse = match data {
            FilterData::Number => number,
            FilterData::Date => date,
        };
        let value = parse(first)?;
        use FilterOperator::*;
        let (first, second) = match (data, operator) {
            (_, Between) => {
                let end = parse(second)?;
                if end < value {
                    return Err("O fim do intervalo deve ser igual ou posterior ao início.".into());
                }
                let upper = if data == FilterData::Date {
                    Bound(Relation::Less, end + 1.0)
                } else {
                    Bound(Relation::AtMost, end)
                };
                (Bound(Relation::AtLeast, value), Some(upper))
            }
            (FilterData::Date, Greater) => (Bound(Relation::AtLeast, value + 1.0), None),
            (FilterData::Date, AtMost) => (Bound(Relation::Less, value + 1.0), None),
            (_, Greater) => (Bound(Relation::Greater, value), None),
            (_, AtLeast) => (Bound(Relation::AtLeast, value), None),
            (_, Less) => (Bound(Relation::Less, value), None),
            (_, AtMost) => (Bound(Relation::AtMost, value), None),
        };
        Ok(Self {
            first,
            second,
            and: true,
        })
    }

    pub(crate) fn matches(&self, value: f64) -> bool {
        let first = self.first.matches(value);
        match self.second {
            None => first,
            Some(second) if self.and => first && second.matches(value),
            Some(second) => first || second.matches(value),
        }
    }
}

pub(crate) fn number(raw: &str) -> Result<f64, String> {
    raw.trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| "Digite um número, por exemplo 125,50.".into())
}

pub(crate) fn date(raw: &str) -> Result<f64, String> {
    fn parse(raw: &str, separator: char, year_first: bool) -> Option<f64> {
        let mut parts = raw.split(separator);
        let first = parts.next()?;
        let month = parts.next()?.parse::<u32>().ok()?;
        let last = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let (year, day) = if year_first {
            (first, last)
        } else {
            (last, first)
        };
        if year.len() != 4 {
            return None;
        }
        let year = year.parse::<i32>().ok()?;
        let day = day.parse::<u32>().ok()?;
        if !(1900..=9999).contains(&year) {
            return None;
        }
        if (year, month, day) == (1900, 2, 29) {
            return Some(60.0); // Leap day retained by Excel's 1900 date system.
        }
        let serial = date_to_serial_number(day, month, year).ok()?;
        let adjustment = i32::from(year == 1900 && month <= 2);
        Some(f64::from(serial - adjustment))
    }

    let raw = raw.trim();
    parse(raw, '/', false)
        .or_else(|| parse(raw, '-', true))
        .ok_or_else(|| "Digite uma data válida no formato DD/MM/AAAA.".into())
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Criterion {
    Values(FilterSelection),
    Comparison(FilterCondition),
    Text(TextCondition),
    Rank(RankFilter, Option<f64>),
    Dynamic(DynamicFilter, Option<DynamicBounds>),
    Color(ColorFilterKind, u32),
    Icon(IconFilter),
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorFilterKind {
    #[default]
    Fill,
    Font,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IconFilter {
    pub set: ExcelIconSet,
    pub index: Option<u8>,
}

impl IconFilter {
    pub fn new(set: ExcelIconSet, index: Option<u8>) -> Option<Self> {
        index
            .is_none_or(|i| i < set.count())
            .then_some(Self { set, index })
    }

    pub(crate) fn matches(self, icon: CellIcon) -> bool {
        match self.index {
            None => icon == CellIcon::Absent,
            Some(index) => {
                icon == CellIcon::Excel(ExcelIcon {
                    set: self.set,
                    index,
                })
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RankFilter {
    pub top: bool,
    pub percent: bool,
    pub amount: f64,
}

impl RankFilter {
    pub fn validate(self) -> Result<Self, String> {
        if self.percent && (1.0..=100.0).contains(&self.amount)
            || !self.percent && (1.0..=500.0).contains(&self.amount) && self.amount.fract() == 0.0
        {
            Ok(self)
        } else if self.percent {
            Err("Digite um percentual de 1 a 100.".into())
        } else {
            Err("Digite um número inteiro de 1 a 500.".into())
        }
    }

    pub(crate) fn cutoff(self, values: &mut [f64]) -> Option<f64> {
        let count = if self.percent {
            (values.len() as f64 * self.amount / 100.).ceil() as usize
        } else {
            self.amount as usize
        }
        .min(values.len());
        if count == 0 {
            return None;
        }
        let index = if self.top {
            values.len() - count
        } else {
            count - 1
        };
        Some(*values.select_nth_unstable_by(index, f64::total_cmp).1)
    }
}

pub(crate) type FilterCriteria = BTreeMap<i32, Criterion>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_cover_the_full_last_day_and_preserve_early_excel_serials() {
        let bounds = FilterCondition::from_input(
            FilterData::Date,
            FilterOperator::Between,
            "21/11/2026",
            "2026-11-23",
        )
        .unwrap();
        assert!(!bounds.matches(46346.9));
        assert!(bounds.matches(46347.0));
        assert!(bounds.matches(46349.999));
        assert!(!bounds.matches(46350.0));
        assert_eq!(date("01/01/1900"), Ok(1.0));
        assert_eq!(date("28/02/1900"), Ok(59.0));
        assert_eq!(date("29/02/1900"), Ok(60.0));
        assert_eq!(date("01/03/1900"), Ok(61.0));
        assert!(date("29/02/2026").is_err());
    }

    #[test]
    fn date_groups_follow_excels_midnight_rounding() {
        let february = FilterDate::new(2024, 2, 29);
        let march = FilterDate::new(2024, 3, 1);
        assert_eq!(
            FilterDate::from_serial(45_351.0 + 86_399.49 / 86_400.0),
            february
        );
        assert_eq!(
            FilterDate::from_serial(45_351.0 + 86_399.5 / 86_400.0),
            march
        );
        assert_eq!(
            FilterDate::from_serial(59.0 + 86_399.5 / 86_400.0),
            FilterDate::new(1900, 2, 29)
        );
    }

    #[test]
    fn numbers_accept_decimal_commas_and_reject_non_finite_or_reversed_bounds() {
        let between =
            FilterCondition::from_input(FilterData::Number, FilterOperator::Between, "1,25", "1.5")
                .unwrap();
        assert!(between.matches(1.25));
        assert!(between.matches(1.5));
        assert!(!between.matches(1.5001));
        assert!(
            FilterCondition::from_input(FilterData::Number, FilterOperator::Between, "1.5", "1.25")
                .is_err()
        );
        assert!(number("NaN").is_err());
        assert!(number("1.250,05").is_err());
    }
}
