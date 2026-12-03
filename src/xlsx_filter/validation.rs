use super::{Result, attr, coordinate, printing::SUBTOTAL_BREAKS_NS};
use crate::{
    book::{GridRange, ValidationCriteria, ValidationKind, ValidationLimit, ValidationOperator},
    formula_rows::{GridTransform, rewrite_validation_formulas},
};
use ironcalc::base::expressions::{
    parser::{
        Node, Parser,
        stringify::{rename_sheet_in_node, to_excel_string},
    },
    types::CellReferenceRC,
    utils::number_to_column,
};
use ironcalc::{WORKSHEET_OUTLINE_EXTENSION, export::escape_xml, import::decode_xlsx_escapes};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::{collections::HashMap, fmt::Write, sync::Arc};

const EXTENSION: &str = "{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

#[derive(Clone, Default, PartialEq)]
pub(crate) struct DataValidations {
    rules: Vec<ValidationRule>,
    legacy_attributes: Attributes,
    extension_attributes: Attributes,
}

type Attributes = Vec<(String, String)>;

#[derive(Clone, PartialEq)]
pub(crate) struct ValidationRule {
    areas: Vec<GridRange>,
    attributes: Attributes,
    pub source: ValidationSource,
    modern: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) enum ValidationSource {
    Any,
    Fixed {
        values: Vec<String>,
        formula: String,
        quoted_list: Option<String>,
    },
    Range {
        sheet: Option<String>,
        area: GridRange,
    },
    Named(String),
    Criteria(ValidationCriteria),
    Custom(RuleFormula),
    Broken,
}

#[derive(Clone, PartialEq)]
pub(crate) enum RuleFormula {
    Imported(String),
    Parsed(Arc<Node>),
}

impl RuleFormula {
    pub fn excel_at(&self, (row, column): (i32, i32)) -> String {
        match self {
            Self::Imported(formula) => formula.clone(),
            Self::Parsed(node) => to_excel_string(
                node,
                &CellReferenceRC {
                    sheet: String::new(),
                    row,
                    column,
                },
            ),
        }
    }

    fn parse_at(&self, parser: &mut Parser<'_>, context: &CellReferenceRC) -> Result<Node> {
        let text = self.excel_at((context.row, context.column));
        let node = parser.parse(text.trim().trim_start_matches('='), context);
        if matches!(node, Node::ParseErrorKind { .. }) {
            return Err("Uma fórmula de validação de dados não pôde ser interpretada.".into());
        }
        Ok(node)
    }
}

impl ValidationRule {
    fn anchor(&self) -> (i32, i32) {
        (self.areas[0].top, self.areas[0].left)
    }

    fn at_destination(mut self, destination: GridRange, repeat_single_cell: bool) -> Self {
        if repeat_single_cell {
            self.areas.clear();
            self.areas.push(destination);
        } else {
            for area in &mut self.areas {
                area.top += destination.top - 1;
                area.bottom += destination.top - 1;
                area.left += destination.left - 1;
                area.right += destination.left - 1;
            }
        }
        self
    }

    pub fn property(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn flag(&self, key: &str) -> bool {
        matches!(self.property(key), Some("1" | "true"))
    }

    pub fn areas(&self) -> &[GridRange] {
        &self.areas
    }
}

impl DataValidations {
    pub fn rules(&self) -> &[ValidationRule] {
        &self.rules
    }

    pub fn input_message(&self, row: i32, col: i32) -> Option<(&str, &str)> {
        let rule = self.at(row, col)?;
        let attributes = if rule.modern {
            &self.extension_attributes
        } else {
            &self.legacy_attributes
        };
        if !rule.flag("showInputMessage")
            || attributes.iter().any(|(name, value)| {
                name == "disablePrompts" && matches!(value.as_str(), "1" | "true")
            })
        {
            return None;
        }
        let title = rule.property("promptTitle").unwrap_or_default();
        let text = rule.property("prompt").unwrap_or_default();
        (!(title.is_empty() && text.is_empty())).then_some((title, text))
    }

    pub fn has_formulas(&self) -> bool {
        self.rules.iter().any(|rule| rule.source.has_formulas())
    }

