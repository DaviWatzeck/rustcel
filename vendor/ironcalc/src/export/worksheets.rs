#![allow(clippy::unwrap_used)]
#![allow(clippy::panic)]

//! Serialize each normal formula using its own cell coordinates. IronCalc's
//! shared relative expressions can span cells that Excel cannot group into a
//! single shared formula record.
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use itertools::Itertools;

use ironcalc_base::{
    expressions::{
        parser::{
            static_analysis::StaticResult,
            stringify::{to_excel_array_formula_string, to_excel_string},
            Node,
        },
        types::CellReferenceRC,
        utils::number_to_column,
    },
    outline::WorksheetOutline,
    types::{ArrayKind, Cell, FormulaValue, Link, SpillValue, Worksheet},
    DataTableDefinition, DataTableInput,
};

use crate::export::conditional_formatting::get_conditional_formatting_xml;
use crate::export::styles_util::get_color_xml;
use crate::outline_visibility::{render_axis, NAMESPACE as OUTLINE_VISIBILITY_NS};

use super::{escape::escape_xml, xml_constants::XML_DECLARATION};

fn get_range_str(row: i32, column: i32, width: i32, height: i32) -> Option<String> {
    let column1 = number_to_column(column)?;
    let column2 = number_to_column(column + width - 1)?;
    let row2 = row + height - 1;
    Some(format!("{}{}:{}{}", column1, row, column2, row2))
}

fn get_cell_style_attribute(s: i32) -> String {
    if s == 0 {
        "".to_string()
    } else {
        format!(" s=\"{s}\"")
    }
}

