use crate::{
    book::{
        DEFAULT_ZOOM, GridRange, MAX_ZOOM, MIN_ZOOM, SortDirection, SortLevel, SortOrder,
        SortOrientation,
    },
    filter::{
        Bound, ColorFilterKind, Criterion, DateGroup, DynamicBounds, DynamicFilter,
        FilterCondition, FilterCriteria, FilterSelection, IconFilter, RankFilter, Relation,
        TextBound, TextCondition, iso_dynamic_serial,
    },
};
use ironcalc::base::{
    Model,
    cf_types::ExcelIconSet,
    expressions::utils::{column_to_number, number_to_column},
    types::{Table, TableColumn, Worksheet},
};
use ironcalc::{error::XlsxError, export};
use quick_xml::{
    NsReader, Reader,
    events::{BytesStart, Event},
    name::ResolveResult,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
    fs::File,
    io::{Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

mod ignored_errors;
mod printing;
mod scenarios;
mod validation;
mod watches;
pub(crate) use ignored_errors::IgnoredErrors;
pub use printing::{
    HeaderFooterSections, HeaderFooterSettings, PageBreak, PageMargins, PageOrientation, PagePaper,
    PageSettings, PrintCellErrors, PrintPageOrder, PrintScale, PrintScaleMode, PrintedPageText,
};
use printing::{PRINTER_CONTENT_TYPE, printer_part, printer_relationship};
pub(crate) use printing::{
    PageBreakAxisEdit, PageBreaks, PrintElements, PrintRanges, SavedPrintLayout, is_print_name,
};
pub(crate) use scenarios::{
    MAX_INPUTS as MAX_SCENARIO_INPUTS, ScenarioSet, address as scenario_address,
};
pub use scenarios::{Scenario, ScenarioInput, ScenarioValue};
pub(crate) use validation::{DataValidations, RuleFormula, ValidationRule, ValidationSource};
pub(crate) use watches::WatchCells;

type Result<T> = std::result::Result<T, String>;

pub(crate) const ADVANCED_CRITERIA: &str = "_xlnm.Criteria";
pub(crate) const ADVANCED_UNIQUE: &str = "_Rustcel_AdvancedFilterUnique";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AdvancedFilterState {
    pub criteria: Option<GridRange>,
    pub unique: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedFilter {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
    pub column: Option<i32>,
    pub criteria: Option<FilterCriteria>,
    pub advanced: Option<AdvancedFilterState>,
    xml: String,
}

impl SavedFilter {
    pub(crate) fn for_advanced(source: GridRange, options: AdvancedFilterState) -> Result<Self> {
        let mut filter = Self::for_criteria(
            source.top,
            source.bottom,
            source.left,
            source.right,
            FilterCriteria::new(),
        )?;
        filter.column = Some(source.left);
        filter.advanced = Some(options);
        Ok(filter)
    }

    pub(crate) fn set_rows(&mut self, top: i32, bottom: i32) {
        self.top = top;
        self.bottom = bottom;
        self.update_reference();
    }

    pub(crate) fn shift_columns(&mut self, left: i32, right: i32) {
        let offset = left - self.left;
        self.column = self.column.map(|column| column + offset);
        self.left = left;
        self.right = right;
        self.update_reference();
    }

    fn update_reference(&mut self) {
        let prefix = r#"<autoFilter ref=""#;
        let end = self.xml[prefix.len()..].find('"').unwrap() + prefix.len();
        let left = number_to_column(self.left).unwrap();
        let right = number_to_column(self.right).unwrap();
        self.xml.replace_range(
            prefix.len()..end,
            &format!("{left}{}:{right}{}", self.top, self.bottom),
        );
    }

    pub fn for_criteria(
        top: i32,
        bottom: i32,
        left: i32,
        right: i32,
        criteria: FilterCriteria,
    ) -> Result<Self> {
        let mut filter = Self {
            top,
            bottom,
            left,
            right,
            column: None,
            criteria: None,
            advanced: None,
            xml: String::new(),
        };
        filter.reset(0);
        if criteria.is_empty() {
            return Ok(filter);
        }
        filter.xml.truncate(filter.xml.len() - 2);
        filter.xml.push('>');
        for (&column, criterion) in &criteria {
            let offset = column - left;
            filter
                .xml
                .push_str(&format!(r#"<filterColumn colId="{offset}">"#));
            match criterion {
                Criterion::Values(values) => write_values(&mut filter.xml, values)?,
                Criterion::Icon(icon) => {
                    let set = icon.set.name();
                    write!(filter.xml, r#"<iconFilter iconSet="{set}""#)
                        .map_err(|e| e.to_string())?;
                    if let Some(index) = icon.index {
                        write!(filter.xml, r#" iconId="{index}""#).map_err(|e| e.to_string())?;
                    }
                    filter.xml.push_str("/>");
                }
                Criterion::Color(kind, id) => {
                    let fill = u8::from(*kind == ColorFilterKind::Fill);
                    write!(
                        filter.xml,
                        r#"<colorFilter dxfId="{id}" cellColor="{fill}"/>"#
                    )
                    .map_err(|error| error.to_string())?;
                }
                Criterion::Dynamic(preset, bounds) => {
                    let name = preset.xml_name().ok_or("Filtro dinâmico inválido.")?;
                    write!(filter.xml, r#"<dynamicFilter type="{name}""#)
                        .map_err(|e| e.to_string())?;
                    match bounds {
                        Some(DynamicBounds::Average(mean)) => {
                            write!(filter.xml, r#" val="{mean}""#).map_err(|e| e.to_string())?
                        }
                        Some(DynamicBounds::Dates { start, end }) => {
                            write!(filter.xml, r#" val="{start}" maxVal="{end}""#)
                                .map_err(|e| e.to_string())?;
                        }
                        None => {}
                    }
                    filter.xml.push_str("/>");
                }
                Criterion::Rank(rank, cutoff) => {
                    let top = u8::from(rank.top);
                    let percent = u8::from(rank.percent);
                    write!(
                        filter.xml,
                        r#"<top10 top="{top}" percent="{percent}" val="{}""#,
                        rank.amount
                    )
                    .map_err(|error| error.to_string())?;
                    if let Some(value) = cutoff {
                        write!(filter.xml, r#" filterVal="{value}""#)
                            .map_err(|error| error.to_string())?;
                    }
                    filter.xml.push_str("/>");
                }
                Criterion::Comparison(condition) => {
                    let and = if condition.and && condition.second.is_some() {
                        r#" and="1""#
                    } else {
                        ""
                    };
                    filter.xml.push_str(&format!("<customFilters{and}>"));
                    for Bound(relation, value) in [Some(condition.first), condition.second]
                        .into_iter()
                        .flatten()
                    {
                        let op = relation.as_xml();
                        filter
                            .xml
                            .push_str(&format!(r#"<customFilter operator="{op}" val="{value}"/>"#));
                    }
                    filter.xml.push_str("</customFilters>");
                }
                Criterion::Text(condition) => {
                    let and = if condition.and && condition.second.is_some() {
                        r#" and="1""#
                    } else {
                        ""
                    };
                    filter.xml.push_str(&format!("<customFilters{and}>"));
                    for bound in [&condition.first]
                        .into_iter()
                        .chain(condition.second.iter())
                    {
                        let operator = if bound.negated {
                            r#" operator="notEqual""#
                        } else {
                            ""
                        };
                        let value = escape_filter_value(&bound.pattern)?;
                        filter
                            .xml
                            .push_str(&format!(r#"<customFilter{operator} val="{value}"/>"#));
                    }
                    filter.xml.push_str("</customFilters>");
                }
            }
            filter.xml.push_str("</filterColumn>");
        }
        filter.xml.push_str("</autoFilter>");
        filter.column = criteria.keys().next().copied();
        filter.criteria = Some(criteria);
        Ok(filter)
    }

    pub fn reset(&mut self, rows_removed: i32) {
        self.bottom -= rows_removed;
        self.column = None;
        self.criteria = None;
        self.xml = format!(
            r#"<autoFilter ref="{}{top}:{}{bottom}"/>"#,
            number_to_column(self.left).unwrap(),
            number_to_column(self.right).unwrap(),
            top = self.top,
            bottom = self.bottom,
        );
    }
}

fn write_values(xml: &mut String, selection: &FilterSelection) -> Result<()> {
    let values = &selection.values;
    xml.push_str(if values.iter().any(String::is_empty) {
        r#"<filters blank="1">"#
    } else {
        "<filters>"
    });
    for value in values.iter().filter(|value| !value.is_empty()) {
        let escaped = escape_filter_value(value)?;
        xml.push_str(&format!(r#"<filter val="{escaped}"/>"#));
    }
    for group in &selection.dates {
        let (year, month, day) = group.parts();
        if DateGroup::new(year, month, day).is_none() {
            return Err("O grupo de datas é inválido.".into());
        }
        write!(xml, r#"<dateGroupItem year="{year}""#).unwrap();
        if let Some(month) = month {
            write!(xml, r#" month="{month}""#).unwrap();
        }
        if let Some(day) = day {
            write!(xml, r#" day="{day}""#).unwrap();
        }
        let level = match group {
            DateGroup::Year(_) => "year",
            DateGroup::Month(..) => "month",
            DateGroup::Day(_) => "day",
        };
        write!(xml, r#" dateTimeGrouping="{level}"/>"#).unwrap();
    }
    xml.push_str("</filters>");
    Ok(())
}

fn parse_date_group(tag: &BytesStart<'_>) -> Result<Option<DateGroup>> {
    let Some(year) = attr(tag, "year")?.and_then(|year| year.parse().ok()) else {
        return Ok(None);
    };
    let month = attr(tag, "month")?.and_then(|month| month.parse().ok());
    let day = attr(tag, "day")?.and_then(|day| day.parse().ok());
    Ok(match attr(tag, "dateTimeGrouping")?.as_deref() {
        Some("year") => DateGroup::new(year, None, None),
        Some("month") if month.is_some() => DateGroup::new(year, month, None),
        Some("day") if month.is_some() && day.is_some() => DateGroup::new(year, month, day),
        _ => None,
    })
}

fn gregorian_filter(tag: &BytesStart<'_>) -> Result<bool> {
    Ok(attr(tag, "calendarType")?
        .is_none_or(|value| matches!(value.as_str(), "none" | "gregorian")))
}

fn is_true_attr(tag: &BytesStart<'_>, key: &str) -> Result<bool> {
    Ok(attr(tag, key)?.is_some_and(|value| value == "1" || value == "true"))
}

fn read_rich_date_filter(fragment: &str) -> Result<FilterSelection> {
    const URI: &str = "{1AD28BCE-077C-4C59-8B6E-1921CE8616D4}";
    const NAMESPACE: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata2";
    let unsupported = "O filtro contém uma extensão de critérios incompatível.";
    let mut reader = NsReader::from_str(fragment);
    reader.config_mut().trim_text(true);
    let mut selection = FilterSelection::default();
    let mut depth = 0;
    let mut wrappers = [false; 4];
    loop {
        let (namespace, event) = reader
            .read_resolved_event()
            .map_err(|error| error.to_string())?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let rich =
                    matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == NAMESPACE);
                if rich != (depth >= 2) {
                    return Err(unsupported.into());
                }
                if depth < wrappers.len() {
                    if wrappers[depth] || !matches!(event, Event::Start(_)) {
                        return Err(unsupported.into());
                    }
                    wrappers[depth] = true;
                }
                let attributes = tag
                    .attributes()
                    .map(|attribute| {
                        attribute
                            .map(|attribute| attribute.key.as_ref().to_owned())
                            .map_err(|err| err.to_string())
                    })
                    .collect::<Result<Vec<_>>>()?;
                let allowed =
                    |keys: &[&str]| attributes.iter().all(|key| keys.contains(&key.as_str()));
                match (depth, tag.local_name().as_ref()) {
                    (0, "extLst") if attributes.is_empty() => {}
                    (1, "ext")
                        if attr(tag, "uri")?.as_deref() == Some(URI)
                            && attributes
                                .iter()
                                .all(|key| key == "uri" || key.starts_with("xmlns:")) => {}
                    (2, "filterColumn") if attributes.is_empty() => {}
                    (3, "filters")
                        if allowed(&["blank", "calendarType"]) && gregorian_filter(tag)? =>
                    {
                        if is_true_attr(tag, "blank")? {
                            selection.values.push(String::new());
                        }
                    }
                    (4, "filter") if allowed(&["val", "blank"]) => {
                        if is_true_attr(tag, "blank")? {
                            selection.values.push(String::new());
                        } else if let Some(value) = attr(tag, "val")? {
                            selection.values.push(value);
                        } else {
                            return Err(unsupported.into());
                        }
                    }
                    (4, "dateGroupItem")
                        if allowed(&["year", "month", "day", "dateTimeGrouping"]) =>
                    {
                        selection
                            .dates
                            .push(parse_date_group(tag)?.ok_or(unsupported)?);
                    }
                    _ => return Err(unsupported.into()),
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => depth -= 1,
            Event::Text(text) if text.is_empty() => {}
            Event::Eof
                if depth == 0
                    && wrappers.into_iter().all(|found| found)
                    && !selection.dates.is_empty() =>
            {
                return Ok(selection);
            }
            _ => return Err(unsupported.into()),
        }
    }
}

fn escape_filter_value(value: &str) -> Result<String> {
    if value.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
    }) {
        return Err("Um critério contém caracteres incompatíveis com o filtro .xlsx.".into());
    }
    Ok(quick_xml::escape::escape(value)
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;"))
}

enum CustomBound {
    Number(Bound),
    Text(TextBound),
}

impl CustomBound {
    fn parse(tag: &BytesStart<'_>) -> Result<Option<Self>> {
        let operator = attr(tag, "operator")?;
        let Some(value) = attr(tag, "val")? else {
            return Ok(None);
        };
        let operator = operator.as_deref().unwrap_or("equal");
        match operator {
            "equal" | "notEqual" => Ok(TextBound::new(value, operator == "notEqual")
                .ok()
                .map(Self::Text)),
            _ => Ok(Relation::from_xml(operator)
                .zip(value.parse::<f64>().ok().filter(|value| value.is_finite()))
                .map(|(relation, value)| Self::Number(Bound(relation, value)))),
        }
    }
}

enum PendingCriterion {
    Empty,
    Values(FilterSelection),
    Comparison { and: bool, bounds: Vec<CustomBound> },
    Rank(RankFilter, Option<f64>),
    Dynamic(DynamicFilter, Option<DynamicBounds>),
    Color(ColorFilterKind, u32),
    Icon(IconFilter),
}

impl PendingCriterion {
    fn parse_dynamic(tag: &BytesStart<'_>) -> Result<Option<Self>> {
        let Some(preset) = attr(tag, "type")?.and_then(|name| DynamicFilter::from_xml(&name))
        else {
            return Ok(None);
        };
        let number = |key| -> Result<Option<f64>> {
            Ok(attr(tag, key)?
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite()))
        };
        let bounds = if preset.is_average() {
            number("val")?.map(DynamicBounds::Average)
        } else if preset.has_date_bounds() {
            let date = |key, iso_key| -> Result<Option<f64>> {
                if let Some(value) = number(key)? {
                    Ok(Some(value))
                } else {
                    Ok(attr(tag, iso_key)?.and_then(|value| iso_dynamic_serial(&value)))
                }
            };
            date("val", "valIso")?
                .zip(date("maxVal", "maxValIso")?)
                .filter(|(start, end)| start < end)
                .map(|(start, end)| DynamicBounds::Dates { start, end })
        } else {
            None
        };
        Ok(Some(Self::Dynamic(preset, bounds)))
    }

    fn finish(self) -> Option<Criterion> {
        match self {
            Self::Values(values) if !values.is_empty() => Some(Criterion::Values(values)),
            Self::Rank(rank, cutoff) => Some(Criterion::Rank(rank, cutoff)),
            Self::Dynamic(preset, bounds) => Some(Criterion::Dynamic(preset, bounds)),
            Self::Color(kind, id) => Some(Criterion::Color(kind, id)),
            Self::Icon(icon) => Some(Criterion::Icon(icon)),
            Self::Comparison { and, bounds } if (1..=2).contains(&bounds.len()) => {
                let mut bounds = bounds.into_iter();
                match (bounds.next()?, bounds.next()) {
                    (CustomBound::Number(first), second) => {
                        let second = match second {
                            Some(CustomBound::Number(bound)) => Some(bound),
                            None => None,
                            _ => return None,
                        };
                        Some(Criterion::Comparison(FilterCondition {
                            first,
                            second,
                            and,
                        }))
                    }
                    (CustomBound::Text(first), second) => {
                        let second = match second {
                            Some(CustomBound::Text(bound)) => Some(bound),
                            None => None,
                            _ => return None,
                        };
                        Some(Criterion::Text(TextCondition { first, second, and }))
                    }
                }
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SavedTable {
    xml: String,
    pub filter: Option<SavedFilter>,
    pub sort: Option<SavedSort>,
    pub empty: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum TableFormulaKind {
    Calculated,
    Totals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedSort(String);

enum StoredSortOrder {
    Value(SortDirection),
    Color(ColorFilterKind, u32, bool),
    Icon(IconFilter, bool),
}

fn sort_order(tag: &BytesStart<'_>) -> Result<StoredSortOrder> {
    let invalid = "A área usa um critério de classificação avançado.";
    let last = match attr(tag, "descending")?.as_deref() {
        Some("true" | "1") => true,
        None | Some("false" | "0") => false,
        _ => return Err(invalid.into()),
    };
    Ok(match attr(tag, "sortBy")?.as_deref() {
        None | Some("value") => StoredSortOrder::Value(if last {
            SortDirection::Descending
        } else {
            SortDirection::Ascending
        }),
        Some(order @ ("cellColor" | "fontColor")) => {
            let kind = if order == "cellColor" {
                ColorFilterKind::Fill
            } else {
                ColorFilterKind::Font
            };
            let id = attr(tag, "dxfId")?
                .and_then(|id| id.parse().ok())
                .ok_or(invalid)?;
            StoredSortOrder::Color(kind, id, last)
        }
        Some("icon") => {
            let set = attr(tag, "iconSet")?
                .and_then(|name| ExcelIconSet::from_name(&name))
                .ok_or(invalid)?;
            let index = attr(tag, "iconId")?
                .map(|id| id.parse().map_err(|_| invalid))
                .transpose()?;
            let icon = IconFilter::new(set, index).ok_or(invalid)?;
            StoredSortOrder::Icon(icon, last)
        }
        _ => return Err(invalid.into()),
    })
}

impl SavedSort {
    pub fn for_levels(
        data: GridRange,
        orientation: SortOrientation,
        levels: &[SortLevel],
        mut color_id: impl FnMut(ColorFilterKind, Option<u32>) -> Result<u32>,
    ) -> Result<Self> {
        let left = number_to_column(data.left).unwrap();
        let right = number_to_column(data.right).unwrap();
        let GridRange { top, bottom, .. } = data;
        let axis = if orientation == SortOrientation::Columns {
            r#" columnSort="1""#
        } else {
            ""
        };
        let mut xml = format!(r#"<sortState ref="{left}{top}:{right}{bottom}"{axis}>"#);
        for level in levels {
            let reference = if orientation == SortOrientation::Columns {
                let row = level.column;
                format!("{left}{row}:{right}{row}")
            } else {
                let col = number_to_column(level.column).unwrap();
                format!("{col}{top}:{col}{bottom}")
            };
            write!(xml, r#"<sortCondition ref="{reference}""#).map_err(|e| e.to_string())?;
            let last = match level.order {
                SortOrder::Value(direction) => direction == SortDirection::Descending,
                SortOrder::Color { kind, rgb, last } => {
                    let by = if kind == ColorFilterKind::Fill {
                        "cellColor"
                    } else {
                        "fontColor"
                    };
                    let id = color_id(kind, rgb)?;
                    write!(xml, r#" sortBy="{by}" dxfId="{id}""#).map_err(|e| e.to_string())?;
                    last
                }
                SortOrder::Icon { icon, last } => {
                    write!(xml, r#" sortBy="icon" iconSet="{}""#, icon.set.name())
                        .map_err(|e| e.to_string())?;
                    if let Some(index) = icon.index {
                        write!(xml, r#" iconId="{index}""#).map_err(|e| e.to_string())?;
                    }
                    last
                }
            };
            if last {
                xml.push_str(r#" descending="1""#);
            }
            xml.push_str("/>");
        }
        xml.push_str("</sortState>");
        Ok(Self(xml))
    }

    fn decode(
        &self,
    ) -> Option<(
        GridRange,
        SortOrientation,
        bool,
        Vec<(i32, StoredSortOrder)>,
    )> {
        let range = |tag: &BytesStart<'_>| -> Option<GridRange> {
            let reference = attr(tag, "ref").ok()??;
            let (start, end) = reference
                .split_once(':')
                .unwrap_or((&reference, &reference));
            Some(GridRange::between(coordinate(start)?, coordinate(end)?))
        };
        let mut xml = Reader::from_str(&self.0);
        let mut area = None;
        let mut orientation = SortOrientation::Rows;
        let mut supported = true;
        let mut fields = Vec::new();
        loop {
            match xml.read_event().ok()? {
                Event::Start(tag) if tag.local_name().as_ref() == "sortState" => {
                    area = range(&tag);
                    orientation = match attr(&tag, "columnSort").ok()?.as_deref() {
                        Some("1" | "true") => SortOrientation::Columns,
                        None | Some("0" | "false") => SortOrientation::Rows,
                        _ => return None,
                    };
                    supported = matches!(
                        attr(&tag, "caseSensitive").ok()?.as_deref(),
                        None | Some("0" | "false")
                    );
                }
                Event::Empty(tag) if tag.local_name().as_ref() == "sortCondition" => {
                    let field = range(&tag)?;
                    let position = match orientation {
                        SortOrientation::Rows => {
                            supported &= field.left == field.right;
                            field.left
                        }
                        SortOrientation::Columns => {
                            supported &= field.top == field.bottom;
                            field.top
                        }
                    };
                    fields.push((position, sort_order(&tag).ok()?));
                }
                Event::Eof => return Some((area?, orientation, supported, fields)),
                _ => {}
            }
        }
    }

    pub(crate) fn levels(
        &self,
        mut color: impl FnMut(ColorFilterKind, u32) -> Option<Option<u32>>,
    ) -> Option<(GridRange, SortOrientation, Vec<SortLevel>)> {
        let (data, orientation, supported, fields) = self.decode()?;
        if !supported || fields.is_empty() {
            return None;
        }
        let levels = fields
            .into_iter()
            .map(|(column, order)| {
                let order = match order {
                    StoredSortOrder::Value(direction) => SortOrder::Value(direction),
                    StoredSortOrder::Icon(icon, last) => SortOrder::Icon { icon, last },
                    StoredSortOrder::Color(kind, id, last) => SortOrder::Color {
                        kind,
                        rgb: color(kind, id)?,
                        last,
                    },
                };
                Some(SortLevel { column, order })
            })
            .collect::<Option<Vec<_>>>()?;
        Some((data, orientation, levels))
    }

    fn color_formats(&self) -> impl Iterator<Item = (ColorFilterKind, u32)> {
        self.decode().into_iter().flat_map(|(_, _, _, fields)| {
            fields.into_iter().filter_map(|(_, order)| match order {
                StoredSortOrder::Color(kind, id, _) => Some((kind, id)),
                _ => None,
            })
        })
    }

    pub(crate) fn remap_rows(
        &self,
        map: impl Fn(i32, i32) -> Option<(i32, i32)>,
    ) -> Result<Option<Self>> {
        self.remap(false, |first, last, _, _| map(first, last))
    }

    pub(crate) fn remap_rows_in_band(
        &self,
        band: GridRange,
        map: impl Fn(i32, i32) -> Option<(i32, i32)>,
    ) -> Result<Option<Self>> {
        self.remap(false, |first, last, left, right| {
            if last < band.top || first > band.bottom || left > band.right || right < band.left {
                Some((first, last))
            } else if left >= band.left && right <= band.right {
                map(first, last)
            } else {
                None
            }
        })
    }

    pub(crate) fn remap_columns(
        &self,
        map: impl Fn(i32, i32) -> Option<(i32, i32)>,
    ) -> Result<Option<Self>> {
        self.remap(true, |left, right, _, _| map(left, right))
    }

    fn remap(
        &self,
        columns: bool,
        map: impl Fn(i32, i32, i32, i32) -> Option<(i32, i32)>,
    ) -> Result<Option<Self>> {
        let mut reader = Reader::from_str(&self.0);
        let mut writer = quick_xml::Writer::new(Vec::new());
        let mut sorted_top = None;
        let mut conditions = 0;
        loop {
            let event = reader.read_event().map_err(|e| e.to_string())?;
            match event {
                Event::Start(ref tag) | Event::Empty(ref tag)
                    if matches!(tag.name().as_ref(), "sortState" | "sortCondition") =>
                {
                    let reference = attr(tag, "ref")?.ok_or("Classificação sem intervalo.")?;
                    let (start, end) = reference
                        .split_once(':')
                        .unwrap_or((&reference, &reference));
                    let ((first, left), (last, right)) = coordinate(start)
                        .zip(coordinate(end))
                        .ok_or("Intervalo de classificação inválido.")?;
                    let root = tag.name().as_ref() == "sortState";
                    let mapped = if columns {
                        map(left, right, first, last).map(|(a, b)| (first, last, a, b))
                    } else {
                        map(first, last, left, right)
                            .or_else(|| {
                                (!root && first == last)
                                    .then_some(sorted_top)
                                    .flatten()
                                    .map(|row| (row, row))
                            })
                            .map(|(a, b)| (a, b, left, right))
                    };
                    let Some((top, bottom, left, right)) = mapped else {
                        if columns && !root {
                            continue;
                        }
                        return Ok(None);
                    };
                    if root {
                        sorted_top = Some(top);
                    } else {
                        conditions += 1;
                    }
                    let left = number_to_column(left).unwrap();
                    let right = number_to_column(right).unwrap();
                    let reference = if start == end && top == bottom && left == right {
                        format!("{left}{top}")
                    } else {
                        format!("{left}{top}:{right}{bottom}")
                    };
                    let mut replacement = BytesStart::new(tag.name().as_ref().to_owned());
                    for field in tag.attributes() {
                        let field = field.map_err(|err| err.to_string())?;
                        if field.key.as_ref() == "ref" {
                            replacement.push_attribute(("ref", reference.as_str()));
                        } else {
                            replacement.push_attribute(field);
                        }
                    }
                    let updated = if root {
                        Event::Start(replacement)
                    } else {
                        Event::Empty(replacement)
                    };
                    writer.write_event(updated).map_err(|err| err.to_string())?;
                }
                Event::Eof => break,
                other => writer.write_event(other).map_err(|err| err.to_string())?,
            }
        }
        if conditions == 0 {
            return Ok(None);
        }
        let xml = String::from_utf8(writer.into_inner()).map_err(|err| err.to_string())?;
        Ok(Some(Self(xml)))
    }
}

#[derive(Default)]
pub(crate) struct WorkbookFilterParts {
    pub sheets: HashMap<u32, SavedFilter>,
    pub sorts: HashMap<u32, SavedSort>,
    pub print_layouts: HashMap<u32, SavedPrintLayout>,
    pub data_validations: HashMap<u32, DataValidations>,
    pub scenarios: HashMap<u32, ScenarioSet>,
    pub watches: HashMap<u32, WatchCells>,
    pub ignored_errors: HashMap<u32, IgnoredErrors>,
    pub tables: HashMap<String, SavedTable>,
    pub limitations: Vec<String>,
    pub active_tab: Option<u32>,
    pub tab_ratio: Option<u16>,
    pub first_sheet: Option<u32>,
    pub frozen_panes: HashMap<u32, (i32, i32)>,
    pub zoom_scales: HashMap<u32, u16>,
    pub sheet_positions: HashMap<u32, SheetPosition>,
    pub view_options: HashMap<u32, SheetViewOptions>,
    pub package_metadata: PackageMetadata,
    pub use_formula_cache: bool,
    pub calculation_mode: ironcalc::base::CalculationMode,
    pub calculation_pending: Option<bool>,
    pub calculate_on_save: Option<bool>,
}

fn attr(start: &BytesStart<'_>, name: &str) -> Result<Option<String>> {
    start
        .attributes()
        .with_checks(false)
        .find_map(|attribute| match attribute {
            Ok(attribute) if attribute.key.as_ref() == name => Some(
                attribute
                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .map(|v| v.into_owned())
                    .map_err(|e| e.to_string()),
            ),
            Err(err) => Some(Err(err.to_string())),
            _ => None,
        })
        .transpose()
}

#[derive(Default)]
struct WorksheetView {
    panes: Option<(i32, i32)>,
    zoom: Option<u16>,
    position: Option<SheetPosition>,
    options: SheetViewOptions,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SheetViewOptions {
    pub hide_headings: bool,
    pub show_formulas: bool,
    pub page_break_preview: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SheetPosition {
    pub active: (i32, i32),
    pub range: GridRange,
    pub top_left: (i32, i32),
}

fn worksheet_view(xml: &str) -> Result<WorksheetView> {
    let mut view = WorksheetView::default();
    let Some((views, _)) = xml.split_once("</sheetViews>") else {
        return Ok(view);
    };
    let zoom = |tag: &BytesStart<'_>| -> Result<Option<u16>> {
        Ok(attr(tag, "zoomScale")?
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|&value| value != DEFAULT_ZOOM && (MIN_ZOOM..=MAX_ZOOM).contains(&value)))
    };
    let mut reader = Reader::from_str(views);
    reader.config_mut().expand_empty_elements = true;
    let mut top_left = None;
    let mut pane_top_left = None;
    let mut pane = None;
    let mut selections = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) if tag.local_name().as_ref() == "sheetView" => {
                view.zoom = zoom(&tag)?;
                view.options.hide_headings = matches!(
                    attr(&tag, "showRowColHeaders")?.as_deref(),
                    Some("0" | "false")
                );
                view.options.show_formulas =
                    matches!(attr(&tag, "showFormulas")?.as_deref(), Some("1" | "true"));
                view.options.page_break_preview =
                    attr(&tag, "view")?.as_deref() == Some("pageBreakPreview");
                top_left = attr(&tag, "topLeftCell")?.as_deref().and_then(coordinate);
            }
            Event::Start(tag) if tag.local_name().as_ref() == "pane" => {
                if !matches!(
                    attr(&tag, "state")?.as_deref(),
                    Some("frozen" | "frozenSplit")
                ) {
                    continue;
                }
                let count = |axis, limit| -> Result<i32> {
                    let Some(value) = attr(&tag, axis)? else {
                        return Ok(0);
                    };
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|&value| {
                            value.fract() == 0. && (0. ..f64::from(limit)).contains(&value)
                        })
                        .map(|value| value as i32)
                        .ok_or_else(|| format!("Divisão de painéis inválida em {axis}."))
                };
                view.panes = Some((count("ySplit", 1_048_576)?, count("xSplit", 16_384)?));
                pane = attr(&tag, "activePane")?;
                pane_top_left = attr(&tag, "topLeftCell")?.as_deref().and_then(coordinate);
            }
            Event::Start(tag) if tag.local_name().as_ref() == "selection" => {
                let active = attr(&tag, "activeCell")?.as_deref().and_then(coordinate);
                let refs = attr(&tag, "sqref")?;
                let areas = refs.iter().flat_map(|refs| {
                    refs.split_ascii_whitespace().filter_map(|reference| {
                        let (first, last) =
                            reference.split_once(':').unwrap_or((reference, reference));
                        Some(GridRange::between(coordinate(first)?, coordinate(last)?))
                    })
                });
                let range = match active {
                    Some((row, col)) => areas.into_iter().find(|area| area.contains(row, col)),
                    None => areas.into_iter().next(),
                };
                if let Some(active) = active.or_else(|| range.map(|area| (area.top, area.left))) {
                    selections.push((
                        attr(&tag, "pane")?,
                        active,
                        range.unwrap_or_else(|| GridRange::between(active, active)),
                    ));
                }
            }
            Event::End(tag) if tag.local_name().as_ref() == "sheetView" => break,
            Event::Eof => break,
            _ => {}
        }
    }
    let top_left = pane_top_left.or(top_left);
    let selection = selections
        .iter()
        .find(|(name, _, _)| {
            name.as_deref().unwrap_or("topLeft") == pane.as_deref().unwrap_or("topLeft")
        })
        .or_else(|| pane.is_none().then(|| selections.first()).flatten());
    if selection.is_some() || top_left.is_some() {
        let (rows, cols) = view.panes.unwrap_or_default();
        let (active, range) = selection.map_or(
            ((1, 1), GridRange::between((1, 1), (1, 1))),
            |(_, active, range)| (*active, *range),
        );
        view.position = Some(SheetPosition {
            active,
            range,
            top_left: top_left.unwrap_or((rows + 1, cols + 1)),
        });
    }
    Ok(view)
}

#[test]
fn formula_view_accepts_both_xlsx_boolean_encodings() {
    for (value, expected) in [("1", true), ("true", true), ("0", false), ("false", false)] {
        let input = format!(
            r#"<worksheet><sheetViews><sheetView workbookViewId="0" showFormulas="{value}"/></sheetViews></worksheet>"#
        );
        assert_eq!(
            worksheet_view(&input).unwrap().options.show_formulas,
            expected
        );
    }
}

fn read_xml(
    archive: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
    name: &str,
) -> Result<String> {
    let mut out = String::new();
    archive
        .by_name(name)
        .map_err(|e| e.to_string())?
        .read_to_string(&mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[derive(Default)]
struct WorkbookLayout {
    paths: HashMap<String, u32>,
    sheet_names: Vec<String>,
    print_names: Vec<(Option<u32>, String, String)>,
    date_1904: bool,
    structure_locked: bool,
    active_tab: Option<u32>,
    tab_ratio: Option<u16>,
    first_sheet: Option<u32>,
    use_formula_cache: bool,
    calculation_mode: ironcalc::base::CalculationMode,
    calculation_pending: Option<bool>,
    calculate_on_save: Option<bool>,
}

fn workbook_layout(
    archive: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
) -> Result<WorkbookLayout> {
    let relationships = read_xml(archive, "xl/_rels/workbook.xml.rels")?;
    let mut rels = Reader::from_str(&relationships);
    let mut targets = HashMap::new();
    loop {
        match rels.read_event().map_err(|e| e.to_string())? {
            Event::Empty(tag) | Event::Start(tag)
                if tag.local_name().as_ref() == "Relationship" =>
            {
                if attr(&tag, "Type")?.is_some_and(|kind| kind.ends_with("/worksheet")) {
                    let id = attr(&tag, "Id")?.ok_or("Relacionamento sem ID.")?;
                    let target = attr(&tag, "Target")?.ok_or("Planilha sem caminho.")?;
                    let path = target
                        .strip_prefix('/')
                        .map_or_else(|| format!("xl/{target}"), str::to_owned);
                    targets.insert(id, path);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let workbook = read_xml(archive, "xl/workbook.xml")?;
    let mut reader = Reader::from_str(&workbook);
    let mut layout = WorkbookLayout::default();
    let mut sheet = 0;
    let mut workbook_view_seen = false;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Empty(tag) | Event::Start(tag) if tag.local_name().as_ref() == "workbookPr" => {
                layout.date_1904 = attr(&tag, "date1904")?.is_some_and(|v| v == "1" || v == "true");
            }
            Event::Empty(tag) | Event::Start(tag) if tag.local_name().as_ref() == "calcPr" => {
                use ironcalc::base::CalculationMode;
                layout.calculation_mode = match attr(&tag, "calcMode")?.as_deref() {
                    Some("manual") => CalculationMode::Manual,
                    Some("autoNoTable") => CalculationMode::Partial,
                    _ => CalculationMode::Automatic,
                };
                layout.calculate_on_save =
                    attr(&tag, "calcOnSave")?.map(|value| value == "1" || value == "true");
                let enabled = |key| {
                    attr(&tag, key).map(|value| value.is_some_and(|v| v == "1" || v == "true"))
                };
                layout.calculation_pending = match attr(&tag, "calcCompleted")?.as_deref() {
                    Some("0" | "false") => Some(true),
                    Some("1" | "true") => Some(false),
                    _ => None,
                };
                layout.use_formula_cache = attr(&tag, "calcId")?
                    .and_then(|v| v.parse::<u32>().ok())
                    .is_some_and(|id| id > 0)
                    && !enabled("fullCalcOnLoad")?
                    && !enabled("forceFullCalc")?
                    && layout.calculation_pending != Some(true);
            }
            Event::Empty(tag) | Event::Start(tag)
                if tag.local_name().as_ref() == "workbookProtection" =>
            {
                layout.structure_locked =
                    attr(&tag, "lockStructure")?.is_some_and(|v| v == "1" || v == "true");
            }
            Event::Empty(tag) | Event::Start(tag)
                if !workbook_view_seen && tag.local_name().as_ref() == "workbookView" =>
            {
                workbook_view_seen = true;
                layout.active_tab = attr(&tag, "activeTab")?.and_then(|v| v.parse().ok());
                layout.tab_ratio = attr(&tag, "tabRatio")?
                    .and_then(|v| v.parse::<u16>().ok())
                    .filter(|ratio| *ratio <= 1000);
                layout.first_sheet = attr(&tag, "firstSheet")?.and_then(|v| v.parse().ok());
            }
            Event::Empty(tag) | Event::Start(tag) if tag.local_name().as_ref() == "sheet" => {
                let id = attr(&tag, "r:id")?.ok_or("Planilha sem relacionamento OOXML.")?;
                if let Some(target) = targets.get(&id) {
                    layout
                        .sheet_names
                        .push(attr(&tag, "name")?.ok_or("Aba sem nome.")?);
                    layout.paths.insert(target.clone(), sheet);
                    sheet += 1;
                }
            }
            Event::Start(tag) if tag.local_name().as_ref() == "definedName" => {
                let name = attr(&tag, "name")?.ok_or("Nome definido ausente.")?;
                if is_print_name(&name) {
                    let index = attr(&tag, "localSheetId")?.and_then(|index| index.parse().ok());
                    let raw = reader.read_text(tag.name()).map_err(|e| e.to_string())?;
                    let formula = quick_xml::escape::unescape(&raw).map_err(|e| e.to_string())?;
                    layout.print_names.push((index, name, formula.into_owned()));
                }
            }
            Event::Eof => return Ok(layout),
            _ => {}
        }
    }
}

pub(crate) fn coordinate(reference: &str) -> Option<(i32, i32)> {
    let reference = reference.replace('$', "");
    let index = reference.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = reference.split_at(index);
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let column = column_to_number(letters).ok()?;
    let row = digits.parse::<i32>().ok()?;
    ((1..=1_048_576).contains(&row) && (1..=16_384).contains(&column)).then_some((row, column))
}

fn parse_filter(xml: &str) -> Result<Option<SavedFilter>> {
    Ok(find_filter(xml)?.map(|(filter, _)| filter))
}

fn find_filter(xml: &str) -> Result<Option<(SavedFilter, std::ops::Range<usize>)>> {
    if !xml.contains("autoFilter") {
        return Ok(None);
    }
    let mut reader = Reader::from_str(xml);
    let (start, mut end, tag, empty) = loop {
        let start = reader.buffer_position() as usize;
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) if tag.local_name().as_ref() == "sheetData" => {
                reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
            }
            Event::Start(tag) if tag.name().as_ref() == "autoFilter" => {
                break (start, 0, tag, false);
            }
            Event::Empty(tag) if tag.name().as_ref() == "autoFilter" => {
                break (start, reader.buffer_position() as usize, tag, true);
            }
            Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == "autoFilter" => {
                return Err("Filtro com prefixo de namespace.".into());
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    };
    let children = reader.buffer_position() as usize;
    let reference = attr(&tag, "ref")?.ok_or("Filtro sem intervalo.")?;
    let (first, last) = reference
        .split_once(':')
        .unwrap_or((&reference, &reference));
    let ((top, left), (bottom, right)) = coordinate(first)
        .zip(coordinate(last))
        .ok_or("Intervalo do filtro inválido.")?;
    if bottom < top || right < left {
        return Err("Intervalo do filtro invertido.".into());
    }
    let mut column = None;
    let mut criteria = BTreeMap::<i32, PendingCriterion>::new();
    let mut current_column = None;
    let mut recognized = true;
    let mut embedded_sort = None;
    while !empty && end == 0 {
        let offset = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| e.to_string())?;
        if let Event::Start(tag) | Event::Empty(tag) = &event
            && tag.name().as_ref() == "sortState"
        {
            if embedded_sort.is_some() {
                return Err("Há duas classificações na mesma área.".into());
            }
            if matches!(&event, Event::Start(_)) {
                reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
            }
            embedded_sort = Some(offset..reader.buffer_position() as usize);
            continue;
        }
        if let Event::Start(tag) = &event
            && tag.name().as_ref() == "extLst"
        {
            reader
                .read_to_end(tag.name())
                .map_err(|error| error.to_string())?;
            let selection = read_rich_date_filter(&xml[offset..reader.buffer_position() as usize])?;
            let current = criteria
                .get_mut(&current_column.ok_or("Extensão de filtro sem coluna.")?)
                .ok_or("Coluna da extensão de filtro ausente.")?;
            match current {
                PendingCriterion::Empty => *current = PendingCriterion::Values(selection),
                PendingCriterion::Values(existing) if existing == &selection => {}
                _ => return Err("A extensão de datas tem critérios concorrentes.".into()),
            }
            continue;
        }
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name();
                let known = matches!(
                    name.as_ref(),
                    "filterColumn"
                        | "filters"
                        | "filter"
                        | "dateGroupItem"
                        | "customFilters"
                        | "customFilter"
                        | "top10"
                        | "colorFilter"
                        | "iconFilter"
                        | "dynamicFilter"
                );
                if !known
                    || tag
                        .attributes()
                        .any(|a| !a.is_ok_and(|a| !a.key.as_ref().contains(':')))
                {
                    return Err(
                        "O filtro contém critérios estendidos ou estado de classificação.".into(),
                    );
                }
                if name.as_ref() == "filterColumn" {
                    let offset = attr(&tag, "colId")?
                        .and_then(|s| s.parse::<i32>().ok())
                        .filter(|offset| (0..=right - left).contains(offset))
                        .ok_or("Coluna de filtro inválida.")?;
                    let target = left + offset;
                    if criteria.insert(target, PendingCriterion::Empty).is_some() {
                        return Err("O filtro tem duas definições para uma coluna.".into());
                    }
                    column.get_or_insert(target);
                    current_column = Some(target);
                    continue;
                }
                let current = criteria
                    .get_mut(&current_column.ok_or("Filtro sem coluna.")?)
                    .ok_or("Coluna do filtro ausente.")?;
                match (name.as_ref(), current) {
                    ("iconFilter", current @ PendingCriterion::Empty) => {
                        let set = attr(&tag, "iconSet")?;
                        let set =
                            ExcelIconSet::from_name(set.as_deref().unwrap_or("3TrafficLights1"));
                        let id = attr(&tag, "iconId")?;
                        let index = id.as_ref().map(|text| text.parse::<u8>()).transpose();
                        if let Some(icon) = set
                            .zip(index.ok())
                            .and_then(|(set, index)| IconFilter::new(set, index))
                        {
                            *current = PendingCriterion::Icon(icon);
                        } else {
                            recognized = false;
                        }
                    }
                    ("colorFilter", current @ PendingCriterion::Empty) => {
                        let id = attr(&tag, "dxfId")?.and_then(|text| text.parse::<u32>().ok());
                        let kind = match attr(&tag, "cellColor")?.as_deref() {
                            None | Some("true" | "1") => Some(ColorFilterKind::Fill),
                            Some("false" | "0") => Some(ColorFilterKind::Font),
                            _ => None,
                        };
                        if let Some((id, kind)) = id.zip(kind) {
                            *current = PendingCriterion::Color(kind, id);
                        } else {
                            recognized = false;
                        }
                    }
                    ("dynamicFilter", current @ PendingCriterion::Empty) => {
                        if let Some(filter) = PendingCriterion::parse_dynamic(&tag)? {
                            *current = filter;
                        } else {
                            recognized = false;
                        }
                    }
                    ("top10", current @ PendingCriterion::Empty) => {
                        let amount = attr(&tag, "val")?.and_then(|text| text.parse::<f64>().ok());
                        let top = match attr(&tag, "top")?.as_deref() {
                            None | Some("true" | "1") => Some(true),
                            Some("false" | "0") => Some(false),
                            _ => None,
                        };
                        let percent = match attr(&tag, "percent")?.as_deref() {
                            None | Some("false" | "0") => Some(false),
                            Some("true" | "1") => Some(true),
                            _ => None,
                        };
                        let cutoff = attr(&tag, "filterVal")?;
                        let cutoff_value = cutoff
                            .as_ref()
                            .and_then(|text| text.parse::<f64>().ok())
                            .filter(|value| value.is_finite());
                        let rank =
                            amount
                                .zip(top)
                                .zip(percent)
                                .and_then(|((amount, top), percent)| {
                                    RankFilter {
                                        top,
                                        percent,
                                        amount,
                                    }
                                    .validate()
                                    .ok()
                                });
                        if let Some(rank) =
                            rank.filter(|_| cutoff.is_none() || cutoff_value.is_some())
                        {
                            *current =
                                PendingCriterion::Rank(rank, Some(cutoff_value.unwrap_or(0.)));
                        } else {
                            recognized = false;
                        }
                    }
                    ("filters", current @ PendingCriterion::Empty) => {
                        let mut selection = FilterSelection::default();
                        if is_true_attr(&tag, "blank")? {
                            selection.values.push(String::new());
                        }
                        recognized &= gregorian_filter(&tag)?;
                        *current = PendingCriterion::Values(selection);
                    }
                    ("filter", PendingCriterion::Values(selection)) => {
                        if let Some(value) = attr(&tag, "val")? {
                            selection.values.push(value);
                        } else {
                            recognized = false;
                        }
                    }
                    ("dateGroupItem", PendingCriterion::Values(selection)) => {
                        if let Some(group) = parse_date_group(&tag)? {
                            selection.dates.push(group);
                        } else {
                            recognized = false;
                        }
                    }
                    ("customFilters", current @ PendingCriterion::Empty) => {
                        let and = attr(&tag, "and")?.is_some_and(|v| v == "1" || v == "true");
                        *current = PendingCriterion::Comparison {
                            and,
                            bounds: Vec::new(),
                        };
                    }
                    ("customFilter", PendingCriterion::Comparison { bounds, .. }) => {
                        if let Some(bound) = CustomBound::parse(&tag)? {
                            bounds.push(bound);
                        } else {
                            recognized = false;
                        }
                    }
                    _ => recognized = false,
                }
            }
            Event::End(tag) if tag.name().as_ref() == "autoFilter" => {
                end = reader.buffer_position() as usize
            }
            Event::End(tag) if tag.name().as_ref() == "filterColumn" => current_column = None,
            Event::Eof => return Err("O filtro não foi fechado.".into()),
            _ => {}
        }
    }
    let mut saved_xml = format!(
        r#"<autoFilter ref="{}{}:{}{}""#,
        number_to_column(left).unwrap(),
        top,
        number_to_column(right).unwrap(),
        bottom
    );
    if empty {
        saved_xml.push_str("/>");
    } else {
        saved_xml.push('>');
        if let Some(sort) = embedded_sort {
            saved_xml.push_str(&xml[children..sort.start]);
            saved_xml.push_str(&xml[sort.end..end]);
        } else {
            saved_xml.push_str(&xml[children..end]);
        }
    }
    Ok(Some((
        SavedFilter {
            top,
            bottom,
            left,
            right,
            column,
            criteria: if recognized && !criteria.is_empty() {
                criteria
                    .into_iter()
                    .map(|(col, entry)| Some((col, entry.finish()?)))
                    .collect()
            } else {
                None
            },
            advanced: None,
            xml: saved_xml,
        },
        start..end,
    )))
}

fn find_sort(xml: &str) -> Result<Option<(SavedSort, std::ops::Range<usize>)>> {
    if !xml.contains("sortState") {
        return Ok(None);
    }
    fn simple_attributes(tag: &BytesStart<'_>, names: &[&[u8]]) -> bool {
        tag.attributes().all(|attribute| {
            attribute.is_ok_and(|attribute| {
                let key = attribute.key.as_ref().as_bytes();
                names.contains(&key) || key.starts_with(b"xmlns:")
            })
        })
    }
    let mut reader = Reader::from_str(xml);
    let mut start = None;
    let mut saved = None;
    let mut fields = 0;
    loop {
        let offset = reader.buffer_position() as usize;
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) if tag.local_name().as_ref() == "sheetData" => {
                reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
            }
            Event::Start(tag) if tag.name().as_ref() == "sortState" => {
                if saved.is_some()
                    || start.is_some()
                    || attr(&tag, "ref")?.is_none()
                    || !simple_attributes(
                        &tag,
                        &[b"ref", b"caseSensitive", b"sortMethod", b"columnSort"],
                    )
                {
                    return Err("A área tem um estado de classificação avançado.".into());
                }
                start = Some(offset);
            }
            Event::Empty(tag) if tag.name().as_ref() == "sortCondition" && start.is_some() => {
                if !simple_attributes(
                    &tag,
                    &[
                        b"ref",
                        b"descending",
                        b"sortBy",
                        b"dxfId",
                        b"iconSet",
                        b"iconId",
                    ],
                ) || attr(&tag, "ref")?.is_none()
                    || sort_order(&tag).is_err()
                {
                    return Err("A área usa um critério de classificação avançado.".into());
                }
                fields += 1;
            }
            Event::End(tag) if tag.name().as_ref() == "sortState" => {
                let start = start.take().ok_or("Classificação sem início.")?;
                let end = reader.buffer_position() as usize;
                if fields != 0 {
                    saved = Some((SavedSort(xml[start..end].to_owned()), start..end));
                }
            }
            Event::Eof => return Ok(saved),
            Event::Start(_) | Event::Empty(_) if start.is_some() => {
                return Err("A área usa um critério de classificação avançado.".into());
            }
            _ => {}
        }
    }
}

fn table_root(xml: &str) -> Result<(BytesStart<'_>, usize)> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) if tag.name().as_ref() == "table" => {
                return Ok((tag, reader.buffer_position() as usize));
            }
            Event::Eof => return Err("Arquivo OOXML sem elemento table.".into()),
            _ => {}
        }
    }
}

impl SavedTable {
    pub(crate) fn column_xml(&self) -> &str {
        &self.xml
    }

    pub(crate) fn append_columns(
        &mut self,
        count: usize,
        columns: &[TableColumn],
        formulas: &[(Option<String>, Option<String>)],
    ) -> Result<()> {
        let mut reader = Reader::from_str(&self.xml);
        let (header, end) = loop {
            let start = reader.buffer_position() as usize;
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag) if tag.local_name().as_ref() == "tableColumns" => {
                    let value = count.to_string();
                    let mut replacement = BytesStart::new(tag.name().as_ref().to_owned());
                    for attribute in tag.attributes() {
                        let attribute = attribute.map_err(|e| e.to_string())?;
                        if attribute.key.as_ref() != "count" {
                            replacement.push_attribute(attribute);
                        }
                    }
                    replacement.push_attribute(("count", value.as_str()));
                    let mut writer = quick_xml::Writer::new(Vec::new());
                    writer
                        .write_event(Event::Start(replacement))
                        .map_err(|e| e.to_string())?;
                    let header = start..reader.buffer_position() as usize;
                    let body = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    break ((header, writer.into_inner()), body.end as usize);
                }
                Event::Eof => return Err("Tabela sem definição das colunas.".into()),
                _ => {}
            }
        };
        let escape = |value: &str| {
            quick_xml::escape::escape(value)
                .replace('\t', "&#9;")
                .replace('\n', "&#10;")
                .replace('\r', "&#13;")
        };
        let mut added = String::new();
        for (column, (calculated, total)) in columns.iter().zip(formulas) {
            let name = escape(&column.name);
            write!(added, r#"<tableColumn id="{}" name="{name}""#, column.id).unwrap();
            if let Some(label) = &column.totals_row_label {
                write!(added, r#" totalsRowLabel="{}""#, escape(label)).unwrap();
            }
            if let Some(function) = &column.totals_row_function {
                write!(added, r#" totalsRowFunction="{}""#, escape(function)).unwrap();
            }
            if calculated.is_none() && total.is_none() {
                added.push_str("/>");
                continue;
            }
            added.push('>');
            for (tag, formula) in [
                ("calculatedColumnFormula", calculated),
                ("totalsRowFormula", total),
            ] {
                if let Some(formula) = formula {
                    write!(
                        added,
                        "<{tag}>{}</{tag}>",
                        quick_xml::escape::escape(formula)
                    )
                    .unwrap();
                }
            }
            added.push_str("</tableColumn>");
        }
        self.xml.insert_str(end, &added);
        self.xml.replace_range(
            header.0,
            &String::from_utf8(header.1).map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    pub(crate) fn total_settings(
        &self,
        width: usize,
    ) -> Result<Option<Vec<crate::book::TotalSetting>>> {
        use crate::book::{TotalFunction, TotalSetting};
        let mut reader = Reader::from_str(&self.xml);
        let mut values = Vec::with_capacity(width);
        let mut specified = false;
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag) | Event::Empty(tag)
                    if tag.local_name().as_ref() == "tableColumn" =>
                {
                    let kind = attr(&tag, "totalsRowFunction")?;
                    let label = attr(&tag, "totalsRowLabel")?;
                    specified |= kind.is_some() || label.is_some();
                    let value = if let Some(label) = label {
                        TotalSetting::Label(label)
                    } else if let Some(function) = kind.as_deref().and_then(TotalFunction::from_xml)
                    {
                        if function == TotalFunction::None {
                            TotalSetting::Blank
                        } else {
                            TotalSetting::Function(function)
                        }
                    } else {
                        TotalSetting::Blank
                    };
                    values.push(value);
                }
                Event::Start(tag) if tag.local_name().as_ref() == "totalsRowFormula" => {
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    let raw = &self.xml[span.start as usize..span.end as usize];
                    let formula = quick_xml::escape::unescape(raw).map_err(|e| e.to_string())?;
                    *values.last_mut().ok_or("Fórmula de totais sem coluna.")? =
                        TotalSetting::Formula(formula.into_owned());
                    specified = true;
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if values.len() != width {
            return Err("O número de colunas da tabela diverge dos metadados.".into());
        }
        Ok(specified.then_some(values))
    }

    pub(crate) fn replace_total_settings(
        &mut self,
        settings: &[crate::book::TotalSetting],
    ) -> Result<()> {
        use crate::book::TotalSetting;
        use quick_xml::events::{BytesEnd, BytesText};
        fn write_formula(
            writer: &mut quick_xml::Writer<Vec<u8>>,
            formula: &str,
        ) -> std::io::Result<()> {
            writer.write_event(Event::Start(BytesStart::new("totalsRowFormula")))?;
            writer.write_event(Event::Text(BytesText::new(formula)))?;
            writer.write_event(Event::End(BytesEnd::new("totalsRowFormula")))
        }
        let mut reader = Reader::from_str(&self.xml);
        let mut writer = quick_xml::Writer::new(Vec::with_capacity(self.xml.len()));
        let mut index = 0;
        let mut pending = None;
        let all_blank = settings.iter().all(|value| *value == TotalSetting::Blank);
        loop {
            let event = reader.read_event().map_err(|e| e.to_string())?;
            if let Event::Start(tag) | Event::Empty(tag) = &event
                && tag.local_name().as_ref() == "tableColumn"
            {
                let setting = settings.get(index).ok_or("Coluna de tabela ausente.")?;
                index += 1;
                let mut updated = tag.clone();
                updated.clear_attributes();
                for attribute in tag.attributes() {
                    let attribute = attribute.map_err(|e| e.to_string())?;
                    if !matches!(
                        attribute.key.as_ref(),
                        "totalsRowLabel" | "totalsRowFunction"
                    ) {
                        updated.push_attribute(attribute);
                    }
                }
                match setting {
                    TotalSetting::Label(value) => {
                        updated.push_attribute(("totalsRowLabel", value.as_str()))
                    }
                    TotalSetting::Function(choice) => {
                        updated.push_attribute(("totalsRowFunction", choice.xml()))
                    }
                    TotalSetting::Formula(value) => {
                        updated.push_attribute(("totalsRowFunction", "custom"));
                        pending = Some(value.as_str());
                    }
                    TotalSetting::Blank if all_blank && index == 1 => {
                        updated.push_attribute(("totalsRowFunction", "none"))
                    }
                    TotalSetting::Blank => {}
                }
                let result = if matches!(event, Event::Empty(_)) {
                    if let Some(formula) = pending.take() {
                        let end = tag.to_end();
                        writer
                            .write_event(Event::Start(updated))
                            .and_then(|()| write_formula(&mut writer, formula))
                            .and_then(|()| writer.write_event(Event::End(end)))
                    } else {
                        writer.write_event(Event::Empty(updated))
                    }
                } else {
                    writer.write_event(Event::Start(updated))
                };
                result.map_err(|e| e.to_string())?;
                continue;
            }
            match event {
                Event::Start(tag) if tag.local_name().as_ref() == "totalsRowFormula" => {
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                }
                Event::Empty(tag) if tag.local_name().as_ref() == "totalsRowFormula" => {}
                Event::End(tag) if tag.local_name().as_ref() == "tableColumn" => {
                    if let Some(formula) = pending.take() {
                        write_formula(&mut writer, formula).map_err(|e| e.to_string())?;
                    }
                    writer
                        .write_event(Event::End(tag))
                        .map_err(|e| e.to_string())?;
                }
                Event::Eof => break,
                event => writer.write_event(event).map_err(|e| e.to_string())?,
            }
        }
        if index != settings.len() {
            return Err("O número de colunas da tabela diverge dos totais.".into());
        }
        self.xml = String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(crate) fn map_column_formulas(
        &self,
        mut map: impl FnMut(usize, TableFormulaKind, &str) -> Result<Option<String>>,
    ) -> Result<Option<String>> {
        if !self.xml.contains("calculatedColumnFormula") && !self.xml.contains("totalsRowFormula") {
            return Ok(None);
        }
        let mut reader = Reader::from_str(&self.xml);
        let mut column_count = 0_usize;
        let mut replacements = Vec::new();
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag) | Event::Empty(tag)
                    if tag.local_name().as_ref() == "tableColumn" =>
                {
                    column_count += 1;
                }
                Event::Start(tag)
                    if matches!(
                        tag.local_name().as_ref(),
                        "calculatedColumnFormula" | "totalsRowFormula"
                    ) =>
                {
                    let kind = if tag.local_name().as_ref() == "totalsRowFormula" {
                        TableFormulaKind::Totals
                    } else {
                        TableFormulaKind::Calculated
                    };
                    let column = column_count
                        .checked_sub(1)
                        .ok_or("Fórmula sem coluna de tabela.")?;
                    if attr(&tag, "array")?.is_some_and(|value| value == "1" || value == "true") {
                        return Err(
                            "A operação exige totais e colunas calculadas com fórmulas escalares."
                                .into(),
                        );
                    }
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    let range = span.start as usize..span.end as usize;
                    let raw = &self.xml[range.clone()];
                    let formula = quick_xml::escape::unescape(raw).map_err(|e| e.to_string())?;
                    if let Some(replacement) = map(column, kind, &formula)? {
                        replacements.push((range, replacement));
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if replacements.is_empty() {
            return Ok(None);
        }
        let mut xml = self.xml.clone();
        for (range, formula) in replacements.into_iter().rev() {
            xml.replace_range(range, &quick_xml::escape::escape(&formula));
        }
        Ok(Some(xml))
    }

    pub(crate) fn swap_column_formulas(&mut self, alternate_xml: &mut String) {
        std::mem::swap(&mut self.xml, alternate_xml);
    }

    pub(crate) fn new(
        table: &Table,
        area: GridRange,
        filter: Option<SavedFilter>,
        empty: bool,
    ) -> Result<Self> {
        let escape = |value: &str| {
            quick_xml::escape::escape(value)
                .replace('\t', "&#9;")
                .replace('\n', "&#10;")
                .replace('\r', "&#13;")
        };
        let name = escape(&table.name);
        let reference = &table.reference;
        let mut xml = format!(
            r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="{name}" displayName="{name}" ref="{reference}" totalsRowShown="0">"#
        );
        let filter = match filter {
            Some(filter) => filter,
            None => SavedFilter::for_criteria(
                area.top,
                area.bottom,
                area.left,
                area.right,
                Default::default(),
            )?,
        };
        xml.push_str(&filter.xml);
        xml.push_str(&format!(
            r#"<tableColumns count="{}">"#,
            table.columns.len()
        ));
        for column in &table.columns {
            let name = escape(&column.name);
            xml.push_str(&format!(
                r#"<tableColumn id="{}" name="{name}"/>"#,
                column.id
            ));
        }
        xml.push_str(r#"</tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#);
        Ok(Self {
            xml,
            filter: Some(filter),
            sort: None,
            empty,
        })
    }

    fn render(&self, reference: &str, visible_totals: u32, id: usize) -> Result<String> {
        let (root, body) = table_root(&self.xml)?;
        let declared = attr(&root, "ref")?.ok_or("Tabela sem intervalo.")?;
        let was_empty = attr(&root, "insertRow")?.is_some_and(|v| v == "1" || v == "true");
        let mut xml = self.xml.clone();
        if let Some(filter) = &self.filter {
            if let Some((_, range)) = find_filter(&xml)? {
                xml.replace_range(range, &filter.xml);
            } else {
                xml.insert_str(body, &filter.xml);
            }
        } else if let Some(start) = xml[body..].find("<autoFilter") {
            let start = body + start;
            let (_, range) = find_filter(&xml)?.ok_or("Definição do filtro da tabela ausente.")?;
            if range.start != start {
                return Err("AutoFiltro inválido.".into());
            }
            xml.replace_range(range, "");
        }
        if let Some((_, range)) = find_sort(&xml)? {
            xml.replace_range(range, self.sort.as_ref().map_or("", |sort| &sort.0));
        } else if let Some(sort) = &self.sort {
            let offset = xml.find("<tableColumns").ok_or("Tabela sem colunas.")?;
            xml.insert_str(offset, &sort.0);
        }
        let id = id.to_string();
        let previous_id = attr(&root, "id")?;
        let previous_totals = attr(&root, "totalsRowCount")?
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0);
        if declared != reference
            || was_empty != self.empty
            || previous_id.as_deref() != Some(id.as_str())
            || previous_totals != visible_totals
        {
            let mut updated = BytesStart::new("table");
            updated.push_attribute(("id", id.as_str()));
            for field in root.attributes() {
                let field = field.map_err(|e| e.to_string())?;
                if field.key.as_ref() == "ref" {
                    updated.push_attribute(("ref", reference));
                } else if !matches!(field.key.as_ref(), "insertRow" | "id")
                    && (previous_totals == visible_totals
                        || !matches!(field.key.as_ref(), "totalsRowCount" | "totalsRowShown"))
                {
                    updated.push_attribute(field);
                }
            }
            if self.empty {
                updated.push_attribute(("insertRow", "1"));
            }
            if previous_totals != visible_totals {
                if visible_totals == 0 {
                    updated.push_attribute(("totalsRowShown", "0"));
                } else {
                    let count = visible_totals.to_string();
                    updated.push_attribute(("totalsRowCount", count.as_str()));
                }
            }
            let start = xml[..body].rfind("<table").ok_or("Tabela sem início.")?;
            let mut writer = quick_xml::Writer::new(Vec::new());
            writer
                .write_event(Event::Start(updated))
                .map_err(|e| e.to_string())?;
            let updated = String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())?;
            xml.replace_range(start..body, &updated);
        }
        Ok(xml)
    }
}

pub(crate) fn inspect(
    archive: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
    worksheet_metadata: &HashMap<String, String>,
) -> Result<WorkbookFilterParts> {
    let layout = workbook_layout(archive)?;
    let mut parts = WorkbookFilterParts {
        active_tab: layout.active_tab,
        tab_ratio: layout.tab_ratio,
        first_sheet: layout.first_sheet,
        use_formula_cache: layout.use_formula_cache,
        calculation_mode: layout.calculation_mode,
        calculation_pending: layout.calculation_pending,
        calculate_on_save: layout.calculate_on_save,
        ..Default::default()
    };
    if layout.date_1904 {
        parts
            .limitations
            .push("pasta que usa o sistema de datas de 1904".into());
    }
    if layout.structure_locked {
        parts
            .limitations
            .push("pasta com estrutura protegida".into());
    }
    let names = archive
        .file_names()
        .map(|name| name.map(std::borrow::Cow::into_owned))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let mut print_parts = Vec::new();
    match PackageMetadata::read(archive, &names) {
        Ok(metadata) => parts.package_metadata = metadata,
        Err(error) => parts
            .limitations
            .push(format!("metadados personalizados ({error})")),
    }
    let mut linked_print_parts = std::collections::HashSet::new();
    for name in names {
        if let Some(&sheet) = layout.paths.get(&name) {
            let xml = worksheet_metadata
                .get(&name)
                .ok_or_else(|| format!("Metadados da planilha ausentes. {name}"))?;
            if parts.use_formula_cache && xml.contains("sheetCalcPr") {
                parts.use_formula_cache = !sheet_requires_recalculation(xml)?;
            }
            match worksheet_view(xml) {
                Ok(view) => {
                    if let Some(panes) = view.panes {
                        parts.frozen_panes.insert(sheet, panes);
                    }
                    if let Some(zoom) = view.zoom {
                        parts.zoom_scales.insert(sheet, zoom);
                    }
                    if let Some(position) = view.position {
                        parts.sheet_positions.insert(sheet, position);
                    }
                    if view.options != SheetViewOptions::default() {
                        parts.view_options.insert(sheet, view.options);
                    }
                }
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
            match SavedPrintLayout::read(archive, &name, xml) {
                Ok(Some((print_layout, source))) => {
                    parts.print_layouts.insert(sheet, print_layout);
                    if let Some(source) = source {
                        linked_print_parts.insert(source);
                    }
                }
                Ok(None) => {}
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
            match watches::read(xml) {
                Ok(watches) if !watches.is_empty() => {
                    parts.watches.insert(sheet, watches);
                }
                Ok(_) => {}
                Err(error) => parts.limitations.push(format!("{name} ({error})")),
            }
            match IgnoredErrors::read(xml) {
                Ok(errors) if !errors.is_empty() => {
                    parts.ignored_errors.insert(sheet, errors);
                }
                Ok(_) => {}
                Err(error) => parts.limitations.push(format!("{name} ({error})")),
            }
            for tag in ["sheetProtection", "drawing"] {
                if xml.contains(&format!("<{tag}")) {
                    parts.limitations.push(format!("{name} ({tag})"));
                }
            }
            match DataValidations::read(xml) {
                Ok(Some(validation)) => {
                    parts.data_validations.insert(sheet, validation);
                }
                Ok(None) => {}
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
            match ScenarioSet::read(xml) {
                Ok(Some(set)) if !set.entries.is_empty() => {
                    parts.scenarios.insert(sheet, set);
                }
                Ok(_) => {}
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
            match parse_filter(xml) {
                Ok(Some(filter)) => {
                    parts.sheets.insert(sheet, filter);
                }
                Ok(None) => {}
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
            match find_sort(xml) {
                Ok(Some((sort, _))) => {
                    parts.sorts.insert(sheet, sort);
                }
                Ok(None) => {}
                Err(e) => parts.limitations.push(format!("{name} ({e})")),
            }
        } else if name.starts_with("xl/tables/table") && name.ends_with(".xml") {
            let xml = read_xml(archive, &name)?;
            match (table_root(&xml), find_filter(&xml), find_sort(&xml)) {
                (Ok((root, _)), Ok(filter), Ok(sort)) => {
                    let table_name = attr(&root, "name")?.ok_or("Tabela sem nome.")?;
                    let empty = attr(&root, "insertRow")?.is_some_and(|v| v == "1" || v == "true");
                    let table_extensions = match &filter {
                        Some((_, span)) => {
                            xml[..span.start].contains("<extLst")
                                || xml[span.end..].contains("<extLst")
                        }
                        None => xml.contains("<extLst"),
                    };
                    if table_extensions || xml.contains("connectionId=") {
                        parts
                            .limitations
                            .push(format!("{name} (extensões ou dados externos da tabela)"));
                    }
                    parts.tables.insert(
                        table_name,
                        SavedTable {
                            xml,
                            filter: filter.map(|(filter, _)| filter),
                            sort: sort.map(|(sort, _)| sort),
                            empty,
                        },
                    );
                }
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                    parts.limitations.push(format!("{name} ({e})"))
                }
            }
        } else if name.starts_with("xl/printerSettings/") && name.ends_with(".bin") {
            print_parts.push(name);
        } else if !PackageMetadata::preserves(&name) {
            let allowed = matches!(
                name.as_str(),
                "[Content_Types].xml"
                    | "_rels/.rels"
                    | "xl/workbook.xml"
                    | "xl/_rels/workbook.xml.rels"
                    | "xl/styles.xml"
                    | "xl/sharedStrings.xml"
                    | "xl/calcChain.xml"
                    | "xl/metadata.xml"
                    | "docProps/app.xml"
                    | "docProps/core.xml"
                    | "xl/theme/theme1.xml"
            ) || name.starts_with("xl/worksheets/_rels/sheet")
                && name.ends_with(".xml.rels");
            if !allowed && !name.ends_with('/') {
                parts.limitations.push(name);
            }
        }
    }
    parts.limitations.extend(
        print_parts
            .into_iter()
            .filter(|part| !linked_print_parts.contains(part)),
    );
    for (index, name, formula) in layout.print_names {
        let Some((index, sheet)) = index.and_then(|index| {
            layout
                .sheet_names
                .get(index as usize)
                .map(|sheet| (index, sheet))
        }) else {
            parts
                .limitations
                .push("Intervalo de impressão sem aba.".into());
            continue;
        };
        let print = parts.print_layouts.entry(index).or_default();
        if let Err(error) = print.ranges.read(&name, &formula, sheet) {
            parts.limitations.push(format!("{} ({error})", sheet));
        }
    }
    Ok(parts)
}

fn sheet_requires_recalculation(xml: &str) -> Result<bool> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Empty(tag) | Event::Start(tag) if tag.local_name().as_ref() == "sheetCalcPr" => {
                return Ok(attr(&tag, "fullCalcOnLoad")?.is_some_and(|v| v == "1" || v == "true"));
            }
            Event::Eof => return Ok(false),
            _ => {}
        }
    }
}

pub(crate) fn write_workbook_with_parts(
    source: &Model,
    dest: File,
    filters: &HashMap<u32, SavedFilter>,
    sorts: &HashMap<u32, SavedSort>,
    print_layouts: &HashMap<u32, SavedPrintLayout>,
    data_validations: &HashMap<u32, DataValidations>,
    (scenarios, watches, ignored_errors): (
        &HashMap<u32, ScenarioSet>,
        &HashMap<u32, WatchCells>,
        &HashMap<u32, IgnoredErrors>,
    ),
    (zoom_scales, sheet_positions): (&HashMap<u32, u16>, &HashMap<u32, SheetPosition>),
    view_options: &HashMap<u32, SheetViewOptions>,
    table_parts: &HashMap<String, SavedTable>,
    tables: &HashMap<String, Table>,
    worksheets: &[Worksheet],
    visible_totals: &HashMap<String, Vec<crate::book::TotalSetting>>,
    (first_visible, active): (u32, u32),
    (tab_ratio, first_sheet): (u16, Option<u32>),
    (package_metadata, calculate_on_save): (&PackageMetadata, bool),
    mut sheet_written: impl FnMut(),
) -> Result<File> {
    let mut dest = ZipWriter::new(dest);
    let mut fill_filters = HashSet::new();
    let mut automatic_font_filters = HashSet::new();
    let color_filters = filters
        .values()
        .chain(table_parts.values().filter_map(|part| part.filter.as_ref()))
        .filter_map(|filter| filter.criteria.as_ref())
        .flat_map(|rules| rules.values())
        .filter_map(|rule| match rule {
            Criterion::Color(kind, id) => Some((*kind, *id)),
            _ => None,
        });
    let color_sorts = sorts
        .values()
        .chain(table_parts.values().filter_map(|part| part.sort.as_ref()))
        .flat_map(SavedSort::color_formats);
    for (kind, id) in color_filters.chain(color_sorts) {
        match kind {
            ColorFilterKind::Fill => {
                fill_filters.insert(id as usize);
            }
            ColorFilterKind::Font
                if source
                    .workbook
                    .styles
                    .dxfs
                    .get(id as usize)
                    .is_some_and(|dxf| {
                        dxf.font.as_ref().is_none_or(|font| font.color.is_none())
                    }) =>
            {
                automatic_font_filters.insert(id as usize);
            }
            _ => {}
        }
    }
    let names = filters
        .iter()
        .map(|(sheet, filter)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), filter))
        .collect::<HashMap<_, _>>();
    let sort_names = sorts
        .iter()
        .map(|(sheet, sort)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), sort))
        .collect::<HashMap<_, _>>();
    let scenario_paths: HashMap<_, _> = scenarios
        .iter()
        .map(|(&sheet, set)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), set))
        .collect();
    let watch_paths: HashMap<_, _> = watches
        .iter()
        .filter(|(_, cells)| !cells.is_empty())
        .map(|(sheet, cells)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), cells))
        .collect();
    let ignored_paths: HashMap<_, _> = ignored_errors
        .iter()
        .map(|(sheet, errors)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), errors))
        .collect();
    let zoom_paths: HashMap<_, _> = zoom_scales
        .iter()
        .map(|(sheet, zoom)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), zoom))
        .collect();
    let position_paths: HashMap<_, _> = sheet_positions
        .iter()
        .map(|(&index, pos)| {
            let worksheet = &worksheets[index as usize];
            (
                format!("xl/worksheets/sheet{}.xml", index + 1),
                (pos, worksheet.frozen_rows, worksheet.frozen_columns),
            )
        })
        .collect();
    let view_option_paths: HashMap<_, _> = view_options
        .iter()
        .map(|(sheet, options)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), options))
        .collect();
    let table_indices: HashMap<_, _> = worksheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| (sheet.name.as_str(), index + 1))
        .collect();
    let mut ordered_tables = tables.values().collect::<Vec<_>>();
    ordered_tables.sort_by(|a, b| a.name.cmp(&b.name));
    let mut by_sheet: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut rendered = Vec::new();
    for (index, table) in ordered_tables.into_iter().enumerate() {
        let number = index + 1;
        let sheet = table_indices
            .get(table.sheet_name.as_str())
            .ok_or("Tabela sem planilha.")?;
        let saved = table_parts
            .get(&table.name)
            .ok_or("Metadados da tabela ausentes.")?;
        let mut updated;
        let saved = if let Some(settings) = visible_totals.get(&table.name)
            && saved.total_settings(settings.len())?.as_ref() != Some(settings)
        {
            updated = saved.clone();
            updated.replace_total_settings(settings)?;
            &updated
        } else {
            saved
        };
        rendered.push((
            number,
            saved.render(&table.reference, table.totals_row_count, number)?,
        ));
        by_sheet.entry(*sheet).or_default().push(number);
    }
    let mut relationship_paths: HashMap<_, _> = by_sheet
        .iter()
        .map(|(sheet, parts)| {
            (
                format!("xl/worksheets/_rels/sheet{sheet}.xml.rels"),
                table_relationships(parts),
            )
        })
        .collect();
    let print_paths: HashMap<_, _> = print_layouts
        .iter()
        .map(|(sheet, layout)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), layout))
        .collect();
    let validation_paths: HashMap<_, _> = data_validations
        .iter()
        .filter(|(_, list)| !list.is_empty())
        .map(|(sheet, list)| (format!("xl/worksheets/sheet{}.xml", sheet + 1), list))
        .collect();
    let mut printers = Vec::new();
    for (&sheet, layout) in print_layouts {
        if let Some(bytes) = &layout.printer {
            let number = sheet + 1;
            relationship_paths
                .entry(format!("xl/worksheets/_rels/sheet{number}.xml.rels"))
                .or_default()
                .push_str(&printer_relationship(number));
            printers.push((printer_part(number), bytes));
        }
    }
    let worksheet_paths: HashMap<_, _> = by_sheet
        .iter()
        .map(|(sheet, parts)| (format!("xl/worksheets/sheet{sheet}.xml"), parts))
        .collect();
    let selection_changed = first_visible != active;
    let unselect_path = format!("xl/worksheets/sheet{}.xml", first_visible + 1);
    let select_path = format!("xl/worksheets/sheet{}.xml", active + 1);
    let mut write = |dest: &mut ZipWriter<File>, name: &str, mut xml: String| -> Result<()> {
        package_metadata.append_xml(name, &mut xml)?;
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        if name == "xl/styles.xml"
            && (!fill_filters.is_empty() || !automatic_font_filters.is_empty())
        {
            xml = style_color_filters(&xml, &fill_filters, &automatic_font_filters);
        }
        if name == "[Content_Types].xml" && (!rendered.is_empty() || !printers.is_empty()) {
            let offset = xml.find("</Types>").ok_or("Tipos de conteúdo inválidos.")?;
            let mut types = rendered.iter().map(|(number, _)| format!(
                r#"<Override PartName="/xl/tables/table{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#,
            )).collect::<String>();
            for (path, _) in &printers {
                write!(
                    types,
                    r#"<Override PartName="/{path}" ContentType="{PRINTER_CONTENT_TYPE}"/>"#
                )
                .map_err(|e| e.to_string())?;
            }
            xml.insert_str(offset, &types);
            return write_part(dest, name, &xml);
        }
        if let Some(parts) = relationship_paths.remove(name) {
            let offset = xml
                .find("</Relationships>")
                .ok_or("Relacionamentos da planilha inválidos.")?;
            xml.insert_str(offset, &parts);
            return write_part(dest, name, &xml);
        }
        if name == "xl/workbook.xml" {
            use ironcalc::base::CalculationMode;
            if source.calculation_mode() != CalculationMode::Automatic || !calculate_on_save {
                let mode = match source.calculation_mode() {
                    CalculationMode::Automatic => "auto",
                    CalculationMode::Partial => "autoNoTable",
                    CalculationMode::Manual => "manual",
                };
                let on_save = u8::from(calculate_on_save);
                let complete = u8::from(!source.calculation_pending());
                let properties = format!(
                    r#"<calcPr calcMode="{mode}" calcOnSave="{on_save}" calcCompleted="{complete}"/>"#
                );
                xml = xml.replacen("<calcPr/>", &properties, 1);
            }
            if selection_changed
                || tab_ratio != crate::book::DEFAULT_TAB_STRIP_RATIO
                || first_sheet.is_some()
            {
                let mut view = format!(r#"<workbookView activeTab="{active}""#);
                if tab_ratio != crate::book::DEFAULT_TAB_STRIP_RATIO {
                    write!(view, r#" tabRatio="{tab_ratio}""#).map_err(|e| e.to_string())?;
                }
                if let Some(first_sheet) = first_sheet {
                    write!(view, r#" firstSheet="{first_sheet}""#).map_err(|e| e.to_string())?;
                }
                view.push_str("/>");
                xml = xml.replacen(
                    &format!(r#"<workbookView activeTab="{first_visible}"/>"#),
                    &view,
                    1,
                );
            }
            if filters.is_empty() && print_layouts.is_empty() {
                return write_part(dest, name, &xml);
            }
            let offset = xml
                .find("</definedNames>")
                .ok_or("Pasta exportada sem elemento definedNames.")?;
            dest.start_file(name, options).map_err(|e| e.to_string())?;
            dest.write_all(xml[..offset].as_bytes())
                .map_err(|e| e.to_string())?;
            for (index, worksheet) in worksheets.iter().enumerate() {
                if let Some(layout) = print_layouts.get(&(index as u32)) {
                    layout.ranges.write(dest, index, &worksheet.name)?;
                }
                let Some(filter) = filters
                    .get(&(index as u32))
                    .filter(|filter| filter.advanced.is_none() || filter.column.is_some())
                else {
                    continue;
                };
                let name = worksheet.name.replace('\'', "''");
                let name = quick_xml::escape::escape(&name);
                write!(dest,
                    r#"<definedName name="_xlnm._FilterDatabase" localSheetId="{index}" hidden="1">'{name}'!${}${}:${}${}</definedName>"#,
                    number_to_column(filter.left).unwrap(), filter.top,
                    number_to_column(filter.right).unwrap(), filter.bottom,
                ).map_err(|e| e.to_string())?;
                if let Some(advanced) = filter.advanced {
                    if let Some(criteria) = advanced.criteria {
                        let reference =
                            crate::book::absolute_name_reference(&worksheet.name, criteria)?;
                        let reference = quick_xml::escape::escape(&reference);
                        write!(dest,
                            r#"<definedName name="{ADVANCED_CRITERIA}" localSheetId="{index}" hidden="1">{reference}</definedName>"#,
                        ).map_err(|e| e.to_string())?;
                    }
                    if advanced.unique {
                        write!(dest,
                            r#"<definedName name="{ADVANCED_UNIQUE}" localSheetId="{index}" hidden="1">TRUE</definedName>"#,
                        ).map_err(|e| e.to_string())?;
                    }
                }
            }
            return dest
                .write_all(xml[offset..].as_bytes())
                .map_err(|e| e.to_string());
        }
        write_part(dest, name, &xml)
    };
    let write_sheet = |dest: &mut ZipWriter<File>,
                       name: &str,
                       mut sheet: export::WorksheetXml<'_>|
     -> Result<()> {
        // Worksheet XML dominates export time and still compresses well at level 4.
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(4));
        dest.start_file(name, options).map_err(|e| e.to_string())?;
        let header = &mut sheet.header;
        if let Some(&(position, rows, columns)) = position_paths.get(name) {
            write_sheet_position(header, position, rows, columns)?;
        }
        if let Some(zoom) = zoom_paths.get(name) {
            let start = sheet_view_start(header)?;
            header.insert_str(
                start + "<sheetView".len(),
                &format!(r#" zoomScale="{zoom}""#),
            );
        }
        if let Some(options) = view_option_paths.get(name) {
            let attrs = sheet_view_start(header)? + "<sheetView".len();
            if options.hide_headings {
                header.insert_str(attrs, r#" showRowColHeaders="0""#);
            }
            if options.show_formulas {
                header.insert_str(attrs, r#" showFormulas="1""#);
            }
            if options.page_break_preview {
                header.insert_str(attrs, r#" view="pageBreakPreview""#);
            }
        }
        let filter = names.get(name);
        let sort = sort_names.get(name);
        let parts = worksheet_paths.get(name);
        let print_layout = print_paths.get(name);
        let validations = validation_paths.get(name);
        let selection = if selection_changed && name == select_path {
            Some(true)
        } else if selection_changed && name == unselect_path {
            Some(false)
        } else {
            None
        };
        if let Some(selected) = selection {
            set_selected_tab(header, selected)?;
        }
        let active_filter = filter.is_some_and(|filter| filter.column.is_some());
        let print_properties = print_layout
            .map(|layout| layout.elements.render_sheet_properties())
            .unwrap_or_default();
        let xml = &mut sheet.tail;
        if let Some(list) = validations {
            let offset = xml
                .find("<hyperlinks")
                .or_else(|| xml.rfind("<extLst>"))
                .or_else(|| xml.rfind("</worksheet>"))
                .ok_or("Planilha sem fechamento.")?;
            xml.insert_str(offset, &list.render(false));
        }
        if let Some(layout) = print_layout {
            let offset = xml
                .rfind("<extLst>")
                .or_else(|| xml.rfind("</worksheet>"))
                .ok_or("Planilha sem fechamento.")?;
            let settings = layout.elements.render();
            xml.insert_str(offset, &settings);
            xml.insert_str(offset + settings.len(), &layout.breaks.render());
        }
        if let Some(cells) = watch_paths.get(name) {
            let offset = xml
                .rfind("<extLst>")
                .or_else(|| xml.rfind("</worksheet>"))
                .ok_or("Planilha sem fechamento.")?;
            xml.insert_str(offset, &watches::render(cells));
        }
        if let Some(errors) = ignored_paths.get(name) {
            let offset = xml
                .rfind("<extLst>")
                .or_else(|| xml.rfind("</worksheet>"))
                .ok_or("Planilha sem fechamento.")?;
            xml.insert_str(offset, &errors.render());
        }
        if let Some(parts) = parts {
            let offset = xml
                .rfind("<extLst>")
                .or_else(|| xml.rfind("</worksheet>"))
                .ok_or("Planilha sem fechamento.")?;
            let payload = parts
                .iter()
                .map(|number| format!(r#"<tablePart r:id="rIdRustcelTable{number}"/>"#))
                .collect::<String>();
            xml.insert_str(
                offset,
                &format!(
                    r#"<tableParts count="{}">{payload}</tableParts>"#,
                    parts.len()
                ),
            );
        }
        if let Some(list) = validations {
            let extension = list.render(true);
            if let Some(content) = extension
                .strip_prefix("<extLst>")
                .and_then(|content| content.strip_suffix("</extLst>"))
                && let Some(end) = xml.rfind("</extLst>")
            {
                xml.insert_str(end, content);
            } else if !extension.is_empty() {
                let offset = xml
                    .rfind("</worksheet>")
                    .ok_or("Planilha sem fechamento.")?;
                xml.insert_str(offset, &extension);
            }
        }
        if let Some(layout) = print_layout {
            let extension = layout.breaks.rows.render_tracking();
            if !extension.is_empty() {
                if let Some(end) = xml.rfind("</extLst>") {
                    xml.insert_str(end, &extension);
                } else {
                    let end = xml
                        .rfind("</worksheet>")
                        .ok_or("Planilha sem fechamento.")?;
                    xml.insert_str(end, &format!("<extLst>{extension}</extLst>"));
                }
            }
        }
        if let Some(sort) = sort {
            xml.insert_str(0, &sort.0);
        }
        if let Some(filter) = filter.filter(|filter| filter.advanced.is_none()) {
            xml.insert_str(0, &filter.xml);
        }
        if let Some(scenarios) = scenario_paths.get(name) {
            xml.insert_str(0, &scenarios.render());
        }
        sheet
            .write_to_with_properties(dest, active_filter, &print_properties)
            .map_err(|e| e.to_string())
    };
    export::write_xlsx_parts_streamed(source, &mut dest, |dest, name, part| {
        match part {
            export::XlsxPart::Xml(xml) => write(dest, name, xml),
            export::XlsxPart::Worksheet(sheet) => {
                let result = write_sheet(dest, name, sheet);
                if result.is_ok() {
                    sheet_written();
                }
                result
            }
        }
        .map_err(XlsxError::Workbook)
    })
    .map_err(|error| error.to_string())?;
    for (path, parts) in relationship_paths {
        let xml = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{parts}</Relationships>"#,
        );
        write_part(&mut dest, &path, &xml)?;
    }
    for (number, xml) in rendered {
        write_part(&mut dest, &format!("xl/tables/table{number}.xml"), &xml)?;
    }
    for (path, bytes) in printers {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        dest.start_file(path, options).map_err(|e| e.to_string())?;
        dest.write_all(bytes).map_err(|e| e.to_string())?;
    }
    package_metadata.write_parts(&mut dest)?;
    dest.finish().map_err(|e| e.to_string())
}

// A color filter uses the foreground of a solid pattern. Keep the same
// background color in case a conditional format also references this DXF.
fn style_color_filters(
    xml: &str,
    fills: &HashSet<usize>,
    automatic_fonts: &HashSet<usize>,
) -> String {
    let Some((head, dxfs)) = xml.split_once("<dxf>") else {
        return xml.to_owned();
    };
    let mut styled = String::with_capacity(xml.len());
    styled.push_str(head);
    for (id, dxf) in dxfs.split("<dxf>").enumerate() {
        styled.push_str("<dxf>");
        if !(fills.contains(&id) || automatic_fonts.contains(&id)) {
            styled.push_str(dxf);
            continue;
        }
        let Some((body, tail)) = dxf.split_once("</dxf>") else {
            styled.push_str(dxf);
            continue;
        };
        let mut body = body.to_owned();
        if fills.contains(&id) {
            let pattern = "<patternFill><bgColor ";
            if let Some((_, rest)) = body.split_once(pattern)
                && let Some((attributes, _)) = rest.split_once("/>")
            {
                body = body.replacen(
                    pattern,
                    &format!("<patternFill patternType=\"solid\"><fgColor {attributes}/><bgColor "),
                    1,
                );
            } else {
                body = body.replacen(
                    "<patternFill></patternFill>",
                    "<patternFill patternType=\"none\"/>",
                    1,
                );
            }
        }
        if automatic_fonts.contains(&id) {
            if let Some(end) = body.find("</font>") {
                body.insert_str(end, "<color auto=\"1\"/>");
            } else {
                body.insert_str(0, "<font><color auto=\"1\"/></font>");
            }
        }
        styled.push_str(&body);
        styled.push_str("</dxf>");
        styled.push_str(tail);
    }
    styled
}

fn sheet_view_start(xml: &str) -> Result<usize> {
    xml.find("<sheetView ")
        .ok_or_else(|| "Exibição da planilha ausente.".into())
}

fn write_sheet_position(
    xml: &mut String,
    position: &SheetPosition,
    rows: i32,
    columns: i32,
) -> Result<()> {
    fn address((row, column): (i32, i32)) -> String {
        format!("{}{row}", number_to_column(column).unwrap())
    }

    let start = sheet_view_start(xml)?;
    let opening = start
        + xml[start..]
            .find('>')
            .ok_or("Exibição da planilha incompleta.")?;
    let end = opening
        + xml[opening..]
            .find("</sheetView>")
            .ok_or("Exibição da planilha incompleta.")?;
    let active = address(position.active);
    let GridRange {
        top,
        left,
        bottom,
        right,
    } = position.range;
    let first = address((top, left));
    let range = if (top, left) == (bottom, right) {
        first
    } else {
        format!("{first}:{}", address((bottom, right)))
    };
    let (row, col) = position.top_left;
    let top_left = address((row.max(rows + 1), col.max(columns + 1)));
    if rows == 0 && columns == 0 {
        xml.replace_range(
            opening..end,
            &format!(
                r#" topLeftCell="{top_left}"><selection activeCell="{active}" sqref="{range}"/>"#
            ),
        );
        return Ok(());
    }

    let pane_at = |(row, column)| match (rows > 0 && row > rows, columns > 0 && column > columns) {
        (false, false) => "topLeft",
        (false, true) => "topRight",
        (true, false) => "bottomLeft",
        (true, true) => "bottomRight",
    };
    let pane = pane_at(position.active);
    let mut view = String::from("><pane");
    if columns > 0 {
        write!(view, r#" xSplit="{columns}""#).unwrap();
    }
    if rows > 0 {
        write!(view, r#" ySplit="{rows}""#).unwrap();
    }
    write!(
        view,
        r#" topLeftCell="{top_left}" activePane="{pane}" state="frozen"/>"#
    )
    .unwrap();
    for (below, right) in [(false, false), (false, true), (true, false), (true, true)] {
        if (below && rows == 0) || (right && columns == 0) {
            continue;
        }
        let (row, col) = (
            if below { rows + 1 } else { 1 },
            if right { columns + 1 } else { 1 },
        );
        let name = pane_at((row, col));
        if name == pane {
            write!(
                view,
                r#"<selection pane="{name}" activeCell="{active}" sqref="{range}"/>"#
            )
            .unwrap();
        } else if name != "topLeft" {
            let cell = address((row, col));
            write!(
                view,
                r#"<selection pane="{name}" activeCell="{cell}" sqref="{cell}"/>"#
            )
            .unwrap();
        }
    }
    xml.replace_range(opening..end, &view);
    Ok(())
}

fn set_selected_tab(xml: &mut String, selected: bool) -> Result<()> {
    let start = sheet_view_start(xml)?;
    let end = start
        + xml[start..]
            .find('>')
            .ok_or("Exibição da planilha incompleta.")?;
    let attribute = " tabSelected=\"1\"";
    if selected {
        if !xml[start..end].contains(attribute) {
            xml.insert_str(start + "<sheetView".len(), attribute);
        }
    } else if let Some(offset) = xml[start..end].find(attribute) {
        let offset = start + offset;
        xml.replace_range(offset..offset + attribute.len(), "");
    }
    Ok(())
}

fn table_relationships(parts: &[usize]) -> String {
    parts.iter().map(|number| format!(
        r#"<Relationship Id="rIdRustcelTable{number}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table{number}.xml"/>"#,
    )).collect()
}

fn write_part(dest: &mut ZipWriter<File>, name: &str, xml: &str) -> Result<()> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    dest.start_file(name, options).map_err(|e| e.to_string())?;
    dest.write_all(xml.as_bytes()).map_err(|e| e.to_string())
}
mod package_metadata;
pub(crate) use package_metadata::PackageMetadata;