    pub fn compile(&mut self, sheet: &str, parser: &mut Parser<'_>) -> Result<()> {
        for rule in &mut self.rules {
            let (row, column) = rule.anchor();
            let context = CellReferenceRC {
                sheet: sheet.into(),
                row,
                column,
            };
            rule.source.visit_formulas(|formula| {
                let node = formula.parse_at(parser, &context)?;
                *formula = RuleFormula::Parsed(Arc::new(node));
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn read(xml: &str) -> Result<Option<Self>> {
        if !xml.contains("dataValidations") && !xml.contains("extLst") {
            return Ok(None);
        }
        let mut reader = Reader::from_str(xml);
        let mut rules = Self::default();
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag) if tag.local_name().as_ref() == "dataValidations" => {
                    rules.legacy_attributes = attributes(&tag, &["count"])?;
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    read_rules(
                        &xml[span.start as usize..span.end as usize],
                        false,
                        &mut rules.rules,
                    )?;
                }
                Event::Start(tag) if tag.local_name().as_ref() == "autoFilter" => {
                    // The AutoFilter parser handles extensions scoped to a filter column.
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                }
                Event::Start(tag) if tag.local_name().as_ref() == "extLst" => {
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    let ext_xml = &xml[span.start as usize..span.end as usize];
                    rules.read_extension(ext_xml)?;
                }
                Event::Empty(tag) if tag.local_name().as_ref() == "extLst" => {
                    return Err("Extensão da planilha sem suporte.".into());
                }
                Event::Eof => return Ok((!rules.rules.is_empty()).then_some(rules)),
                _ => {}
            }
        }
    }

    fn read_extension(&mut self, xml: &str) -> Result<()> {
        let mut reader = Reader::from_str(xml);
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag)
                    if tag.local_name().as_ref() == "ext"
                        && matches!(
                            attr(&tag, "uri")?.as_deref(),
                            Some(WORKSHEET_OUTLINE_EXTENSION | SUBTOTAL_BREAKS_NS)
                        ) =>
                {
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                }
                Event::Start(tag)
                    if tag.local_name().as_ref() == "ext"
                        && attr(&tag, "uri")?
                            .is_some_and(|uri| uri.eq_ignore_ascii_case(EXTENSION)) => {}
                Event::Start(tag) if tag.local_name().as_ref() == "dataValidations" => {
                    self.extension_attributes = attributes(&tag, &["count"])?;
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    read_rules(
                        &xml[span.start as usize..span.end as usize],
                        true,
                        &mut self.rules,
                    )?;
                }
                Event::Text(_) | Event::End(_) | Event::Comment(_) => {}
                Event::Eof => return Ok(()),
                _ => return Err("Extensão da planilha sem suporte.".into()),
            }
        }
    }

    pub fn at(&self, row: i32, col: i32) -> Option<&ValidationRule> {
        self.rules.iter().find(|rule| {
            rule.areas
                .iter()
                .any(|a| (a.top..=a.bottom).contains(&row) && (a.left..=a.right).contains(&col))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn covers(&self, selection: GridRange) -> Option<&ValidationRule> {
        self.rules.iter().find(|rule| {
            rule.areas
                .iter()
                .any(|area| intersection(*area, selection) == Some(selection))
        })
    }

    pub fn overlaps(&self, selection: GridRange) -> bool {
        self.rules.iter().any(|rule| {
            rule.areas
                .iter()
                .any(|area| intersection(*area, selection).is_some())
        })
    }

    pub fn copied(&self, rows: &[i32], columns: &[i32]) -> Option<Self> {
        let mut copy = self.clone();
        for rule in &mut copy.rules {
            rule.areas = rule
                .areas
                .iter()
                .filter_map(|area| {
                    let rows = crate::book::visible_row_span(rows, area.top, area.bottom);
                    let left = columns.partition_point(|&column| column < area.left);
                    let right = columns.partition_point(|&column| column <= area.right);
                    (!rows.is_empty() && left < right).then_some(GridRange {
                        top: rows.start as i32 + 1,
                        bottom: rows.end as i32,
                        left: left as i32 + 1,
                        right: right as i32,
                    })
                })
                .collect();
        }
        copy.rules.retain(|rule| !rule.areas.is_empty());
        (!copy.is_empty()).then_some(copy)
    }

    pub fn without_area(&self, destination: GridRange) -> Self {
        let mut next = self.clone();
        for rule in &mut next.rules {
            rule.areas = rule
                .areas
                .iter()
                .flat_map(|area| outside(*area, destination))
                .collect();
        }
        next.rules.retain(|rule| !rule.areas.is_empty());
        next
    }

    pub fn with_rule(
        &self,
        selection: GridRange,
        source: ValidationSource,
        properties: &[(&str, &str)],
    ) -> Self {
        let mut next = self.without_area(selection);
        let mut attributes = self
            .covers(selection)
            .map(|rule| rule.attributes.clone())
            .unwrap_or_default();
        attributes.retain(|(name, _)| name != "type" && name != "operator");
        let kind = match &source {
            ValidationSource::Any => "none",
            ValidationSource::Criteria(criteria) => {
                attributes.push(("operator".into(), criteria.operator.xml().into()));
                criteria.kind.xml()
            }
            ValidationSource::Custom(_) => "custom",
            _ => "list",
        };
        attributes.push(("type".into(), kind.into()));
        for &(key, value) in properties {
            attributes.retain(|(name, _)| name != key);
            attributes.push((key.into(), value.into()));
        }
        let anchor = (selection.top, selection.left);
        let modern = match &source {
            ValidationSource::Range { sheet: Some(_), .. } => true,
            ValidationSource::Custom(formula) => formula.excel_at(anchor).contains('!'),
            ValidationSource::Criteria(criteria) => std::iter::once(&criteria.first)
                .chain(criteria.second.iter())
                .any(|limit| limit.excel_at(anchor).contains('!')),
            _ => false,
        };
        next.rules.push(ValidationRule {
            areas: vec![selection],
            attributes,
            source,
            modern,
        });
        next
    }

    pub fn pasted(
        &self,
        destination: GridRange,
        source: Option<&Self>,
        repeat_single_cell: bool,
    ) -> Self {
        let mut next = self.without_area(destination);
        if let Some(source) = source {
            next.rules.extend(
                source
                    .rules
                    .iter()
                    .cloned()
                    .map(|rule| rule.at_destination(destination, repeat_single_cell)),
            );
        }
        next
    }

    pub fn pasted_sparse(
        &self,
        destination: GridRange,
        source: Option<&Self>,
        written: impl Fn(i32, i32) -> bool,
    ) -> Self {
        let mut next = self.clone();
        for rule in &mut next.rules {
            rule.areas = rule
                .areas
                .iter()
                .flat_map(|&area| {
                    let Some(overlap) = area.intersection(destination) else {
                        return vec![area];
                    };
                    let untouched = masked_areas(overlap, |row, col| !written(row, col));
                    if untouched.as_slice() == [overlap] {
                        return vec![area];
                    }
                    let mut kept = outside(area, destination);
                    kept.extend(untouched);
                    kept
                })
                .collect();
        }
        if let Some(source) = source {
            next.rules.extend(source.rules.iter().cloned().map(|rule| {
                let mut rule = rule.at_destination(destination, false);
                rule.areas = rule
                    .areas
                    .iter()
                    .flat_map(|&area| masked_areas(area, &written))
                    .collect();
                rule
            }));
        }
        next.rules.retain(|rule| !rule.areas.is_empty());
        next
    }

    pub fn transposed(&self) -> Self {
        let mut next = self.clone();
        for rule in &mut next.rules {
            for area in &mut rule.areas {
                *area = area.transposed();
            }
        }
        next
    }

    pub fn tiled(&self, height: i32, width: i32, rows: i32, columns: i32) -> Self {
        let mut next = self.clone();
        for rule in &mut next.rules {
            rule.areas = rule
                .areas
                .iter()
                .flat_map(|area| {
                    let mut area = *area;
                    let vertical = if area.top == 1 && area.bottom == height {
                        area.bottom = height * rows;
                        1
                    } else {
                        rows
                    };
                    let horizontal = if area.left == 1 && area.right == width {
                        area.right = width * columns;
                        1
                    } else {
                        columns
                    };
                    (0..vertical).flat_map(move |row| {
                        (0..horizontal).map(move |column| GridRange {
                            top: area.top + row * height,
                            bottom: area.bottom + row * height,
                            left: area.left + column * width,
                            right: area.right + column * width,
                        })
                    })
                })
                .collect();
        }
        next
    }

    pub fn filled(
        &self,
        source: GridRange,
        destination: GridRange,
        hidden: &[i32],
        vertical: bool,
    ) -> Self {
        let mut kept_bands = Vec::new();
        let mut filled_bands = Vec::new();
        let mut cursor = destination.top;
        let mut hidden = hidden
            .iter()
            .copied()
            .skip_while(|&row| row < destination.top)
            .take_while(|&row| row <= destination.bottom)
            .peekable();
        while let Some(first) = hidden.next() {
            let mut last = first;
            while hidden.next_if_eq(&(last + 1)).is_some() {
                last += 1;
            }
            if cursor < first {
                filled_bands.push(GridRange {
                    top: cursor,
                    bottom: first - 1,
                    ..destination
                });
            }
            kept_bands.push(GridRange {
                top: first,
                bottom: last,
                ..destination
            });
            cursor = last + 1;
        }
        if cursor <= destination.bottom {
            filled_bands.push(GridRange {
                top: cursor,
                ..destination
            });
        }
        let append_intersections =
            |target: &mut Vec<GridRange>, area: GridRange, bands: &[GridRange]| {
                let first = bands.partition_point(|band| band.bottom < area.top);
                let last = bands.partition_point(|band| band.top <= area.bottom);
                target.extend(
                    bands[first..last]
                        .iter()
                        .filter_map(|band| intersection(area, *band)),
                );
            };
        let mut next = self.clone();
        for (before, after) in self.rules.iter().zip(&mut next.rules) {
            after.areas.clear();
            for &area in &before.areas {
                after.areas.extend(outside(area, destination));
                append_intersections(&mut after.areas, area, &kept_bands);
                if let Some(strip) = intersection(area, source) {
                    let footprint = if vertical {
                        GridRange {
                            left: strip.left,
                            right: strip.right,
                            ..destination
                        }
                    } else {
                        GridRange {
                            top: strip.top,
                            bottom: strip.bottom,
                            ..destination
                        }
                    };
                    append_intersections(&mut after.areas, footprint, &filled_bands);
                }
            }
        }
        next.rules.retain(|rule| !rule.areas.is_empty());
        next
    }

    pub fn followed_table(&self, added: GridRange) -> Option<Self> {
        let last_record = GridRange {
            top: added.top - 1,
            bottom: added.top - 1,
            ..added
        };
        let mut next = self.clone();
        for rule in &mut next.rules {
            let mut inherited: Vec<_> = rule
                .areas
                .iter()
                .filter_map(|area| intersection(*area, last_record))
                .map(|area| GridRange {
                    left: area.left,
                    right: area.right,
                    ..added
                })
                .collect();
            for existing in self.rules.iter().flat_map(|rule| &rule.areas) {
                inherited = inherited
                    .into_iter()
                    .flat_map(|area| outside(area, *existing))
                    .collect();
                if inherited.is_empty() {
                    break;
                }
            }
            rule.areas.extend(inherited);
        }
        (next != *self).then_some(next)
    }

    pub fn renamed(&mut self, old: &str, new: &str) {
        for rule in &mut self.rules {
            if let ValidationSource::Range {
                sheet: Some(sheet), ..
            } = &mut rule.source
                && sheet.eq_ignore_ascii_case(old)
            {
                *sheet = new.into();
            }
        }
    }

    pub fn renamed_formulas(
        &mut self,
        owner: &str,
        sheet: u32,
        new_name: &str,
        parser: &mut Parser<'_>,
    ) -> Result<()> {
        for rule in &mut self.rules {
            let (row, column) = rule.anchor();
            let context = CellReferenceRC {
                sheet: owner.into(),
                row,
                column,
            };
            rule.source.visit_formulas(|formula| {
                let mut node = formula.parse_at(parser, &context)?;
                rename_sheet_in_node(&mut node, sheet, new_name);
                *formula = RuleFormula::Parsed(Arc::new(node));
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn remap(
        &self,
        owner: &str,
        owner_index: u32,
        edited: &str,
        transform: &GridTransform<'_>,
        mut parser: Option<&mut Parser<'_>>,
    ) -> Result<Option<Self>> {
        let mut updated = Self {
            rules: Vec::with_capacity(self.rules.len()),
            legacy_attributes: self.legacy_attributes.clone(),
            extension_attributes: self.extension_attributes.clone(),
        };
        for original in &self.rules {
            let mut rule = original.clone();
            if rule.source.has_formulas() {
                let parser = parser
                    .as_deref_mut()
                    .ok_or("O analisador das fórmulas de validação está indisponível.")?;
                let (row, column) = rule.anchor();
                let context = CellReferenceRC {
                    sheet: owner.into(),
                    row,
                    column,
                };
                let mut nodes = Vec::new();
                rule.source.visit_formulas(|formula| {
                    nodes.push(formula.parse_at(parser, &context)?);
                    Ok(())
                })?;
                for (nodes, areas) in
                    rewrite_validation_formulas(transform, owner_index, &nodes, &rule.areas)?
                {
                    let mut variant = rule.clone();
                    variant.areas = areas;
                    let mut nodes = nodes.into_iter();
                    variant.source.visit_formulas(|formula| {
                        *formula = RuleFormula::Parsed(Arc::new(
                            nodes.next().expect("validation formula recorded"),
                        ));
                        Ok(())
                    })?;
                    updated.rules.push(variant);
                }
                continue;
            }
            if owner == edited {
                rule.areas = rule
                    .areas
                    .iter()
                    .flat_map(|area| transform.map_validation_area(*area))
                    .collect();
            }
            if let ValidationSource::Range { sheet, area } = &mut rule.source
                && sheet
                    .as_deref()
                    .unwrap_or(owner)
                    .eq_ignore_ascii_case(edited)
            {
                if let Some(((top, bottom), (left, right))) = transform.map_reference_range(
                    (area.top, area.bottom),
                    (area.left, area.right),
                    false,
                ) {
                    *area = GridRange {
                        top,
                        bottom,
                        left,
                        right,
                    };
                } else {
                    rule.source = ValidationSource::Broken;
                }
            }
            if !rule.areas.is_empty() {
                updated.rules.push(rule);
            }
        }
        Ok((updated != *self).then_some(updated))
    }

    pub fn render(&self, modern: bool) -> String {
        let count = self
            .rules
            .iter()
            .filter(|rule| rule.modern == modern)
            .count();
        if count == 0 {
            return String::new();
        }
        let prefix = if modern { "x14:" } else { "" };
        let mut xml = if modern {
            format!(
                r#"<extLst><ext uri="{EXTENSION}" xmlns:x14="{X14}"><x14:dataValidations xmlns:xm="{XM}" count="{count}""#
            )
        } else {
            format!(r#"<dataValidations count="{count}""#)
        };
        write_attributes(
            &mut xml,
            if modern {
                &self.extension_attributes
            } else {
                &self.legacy_attributes
            },
        );
        xml.push('>');
        for rule in self.rules.iter().filter(|rule| rule.modern == modern) {
            let sqref = rule
                .areas
                .iter()
                .map(|a| render_area(a, false))
                .collect::<Vec<_>>()
                .join(" ");
            write!(xml, "<{prefix}dataValidation").unwrap();
            write_attributes(&mut xml, &rule.attributes);
            if !modern {
                write!(xml, r#" sqref="{sqref}""#).unwrap();
                if matches!(rule.source, ValidationSource::Any) {
                    xml.push_str("/>");
                    continue;
                }
            }
            xml.push('>');
            if matches!(rule.source, ValidationSource::Any) {
                write!(xml, "<xm:sqref>{sqref}</xm:sqref></{prefix}dataValidation>").unwrap();
                continue;
            }
            let anchor = rule.anchor();
            let formula = match &rule.source {
                ValidationSource::Criteria(criteria) => criteria.first.excel_at(anchor),
                ValidationSource::Custom(formula) => formula.excel_at(anchor),
                source => source.formula(),
            };
            let formula = quick_xml::escape::escape(&formula);
            if modern {
                write!(xml, "<x14:formula1><xm:f>{formula}</xm:f></x14:formula1>").unwrap();
            } else if let ValidationSource::Fixed {
                quoted_list: Some(list),
                ..
            } = &rule.source
            {
                let list = quick_xml::escape::escape(list);
                write!(xml, r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x12ac="http://schemas.microsoft.com/office/spreadsheetml/2011/1/ac"><mc:Choice Requires="x12ac"><x12ac:list>{list}</x12ac:list></mc:Choice><mc:Fallback><formula1>{formula}</formula1></mc:Fallback></mc:AlternateContent>"#).unwrap();
            } else {
                write!(xml, "<formula1>{formula}</formula1>").unwrap();
            }
            if let ValidationSource::Criteria(ValidationCriteria {
                second: Some(second),
                ..
            }) = &rule.source
            {
                let text = second.excel_at(anchor);
                let second = quick_xml::escape::escape(&text);
                if modern {
                    write!(xml, "<x14:formula2><xm:f>{second}</xm:f></x14:formula2>").unwrap();
                } else {
                    write!(xml, "<formula2>{second}</formula2>").unwrap();
                }
            }
            if modern {
                write!(xml, "<xm:sqref>{sqref}</xm:sqref>").unwrap();
            }
            write!(xml, "</{prefix}dataValidation>").unwrap();
        }
        write!(xml, "</{prefix}dataValidations>").unwrap();
        if modern {
            xml.push_str("</ext></extLst>");
        }
        xml
    }
}

fn read_rules(xml: &str, modern: bool, rules: &mut Vec<ValidationRule>) -> Result<()> {
    let mut reader = Reader::from_str(xml);
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag)
                if tag.local_name().as_ref() == "dataValidation" =>
            {
                let rule_type = attr(tag, "type")?;
                let operator = attr(tag, "operator")?;
                let properties = attributes(tag, &["sqref"])?;
                let sqref = attr(tag, "sqref")?;
                let rule_xml = if matches!(event, Event::Start(_)) {
                    let span = reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    &xml[span.start as usize..span.end as usize]
                } else {
                    ""
                };
                let mut values = Reader::from_str(rule_xml);
                let mut formulas = [None, None];
                let mut formula_index = 0;
                let mut quoted_list = None;
                let mut area = sqref;
                loop {
                    match values.read_event().map_err(|e| e.to_string())? {
                        Event::Start(node) => {
                            let field = match node.local_name().as_ref() {
                                "formula1" if !modern => &mut formulas[0],
                                "formula2" if !modern => &mut formulas[1],
                                tag @ ("formula1" | "formula2") if modern => {
                                    formula_index = usize::from(tag == "formula2");
                                    continue;
                                }
                                "f" if modern => &mut formulas[formula_index],
                                "list" if !modern => &mut quoted_list,
                                "sqref" if modern => &mut area,
                                "AlternateContent" | "Choice" | "Fallback" if !modern => continue,
                                _ => {
                                    return Err(
                                        "Elemento de validação de dados sem suporte.".into()
                                    );
                                }
                            };
                            let raw = values.read_text(node.name()).map_err(|e| e.to_string())?;
                            *field = Some(
                                quick_xml::escape::unescape(&raw)
                                    .map_err(|e| e.to_string())?
                                    .into_owned(),
                            );
                        }
                        Event::Eof => break,
                        _ => {}
                    }
                }
                let areas = area
                    .ok_or("Regra de validação sem intervalo.")?
                    .split_ascii_whitespace()
                    .map(|s| {
                        parse_area(s).ok_or("Intervalo de validação não reconhecido.".to_owned())
                    })
                    .collect::<Result<Vec<_>>>()?;
                let source = if matches!(rule_type.as_deref(), None | Some("none")) {
                    ValidationSource::Any
                } else {
                    let [first, second] = formulas;
                    let first = first.ok_or("Regra de validação sem fórmula.")?;
                    if rule_type.as_deref() == Some("list") {
                        ValidationSource::read(&first, quoted_list)?
                    } else if rule_type.as_deref() == Some("custom") {
                        ValidationSource::Custom(RuleFormula::Imported(first))
                    } else {
                        let kind = ValidationKind::ALL
                            .into_iter()
                            .find(|kind| Some(kind.xml()) == rule_type.as_deref())
                            .ok_or("Tipo de validação de dados sem suporte.")?;
                        let operator = ValidationOperator::ALL
                            .into_iter()
                            .find(|op| op.xml() == operator.as_deref().unwrap_or("between"))
                            .ok_or("Operador de validação de dados sem suporte.")?;
                        let first = ValidationLimit::from_xlsx(first);
                        let second = if operator.needs_second() {
                            Some(ValidationLimit::from_xlsx(
                                second.ok_or("A validação precisa de dois limites.")?,
                            ))
                        } else {
                            None
                        };
                        ValidationSource::Criteria(ValidationCriteria {
                            kind,
                            operator,
                            first,
                            second,
                        })
                    }
                };
                if areas.is_empty() {
                    return Err("Regra de validação sem células.".into());
                }
                rules.push(ValidationRule {
                    areas,
                    attributes: properties,
                    source,
                    modern,
                });
            }
            Event::Text(_) | Event::Comment(_) => {}
            Event::Eof => return Ok(()),
            _ => return Err("Estrutura de validação de dados não reconhecida.".into()),
        }
    }
}

impl ValidationSource {
    pub fn has_formulas(&self) -> bool {
        match self {
            Self::Custom(_) => true,
            Self::Criteria(criteria) => std::iter::once(&criteria.first)
                .chain(criteria.second.iter())
                .any(|limit| matches!(limit, ValidationLimit::Formula(_))),
            _ => false,
        }
    }

    fn visit_formulas(
        &mut self,
        mut visit: impl FnMut(&mut RuleFormula) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Custom(formula) => visit(formula)?,
            Self::Criteria(criteria) => {
                for limit in std::iter::once(&mut criteria.first).chain(criteria.second.iter_mut())
                {
                    if let ValidationLimit::Formula(formula) = limit {
                        visit(formula)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn from_values(values: Vec<String>) -> Result<Self> {
        if !values.iter().any(|value| !value.is_empty())
            || values.iter().any(|value| value.contains(['\r', '\n']))
        {
            return Err("Informe os valores da lista, um por linha.".into());
        }
        let joined = values.join(",");
        let escaped = joined.replace('"', "\"\"");
        if escaped.encode_utf16().count() > 255 {
            return Err("Uma lista digitada aceita até 255 caracteres. Use um intervalo para listas maiores.".into());
        }
        let formula = format!("\"{escaped}\"");
        let quoted_list = if values.iter().any(|value| value.contains([',', '"'])) {
            let mut writer = csv::Writer::from_writer(Vec::new());
            writer.write_record(&values).map_err(|e| e.to_string())?;
            let csv = writer.into_inner().map_err(|e| e.to_string())?;
            let csv = String::from_utf8(csv).map_err(|e| e.to_string())?;
            Some(csv.trim_end_matches(['\r', '\n']).to_owned())
        } else {
            None
        };
        Ok(Self::Fixed {
            values,
            formula,
            quoted_list,
        })
    }

    fn read(formula: &str, quoted_list: Option<String>) -> Result<Self> {
        if let Some(list) = &quoted_list {
            let mut csv = csv::ReaderBuilder::new()
                .has_headers(false)
                .from_reader(list.as_bytes());
            let mut records = csv.records();
            let row = records
                .next()
                .ok_or("Lista de validação vazia.")?
                .map_err(|e| e.to_string())?;
            if records.next().is_some() {
                return Err("Lista de validação com várias linhas de texto.".into());
            }
            return Ok(Self::Fixed {
                values: row.iter().map(str::to_owned).collect(),
                formula: formula.into(),
                quoted_list,
            });
        }
        if let Some(list) = formula.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            return Ok(Self::Fixed {
                values: list.split(',').map(str::to_owned).collect(),
                formula: formula.into(),
                quoted_list: None,
            });
        }
        if let Some(source) = Self::parse_reference(formula) {
            return Ok(source);
        }
        if !formula.is_empty()
            && coordinate(formula).is_none()
            && formula
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
        {
            return Ok(Self::Named(formula.into()));
        }
        Err("A origem da lista exige valores fixos, intervalo absoluto ou nome definido.".into())
    }

    pub(crate) fn parse_reference(formula: &str) -> Option<Self> {
        Self::reference(formula, true)
    }

    pub fn parse_user_reference(formula: &str) -> Option<Self> {
        Self::reference(formula, false)
    }

    fn reference(formula: &str, absolute: bool) -> Option<Self> {
        let formula = formula.strip_prefix('=').unwrap_or(formula);
        let (sheet, address) =
            formula
                .rsplit_once('!')
                .map_or((None, formula), |(sheet, address)| {
                    (
                        Some(
                            sheet
                                .strip_prefix('\'')
                                .and_then(|v| v.strip_suffix('\''))
                                .unwrap_or(sheet)
                                .replace("''", "'"),
                        ),
                        address,
                    )
                });
        if address == "#REF!" {
            return Some(Self::Broken);
        }
        if sheet
            .as_ref()
            .is_some_and(|sheet| sheet.contains(['[', ']']))
        {
            return None;
        }
        if absolute
            && !address
                .split(':')
                .all(|end| end.starts_with('$') && end[1..].contains('$'))
        {
            return None;
        }
        let area = if absolute {
            parse_area(address)?
        } else {
            parse_area(&address.to_ascii_uppercase())?
        };
        (area.top == area.bottom || area.left == area.right).then_some(Self::Range { sheet, area })
    }

    pub fn formula(&self) -> String {
        match self {
            Self::Fixed { formula, .. } | Self::Named(formula) => formula.clone(),
            Self::Any | Self::Criteria(_) | Self::Custom(_) => {
                unreachable!("validation source requires a cell anchor")
            }
            Self::Broken => "#REF!".into(),
            Self::Range { sheet, area } => {
                let address = render_area(area, true);
                sheet.as_ref().map_or(address.clone(), |sheet| {
                    format!("'{}'!{address}", sheet.replace('\'', "''"))
                })
            }
        }
    }
}

fn parse_area(text: &str) -> Option<GridRange> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    Some(GridRange::between(coordinate(first)?, coordinate(last)?))
}

fn intersection(left: GridRange, right: GridRange) -> Option<GridRange> {
    let shared = GridRange {
        top: left.top.max(right.top),
        bottom: left.bottom.min(right.bottom),
        left: left.left.max(right.left),
        right: left.right.min(right.right),
    };
    (shared.top <= shared.bottom && shared.left <= shared.right).then_some(shared)
}

fn masked_areas(area: GridRange, includes: impl Fn(i32, i32) -> bool) -> Vec<GridRange> {
    let mut spans: Vec<GridRange> = Vec::new();
    let mut previous: HashMap<(i32, i32), usize> = HashMap::new();
    let mut current = HashMap::new();
    for row in area.top..=area.bottom {
        let mut col = area.left;
        while col <= area.right {
            if !includes(row, col) {
                col += 1;
                continue;
            }
            let left = col;
            col += 1;
            while col <= area.right && includes(row, col) {
                col += 1;
            }
            let right = col - 1;
            let index = if let Some(&index) = previous.get(&(left, right)) {
                spans[index].bottom = row;
                index
            } else {
                let index = spans.len();
                spans.push(GridRange {
                    top: row,
                    bottom: row,
                    left,
                    right,
                });
                index
            };
            current.insert((left, right), index);
        }
        std::mem::swap(&mut previous, &mut current);
        current.clear();
    }
    spans
}

fn outside(area: GridRange, cut: GridRange) -> Vec<GridRange> {
    let Some(shared) = intersection(area, cut) else {
        return vec![area];
    };
    [
        GridRange {
            bottom: shared.top - 1,
            ..area
        },
        GridRange {
            top: shared.bottom + 1,
            ..area
        },
        GridRange {
            left: area.left,
            right: shared.left - 1,
            ..shared
        },
        GridRange {
            left: shared.right + 1,
            right: area.right,
            ..shared
        },
    ]
    .into_iter()
    .filter(|a| a.left <= a.right && a.top <= a.bottom)
    .collect()
}

fn render_area(area: &GridRange, absolute: bool) -> String {
    let marker = if absolute { "$" } else { "" };
    let cell = |row, col| format!("{marker}{}{marker}{row}", number_to_column(col).unwrap());
    let first = cell(area.top, area.left);
    if area.top == area.bottom && area.left == area.right {
        first
    } else {
        format!("{first}:{}", cell(area.bottom, area.right))
    }
}

fn attributes(tag: &BytesStart<'_>, skip: &[&str]) -> Result<Attributes> {
    let mut fields = Vec::new();
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(|e| e.to_string())?;
        let key = attribute.key.as_ref();
        if key == "xmlns" || key.starts_with("xmlns:") || key == "xr:uid" || skip.contains(&key) {
            continue;
        }
        if key.contains(':') {
            return Err("Atributo de validação de dados não reconhecido.".into());
        }
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| e.to_string())?;
        let text = if is_message_attribute(key) {
            decode_xlsx_escapes(&value)
        } else {
            value.into_owned()
        };
        fields.push((key.into(), text));
    }
    Ok(fields)
}

fn write_attributes(xml: &mut String, attributes: &Attributes) {
    for (name, value) in attributes {
        if is_message_attribute(name) {
            write!(
                xml,
                r#" {name}="{}""#,
                escape_xml(value).replace('\t', "&#x9;")
            )
            .unwrap();
        } else {
            write!(xml, r#" {name}="{}""#, quick_xml::escape::escape(value)).unwrap();
        }
    }
}

fn is_message_attribute(key: &str) -> bool {
    matches!(key, "promptTitle" | "prompt" | "errorTitle" | "error")
}