fn write_data_table(
    xml: &mut String,
    row: i32,
    column: i32,
    size: (i32, i32),
    style: i32,
    value: &FormulaValue,
    definition: DataTableDefinition,
) {
    let Some(range) = get_range_str(row, column, size.0, size.1) else {
        return;
    };
    let col = number_to_column(column).unwrap();
    let style = get_cell_style_attribute(style);
    let kind = match value {
        FormulaValue::Number(_) | FormulaValue::Unevaluated => "",
        FormulaValue::Boolean(_) => r#" t="b""#,
        FormulaValue::Text(_) => r#" t="str""#,
        FormulaValue::Error { .. } => r#" t="e""#,
    };
    write!(
        xml,
        r#"<c r="{col}{row}"{style}{kind}><f t="dataTable" ref="{range}""#
    )
    .unwrap();
    let (first, second) = match (definition.row, definition.column) {
        (DataTableInput::Unused, column) => (column, DataTableInput::Unused),
        (row, DataTableInput::Unused) => {
            xml.push_str(r#" dtr="1""#);
            (row, DataTableInput::Unused)
        }
        (row, column) => {
            xml.push_str(r#" dt2D="1""#);
            (row, column)
        }
    };
    for (index, input) in [(1, first), (2, second)] {
        match input {
            DataTableInput::Unused => {}
            DataTableInput::Cell(row, column) => {
                let col = number_to_column(column).unwrap();
                write!(xml, r#" r{index}="{col}{row}""#).unwrap();
            }
            DataTableInput::Deleted => write!(xml, r#" del{index}="1""#).unwrap(),
        }
    }
    if matches!(value, FormulaValue::Unevaluated) {
        xml.push_str("/></c>");
        return;
    }
    xml.push_str("/><v>");
    match value {
        FormulaValue::Boolean(value) => xml.push(if *value { '1' } else { '0' }),
        FormulaValue::Number(value) => write!(xml, "{value}").unwrap(),
        FormulaValue::Text(value) => xml.push_str(&escape_xml(value)),
        FormulaValue::Error { ei, .. } => write!(xml, "{ei}").unwrap(),
        FormulaValue::Unevaluated => unreachable!("handled above"),
    }
    xml.push_str("</v></c>");
}

/// The links of the worksheet sorted by (row, column) so that both the
/// `<hyperlinks>` section and the sheet rels assign relationship ids in the
/// same, deterministic order.
fn get_sorted_links(worksheet: &Worksheet) -> Vec<((i32, i32), &Link)> {
    worksheet
        .links
        .iter()
        .map(|(k, v)| (*k, v))
        .sorted_by_key(|x| x.0)
        .collect()
}

/// An external link whose target is `scheme://host/path#location` is exported with the
/// fragment in the `location` attribute of the `<hyperlink>` element, matching what
/// Excel does. Returns (target, location).
fn split_external_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once('#') {
        Some((t, location)) => (t, Some(location)),
        None => (target, None),
    }
}

/// The `<hyperlinks>` section of the worksheet or an empty string if there are none.
/// External links reference a relationship (`rId1`, `rId2`...) in the sheet rels part,
/// see [`get_worksheet_xml_rels`].
fn get_hyperlinks_section(worksheet: &Worksheet) -> String {
    let links = get_sorted_links(worksheet);
    if links.is_empty() {
        return "".to_string();
    }
    let mut hyperlinks_str: Vec<String> = vec![];
    let mut rel_id = 0;
    for ((row, column), link) in links {
        let column_name = match number_to_column(column) {
            Some(name) => name,
            None => continue,
        };
        let cell_name = format!("{column_name}{row}");
        match link {
            Link::External { target, tooltip } => {
                rel_id += 1;
                let location_attribute = match split_external_target(target).1 {
                    Some(location) => format!(" location=\"{}\"", escape_xml(location)),
                    None => "".to_string(),
                };
                let tooltip_attribute = get_tooltip_attribute(tooltip);
                hyperlinks_str.push(format!(
                    "<hyperlink ref=\"{cell_name}\" r:id=\"rId{rel_id}\"{location_attribute}{tooltip_attribute}/>"
                ));
            }
            Link::Internal { location, tooltip } => {
                let location = escape_xml(location);
                let tooltip_attribute = get_tooltip_attribute(tooltip);
                hyperlinks_str.push(format!(
                    "<hyperlink ref=\"{cell_name}\" location=\"{location}\"{tooltip_attribute}/>"
                ));
            }
        }
    }
    format!("<hyperlinks>{}</hyperlinks>", hyperlinks_str.join(""))
}

fn get_tooltip_attribute(tooltip: &Option<String>) -> String {
    match tooltip {
        Some(tooltip) => format!(" tooltip=\"{}\"", escape_xml(tooltip)),
        None => "".to_string(),
    }
}

/// The rels part of the worksheet (`xl/worksheets/_rels/sheetN.xml.rels`) holding one
/// relationship per external link, or `None` if the worksheet has no external links.
fn get_columns_xml(worksheet: &Worksheet) -> Vec<String> {
    let outline = &worksheet.outline.columns;
    if outline.groups().is_empty() {
        return worksheet.cols.iter()
            .map(|col| column_xml(col.min, col.max, Some(col), false, 0, false))
            .collect();
    }
    let markers: HashSet<_> = outline.groups().iter().filter(|group| group.collapsed)
        .map(|group| group.summary(worksheet.outline.summary_right))
        .filter(|marker| (1..=16_384).contains(marker))
        .collect();
    let mut boundaries = Vec::new();
    for col in &worksheet.cols {
        boundaries.extend([col.min, col.max.saturating_add(1)]);
    }
    for group in outline.groups() {
        boundaries.extend([group.first, group.last + 1]);
    }
    for &marker in &markers {
        boundaries.extend([marker, marker + 1]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let ordered = worksheet.cols.windows(2).all(|pair| pair[0].max < pair[1].min);
    let mut xml = Vec::new();
    for pair in boundaries.windows(2) {
        let min = pair[0];
        let max = pair[1] - 1;
        let col = if ordered {
            worksheet.cols.get(worksheet.cols.partition_point(|col| col.max < min))
                .filter(|col| col.min <= min)
        } else {
            worksheet.cols.iter().find(|col| (col.min..=col.max).contains(&min))
        };
        let level = outline.level_at(min);
        let collapsed = markers.contains(&min);
        if col.is_some() || level != 0 || collapsed {
            xml.push(column_xml(min, max, col, outline.hides(min), level, collapsed));
        }
    }
    xml
}

fn column_xml(
    min: i32,
    max: i32,
    col: Option<&ironcalc_base::types::Col>,
    outline_hidden: bool,
    level: u8,
    collapsed: bool,
) -> String {
    let mut xml = format!(r#"<col min="{min}" max="{max}""#);
    if let Some(col) = col {
        write!(xml, r#" width="{}" customWidth="{}""#, col.width, u8::from(col.custom_width)).unwrap();
        if let Some(style) = col.style {
            write!(xml, r#" style="{style}""#).unwrap();
        }
    } else {
        xml.push_str(r#" width="10""#);
    }
    if col.is_some_and(|col| col.hidden) || outline_hidden {
        xml.push_str(r#" hidden="1""#);
    }
    if level != 0 {
        write!(xml, r#" outlineLevel="{level}""#).unwrap();
    }
    if collapsed {
        xml.push_str(r#" collapsed="1""#);
    }
    xml.push_str("/>");
    xml
}

pub(crate) fn get_worksheet_xml_rels(worksheet: &Worksheet) -> Option<String> {
    let mut relationships_str: Vec<String> = vec![];
    let mut rel_id = 0;
    for (_, link) in get_sorted_links(worksheet) {
        if let Link::External { target, .. } = link {
            rel_id += 1;
            let target = escape_xml(split_external_target(target).0);
            relationships_str.push(format!(
                "<Relationship Id=\"rId{rel_id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{target}\" TargetMode=\"External\"/>"
            ));
        }
    }
    if relationships_str.is_empty() {
        return None;
    }
    Some(format!(
        "{XML_DECLARATION}\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>",
        relationships_str.join("")
    ))
}

fn get_formula_attribute(
    sheet_name: String,
    row: i32,
    column: i32,
    parsed_formula: &Node,
) -> String {
    let cell_ref = CellReferenceRC {
        sheet: sheet_name,
        row,
        column,
    };
    let formula = &to_excel_string(parsed_formula, &cell_ref);
    escape_xml(formula).to_string()
}

/// The formula of an array, CSE or dynamic. It keeps every implicit
/// intersection: nothing puts them back when the formula is read again.
fn get_array_formula_attribute(
    sheet_name: String,
    row: i32,
    column: i32,
    parsed_formula: &Node,
) -> String {
    let cell_ref = CellReferenceRC {
        sheet: sheet_name,
        row,
        column,
    };
    let formula = &to_excel_array_formula_string(parsed_formula, &cell_ref);
    escape_xml(formula).to_string()
}

fn write_sheet_data(
    worksheet: &Worksheet,
    parsed_formulas: &[(std::sync::Arc<Node>, StaticResult)],
    mut write_chunk: impl FnMut(&str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    const CHUNK_SIZE: usize = 64 * 1024;
    let xml = &mut String::with_capacity(CHUNK_SIZE);
    let row_styles: HashMap<_, _> = worksheet.rows.iter().map(|row| (row.r, row)).collect();

    // A row with no cells is still written when it has a height or is hidden.
    let mut row_indices = worksheet.sheet_data.rows();
    row_indices.extend(row_styles.keys());
    let outline = &worksheet.outline.rows;
    let markers: HashSet<_> = outline.groups().iter().filter(|g| g.collapsed)
        .map(|g| g.summary(worksheet.outline.summary_below))
        .filter(|marker| (1..=1_048_576).contains(marker)).collect();
    row_indices.extend(outline.groups().iter().take_while(|g| g.depth == 1)
        .flat_map(|g| g.first..=g.last));
    row_indices.extend(markers.iter().copied());
    row_indices.sort_unstable();
    row_indices.dedup();
    for row_index in row_indices {
        write!(xml, "<row r=\"{row_index}\"").unwrap();
        let row_style = row_styles.get(&row_index);
        if row_style.is_some_and(|row| row.hidden) || outline.hides(row_index) {
            xml.push_str(r#" hidden="1""#);
        }
        let level = outline.level_at(row_index);
        if level != 0 {
            write!(xml, r#" outlineLevel="{level}""#).unwrap();
        }
        if markers.contains(&row_index) {
            xml.push_str(r#" collapsed="1""#);
        }
        if let Some(row_style) = row_style {
            write!(
                xml,
                r#" s="{}" ht="{}" customHeight="{}" customFormat="{}""#,
                row_style.s,
                row_style.height,
                i32::from(row_style.custom_height),
                i32::from(row_style.custom_format),
            )
            .unwrap();
        }
        xml.push('>');
        for (column_index, cell) in worksheet.sheet_data.cells_in_row(row_index) {
            let column_name = number_to_column(column_index).unwrap();
            if let Cell::ArrayFormula {
                f,
                s,
                r,
                v,
                kind: ArrayKind::Cse,
                ..
            } = &*cell
            {
                if let Some(definition) = parsed_formulas
                    .get(*f as usize)
                    .and_then(|(node, _)| DataTableDefinition::from_formula(node))
                {
                    write_data_table(xml, row_index, column_index, *r, *s, v, definition);
                    continue;
                }
            }
            match &*cell {
                Cell::EmptyCell { s } => {
                    // they only hold the style
                    let style = get_cell_style_attribute(*s);
                    write!(xml, "<c r=\"{column_name}{row_index}\"{style}/>").unwrap();
                }
                Cell::BooleanCell { v, s }
                | Cell::SpillCell {
                    v: SpillValue::Boolean(v),
                    s,
                    ..
                } => {
                    // <c r="A8" t="b" s="1">
                    //     <v>1</v>
                    // </c>
                    let b = i32::from(*v);
                    let style = get_cell_style_attribute(*s);
                    write!(
                        xml,
                        "<c r=\"{column_name}{row_index}\" t=\"b\"{style}><v>{b}</v></c>"
                    )
                    .unwrap();
                }
                Cell::NumberCell { v, s }
                | Cell::SpillCell {
                    v: SpillValue::Number(v),
                    s,
                    ..
                } => {
                    // Normally the type number is left out. Example:
                    // <c r="C6" s="1">
                    //     <v>3</v>
                    // </c>
                    let style = get_cell_style_attribute(*s);
                    write!(
                        xml,
                        "<c r=\"{column_name}{row_index}\"{style}><v>{v}</v></c>"
                    )
                    .unwrap();
                }
                Cell::ErrorCell { ei, s }
                | Cell::SpillCell {
                    v: SpillValue::Error(ei),
                    s,
                    ..
                } => {
                    let style = get_cell_style_attribute(*s);
                    write!(
                        xml,
                        "<c r=\"{column_name}{row_index}\" t=\"e\"{style}><v>{ei}</v></c>"
                    )
                    .unwrap();
                }
                Cell::SharedString { si, s } => {
                    // Example:
                    // <c r="A1" s="1" t="s">
                    //    <v>5</v>
                    // </c>
                    // Cell on A1 contains a string (t="s") of style="1". The string is the 6th in the list of shared strings
                    let style = get_cell_style_attribute(*s);
                    write!(
                        xml,
                        "<c r=\"{column_name}{row_index}\" t=\"s\"{style}><v>{si}</v></c>"
                    )
                    .unwrap();
                }
                Cell::CellFormula {
                    f,
                    s,
                    v: FormulaValue::Unevaluated,
                } => {
                    let style = get_cell_style_attribute(*s);
                    let formula = get_formula_attribute(
                        worksheet.get_name(), row_index, column_index, &parsed_formulas[*f as usize].0,
                    );
                    write!(xml, r#"<c r="{column_name}{row_index}"{style}><f>{formula}</f></c>"#).unwrap();
                }
                Cell::ArrayFormula {
                    f,
                    s,
                    r,
                    kind,
                    v: FormulaValue::Unevaluated,
                } => {
                    let Some(range) = get_range_str(row_index, column_index, r.0, r.1) else {
                        continue;
                    };
                    let style = get_cell_style_attribute(*s);
                    let cm = if matches!(kind, ArrayKind::Dynamic) { r#" cm="1""# } else { "" };
                    let formula = get_array_formula_attribute(
                        worksheet.get_name(), row_index, column_index, &parsed_formulas[*f as usize].0,
                    );
                    write!(xml, r#"<c r="{column_name}{row_index}"{style}{cm}><f t="array" ref="{range}">{formula}</f></c>"#).unwrap();
                }
                Cell::CellFormula { f, v, s } => {
                    let style = get_cell_style_attribute(*s);
                    let kind = match v {
                        FormulaValue::Boolean(_) => r#" t="b""#,
                        FormulaValue::Number(_) => "",
                        FormulaValue::Text(_) => r#" t="str""#,
                        FormulaValue::Error { .. } => r#" t="e""#,
                        FormulaValue::Unevaluated => unreachable!("handled above"),
                    };
                    let formula = get_formula_attribute(
                        worksheet.get_name(),
                        row_index,
                        column_index,
                        &parsed_formulas[*f as usize].0,
                    );
                    write!(
                        xml,
                        r#"<c r="{column_name}{row_index}"{kind}{style}><f>{formula}</f><v>"#
                    )
                    .unwrap();
                    match v {
                        FormulaValue::Boolean(value) => xml.push(if *value { '1' } else { '0' }),
                        FormulaValue::Number(value) => write!(xml, "{value}").unwrap(),
                        FormulaValue::Text(value) => xml.push_str(&escape_xml(value)),
                        FormulaValue::Error { ei, .. } => write!(xml, "{ei}").unwrap(),
                        FormulaValue::Unevaluated => unreachable!("handled above"),
                    }
                    xml.push_str("</v></c>");
                }
                Cell::SpillCell {
                    v: SpillValue::Text(v),
                    s,
                    ..
                } => {
                    // inline string
                    // <c r="C6" t="str" s="5">
                    //   <v>Hello world!</v>
                    // </c>
                    let style = get_cell_style_attribute(*s);
                    let escaped_v = escape_xml(v);
                    write!(
                        xml,
                        "<c r=\"{column_name}{row_index}\" t=\"str\"{style}><v>{escaped_v}</v></c>"
                    )
                    .unwrap();
                }
                // The difference between dynamic and array formulas is that dynamic formulas have cm="1"
                Cell::ArrayFormula {
                    f,
                    v: FormulaValue::Boolean(v),
                    s,
                    r,
                    kind,
                } => {
                    // Dynamic: <c r="D1" s="3" t="b" cm="1">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>TRUE</v>
                    //          </c>
                    // CSE:     <c r="D1" s="3" t="b">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>TRUE</v>
                    //          </c>
                    let node = match parsed_formulas.get(*f as usize) {
                        Some(node) => node,
                        None => continue,
                    };
                    let formula = get_array_formula_attribute(
                        worksheet.get_name(),
                        row_index,
                        column_index,
                        &node.0,
                    );
                    let style = get_cell_style_attribute(*s);
                    let range = match get_range_str(row_index, column_index, r.0, r.1) {
                        Some(range) => range,
                        None => continue,
                    };
                    let b = i32::from(*v);
                    let cm = if matches!(kind, ArrayKind::Dynamic) {
                        r#" cm="1""#
                    } else {
                        ""
                    };
                    write!(xml,
                        r#"<c r="{column_name}{row_index}"{style} t="b"{cm}><f t="array" ref="{range}">{formula}</f><v>{b}</v></c>"#
                    ).unwrap();
                }
                Cell::ArrayFormula {
                    f,
                    v: FormulaValue::Number(v),
                    s,
                    r,
                    kind,
                } => {
                    // Dynamic: <c r="D1" s="3" cm="1">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>123</v>
                    //          </c>
                    // CSE:     <c r="D1" s="3">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>123</v>
                    //          </c>
                    let node = match parsed_formulas.get(*f as usize) {
                        Some(node) => node,
                        None => continue,
                    };
                    let formula = get_array_formula_attribute(
                        worksheet.get_name(),
                        row_index,
                        column_index,
                        &node.0,
                    );
                    let style = get_cell_style_attribute(*s);
                    let range = match get_range_str(row_index, column_index, r.0, r.1) {
                        Some(range) => range,
                        None => continue,
                    };
                    let cm = if matches!(kind, ArrayKind::Dynamic) {
                        r#" cm="1""#
                    } else {
                        ""
                    };
                    write!(xml,
                        r#"<c r="{column_name}{row_index}"{style}{cm}><f t="array" ref="{range}">{formula}</f><v>{v}</v></c>"#
                    ).unwrap();
                }
                Cell::ArrayFormula {
                    f,
                    v: FormulaValue::Text(v),
                    s,
                    r,
                    kind,
                } => {
                    // Dynamic: <c r="D1" s="3" t="str" cm="1">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>Hello world!</v>
                    //          </c>
                    // CSE:     <c r="D1" s="3" t="str">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>Hello world!</v>
                    //          </c>
                    let node = match parsed_formulas.get(*f as usize) {
                        Some(node) => node,
                        None => continue,
                    };
                    let formula = get_array_formula_attribute(
                        worksheet.get_name(),
                        row_index,
                        column_index,
                        &node.0,
                    );
                    let style = get_cell_style_attribute(*s);
                    let range = match get_range_str(row_index, column_index, r.0, r.1) {
                        Some(range) => range,
                        None => continue,
                    };
                    let escaped_v = escape_xml(v);
                    let cm = if matches!(kind, ArrayKind::Dynamic) {
                        r#" cm="1""#
                    } else {
                        ""
                    };
                    write!(xml,
                        r#"<c r="{column_name}{row_index}"{style} t="str"{cm}><f t="array" ref="{range}">{formula}</f><v>{escaped_v}</v></c>"#
                    ).unwrap();
                }
                Cell::ArrayFormula {
                    f,
                    v: FormulaValue::Error { ei, .. },
                    s,
                    r,
                    kind,
                } => {
                    // Dynamic: <c r="D1" s="3" t="e" cm="1">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>#N/A!</v>
                    //          </c>
                    // CSE:     <c r="D1" s="3" t="e">
                    //            <f t="array" ref="D1:D5">A1:A5</f>
                    //            <v>#N/A!</v>
                    //          </c>
                    let node = match parsed_formulas.get(*f as usize) {
                        Some(node) => node,
                        None => continue,
                    };
                    let formula = get_array_formula_attribute(
                        worksheet.get_name(),
                        row_index,
                        column_index,
                        &node.0,
                    );
                    let style = get_cell_style_attribute(*s);
                    let range = match get_range_str(row_index, column_index, r.0, r.1) {
                        Some(range) => range,
                        None => continue,
                    };
                    let cm = if matches!(kind, ArrayKind::Dynamic) {
                        r#" cm="1""#
                    } else {
                        ""
                    };
                    write!(xml,
                        r#"<c r="{column_name}{row_index}"{style} t="e"{cm}><f t="array" ref="{range}">{formula}</f><v>{ei}</v></c>"#
                    ).unwrap();
                }
            }
        }
        xml.push_str("</row>");
        if xml.len() >= CHUNK_SIZE {
            write_chunk(xml)?;
            xml.clear();
        }
    }
    write_chunk(xml)
}

pub struct WorksheetXml<'a> {
    pub header: String,
    pub tail: String,
    worksheet: &'a Worksheet,
    parsed_formulas: &'a [(std::sync::Arc<Node>, StaticResult)],
}

impl WorksheetXml<'_> {
    pub fn write_to(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        self.write_to_with_properties(writer, false, "")
    }

    pub fn write_to_with_properties(
        &self,
        writer: &mut impl std::io::Write,
        filtered: bool,
        additional_properties: &str,
    ) -> std::io::Result<()> {
        let color = &self.worksheet.color;
        let outline = &self.worksheet.outline;
        if color.is_some() || filtered || !additional_properties.is_empty()
            || *outline != WorksheetOutline::default()
        {
            let offset = self.header.find("<dimension ").ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Missing worksheet dimension",
                )
            })?;
            let (root, content) = self.header.split_at(offset);
            let filter_mode = if filtered { r#" filterMode="1""# } else { "" };
            let tab_color = get_color_xml(color, "tabColor");
            let outline_xml = if *outline == WorksheetOutline::default() {
                String::new()
            } else {
                format!(r#"<outlinePr summaryBelow="{}" summaryRight="{}" showOutlineSymbols="{}" applyStyles="{}"/>"#,
                    u8::from(outline.summary_below), u8::from(outline.summary_right),
                    u8::from(outline.show_symbols), u8::from(outline.apply_styles))
            };
            writer.write_all(root.as_bytes())?;
            write!(
                writer,
                "<sheetPr{filter_mode}>{tab_color}{outline_xml}{additional_properties}</sheetPr>"
            )?;
            writer.write_all(content.as_bytes())?;
        } else {
            writer.write_all(self.header.as_bytes())?;
        }
        writer.write_all(b"<sheetData>")?;
        write_sheet_data(self.worksheet, self.parsed_formulas, |chunk| {
            writer.write_all(chunk.as_bytes())
        })?;
        writer.write_all(b"</sheetData>")?;
        writer.write_all(self.tail.as_bytes())
    }
}

pub(crate) fn get_worksheet_xml<'a>(
    worksheet: &'a Worksheet,
    parsed_formulas: &'a [(std::sync::Arc<Node>, StaticResult)],
    dimension: &str,
    is_sheet_selected: bool,
) -> WorksheetXml<'a> {
    let cols_str = get_columns_xml(worksheet);
    let mut merged_cells_str: Vec<String> = vec![];

    for merged_cell in &worksheet.merged_cells {
        let first_column = number_to_column(merged_cell.column).unwrap_or("A".to_string());
        let last_column = number_to_column(merged_cell.last_column()).unwrap_or("A".to_string());
        merged_cells_str.push(format!(
            "<mergeCell ref=\"{first_column}{}:{last_column}{}\"/>",
            merged_cell.row,
            merged_cell.last_row()
        ))
    }
    let merged_cells_count = merged_cells_str.len();

    let cols = cols_str.join("");
    let cols = if cols.is_empty() {
        "".to_string()
    } else {
        format!("<cols>{cols}</cols>")
    };

    let tab_selected = if is_sheet_selected {
        " tabSelected=\"1\""
    } else {
        ""
    };

    let show_outline = if worksheet.outline.show_symbols { "" } else { r#" showOutlineSymbols="0""# };
    let show_grid_lines = if !worksheet.show_grid_lines {
        " showGridLines=\"0\""
    } else {
        ""
    };

    // IronCalc does not keep track of the selection: it is always A1.
    let active_cell = "A1";
    let sqref = "A1";

    let merge_cells_section = if merged_cells_count > 0 {
        format!(
            "<mergeCells count=\"{}\">{}</mergeCells>",
            merged_cells_count,
            merged_cells_str.join("")
        )
    } else {
        "".to_string()
    };

    let frozen_rows = worksheet.frozen_rows;
    let frozen_columns = worksheet.frozen_columns;

    let pane = if frozen_rows > 0 && frozen_columns > 0 {
        // There are both frozen rows and columns. There are four panes.
        // The first column is the first column after the last frozen column.
        let first_column = number_to_column(frozen_columns + 1).unwrap_or("A".to_string());
        // This is the top left cell of the bottom right pane.
        let top_left_cell = format!("{}{}", first_column, frozen_rows + 1);
        // The meaning of the next two is irrelevant for IronCalc.
        let top_right_active_cell = format!("{first_column}1");
        let bottom_left_active_cell = format!("A{}", frozen_rows + 1);
        // The bottom right active cell is the "true" selected cell and it does not need to reside on this pane.
        format!(
            "<pane xSplit=\"{frozen_columns}\" ySplit=\"{frozen_rows}\" topLeftCell=\"{top_left_cell}\" activePane=\"bottomRight\" state=\"frozen\"/>\
             <selection pane=\"topRight\" activeCell=\"{top_right_active_cell}\" sqref=\"{top_right_active_cell}\"/>\
             <selection pane=\"bottomLeft\" activeCell=\"{bottom_left_active_cell}\" sqref=\"{bottom_left_active_cell}\"/>\
             <selection pane=\"bottomRight\" activeCell=\"{active_cell}\" sqref=\"{sqref}\"/>",
        )
    } else if frozen_rows > 0 {
        // Only frozen rows
        let top_left_cell = format!("A{}", frozen_rows + 1);
        format!(
            "<pane ySplit=\"{frozen_rows}\" topLeftCell=\"{top_left_cell}\" activePane=\"bottomLeft\" state=\"frozen\"/>\
            <selection pane=\"bottomLeft\" activeCell=\"{active_cell}\" sqref=\"{sqref}\"/>",
        )
    } else if frozen_columns > 0 {
        let top_left_cell = format!(
            "{}1",
            number_to_column(frozen_columns + 1).unwrap_or("A".to_string())
        );
        format!(
            "<pane xSplit=\"{frozen_columns}\" topLeftCell=\"{top_left_cell}\" activePane=\"topRight\" state=\"frozen\"/>\
             <selection pane=\"topRight\" activeCell=\"{active_cell}\" sqref=\"{sqref}\"/>"
        )
    } else {
        // No frozen rows or columns
        format!(r#"<selection activeCell="{active_cell}" sqref="{sqref}"/>"#)
    };

    let (cf_sections, mut extensions) =
        get_conditional_formatting_xml(&worksheet.conditional_formatting);

    let rows = render_axis(
        "rows",
        &worksheet.outline.rows,
        1_048_576,
        worksheet.rows.iter().filter(|row| row.hidden).map(|row| (row.r, row.r)),
    );
    let columns = render_axis(
        "columns",
        &worksheet.outline.columns,
        16_384,
        worksheet.cols.iter().filter(|column| column.hidden).map(|column| (column.min, column.max)),
    );
    if !rows.is_empty() || !columns.is_empty() {
        let extension = format!(
            r#"<ext uri="{OUTLINE_VISIBILITY_NS}"><rc:outline xmlns:rc="{OUTLINE_VISIBILITY_NS}">{rows}{columns}</rc:outline></ext>"#
        );
        if let Some(end) = extensions.strip_suffix("</extLst>") {
            let offset = end.len();
            extensions.insert_str(offset, &extension);
        } else {
            extensions = format!("<extLst>{extension}</extLst>");
        }
    }

    let hyperlinks_section = get_hyperlinks_section(worksheet);

    let header = format!(
        "{XML_DECLARATION}\
<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
  <dimension ref=\"{dimension}\"/>\
  <sheetViews>\
    <sheetView workbookViewId=\"0\"{show_grid_lines}{tab_selected}{show_outline}>\
        {pane}\
    </sheetView>\
  </sheetViews>\
  {cols}\
  "
    );
    let tail = format!(
        "{merge_cells_section}\
  {cf_sections}\
  {hyperlinks_section}\
  {extensions}\
</worksheet>"
    );
    WorksheetXml {
        header,
        tail,
        worksheet,
        parsed_formulas,
    }
}
