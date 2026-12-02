#![allow(clippy::unwrap_used)]

mod _rels;
mod conditional_formatting;
mod doc_props;
mod dxfs_styles;
mod escape;
mod shared_strings;
mod styles;
mod styles_util;
mod theme;
mod workbook;
mod workbook_xml_rels;
mod worksheets;
mod xml_constants;

pub use escape::escape_xml;

use std::io::BufWriter;
use std::{
    fs,
    io::{Seek, Write},
};

use ironcalc_base::expressions::utils::number_to_column;
use ironcalc_base::types::{SheetState, Workbook};
use ironcalc_base::{Model, get_milliseconds_since_epoch};

use self::xml_constants::XML_DECLARATION;

use crate::error::XlsxError;

#[cfg(test)]
mod test;

fn get_content_types_xml(workbook: &Workbook) -> String {
    // A list of all files in the zip
    let mut content = vec![
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#.to_string(),
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#.to_string(),
        r#"<Default Extension="xml" ContentType="application/xml"/>"#.to_string(),
        r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#.to_string(),
    ];
    for worksheet in 0..workbook.worksheets.len() {
        let sheet = format!(
            r#"<Override PartName="/xl/worksheets/sheet{}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
            worksheet + 1
        );
        content.push(sheet);
    }
    content.push(
        r#"<Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#.to_string(),
    );
    content.extend([
        r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#.to_string(),
        r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>"#.to_string(),
        r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/>"#.to_string(),
        r#"<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#.to_string(),
        r#"<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#.to_string(),
        r#"</Types>"#.to_string(),
    ]);
    format!("{XML_DECLARATION}\n{}", content.join(""))
}

/// Exports a model to an xlsx file
pub fn save_to_xlsx(model: &Model, file_name: &str) -> Result<(), XlsxError> {
    let file_path = std::path::Path::new(&file_name);
    if file_path.exists() {
        return Err(XlsxError::IO(format!("file {file_name} already exists")));
    }
    let file = fs::File::create(file_path).unwrap();
    let writer = BufWriter::new(file);
    save_xlsx_to_writer(model, writer)?;

    Ok(())
}

pub fn save_xlsx_to_writer<W: Write + Seek>(model: &Model, writer: W) -> Result<W, XlsxError> {
    save_xlsx_with_sheet_progress(model, writer, || {})
}

pub fn save_xlsx_with_sheet_progress<W: Write + Seek>(
    model: &Model,
    writer: W,
    mut sheet_written: impl FnMut(),
) -> Result<W, XlsxError> {
    let mut zip = zip::ZipWriter::new(writer);
    write_xlsx_parts_streamed(model, &mut zip, |zip, name, part| {
        zip.start_file(name, zip::write::SimpleFileOptions::default())?;
        match part {
            XlsxPart::Xml(xml) => zip.write_all(xml.as_bytes())?,
            XlsxPart::Worksheet(sheet) => {
                sheet.write_to(zip)?;
                sheet_written();
            }
        }
        Ok(())
    })?;
    Ok(zip.finish()?)
}

/// Generates the standard XLSX XML parts and delegates their writing to the caller.
/// The caller can add more parts before finishing the ZIP archive.
pub fn write_xlsx_parts<W: Write + Seek>(
    model: &Model,
    zip: &mut zip::ZipWriter<W>,
    mut write_part: impl FnMut(&mut zip::ZipWriter<W>, &str, String) -> Result<(), XlsxError>,
) -> Result<(), XlsxError> {
    write_xlsx_parts_streamed(model, zip, |zip, name, part| {
        let xml = match part {
            XlsxPart::Xml(xml) => xml,
            XlsxPart::Worksheet(sheet) => {
                let mut xml = Vec::new();
                sheet.write_to(&mut xml)?;
                String::from_utf8(xml).expect("the XML writer emits UTF-8")
            }
        };
        write_part(zip, name, xml)
    })
}

pub use worksheets::WorksheetXml;

pub enum XlsxPart<'a> {
    Xml(String),
    Worksheet(WorksheetXml<'a>),
}

/// Passes sheet headers and tails to the caller without materializing all cells as XML.
pub fn write_xlsx_parts_streamed<W: Write + Seek>(
    model: &Model,
    zip: &mut zip::ZipWriter<W>,
    mut write_part: impl FnMut(&mut zip::ZipWriter<W>, &str, XlsxPart<'_>) -> Result<(), XlsxError>,
) -> Result<(), XlsxError> {
    let workbook = &model.workbook;
    // IronCalc does not keep track of the selected sheet: the active tab is
    // the first visible sheet.
    let selected_sheet = workbook
        .worksheets
        .iter()
        .position(|ws| ws.state == SheetState::Visible)
        .unwrap_or(0) as u32;
    let options = zip::write::SimpleFileOptions::default();
    let mut write_xml = |zip: &mut zip::ZipWriter<W>, name: &str, xml: String| {
        write_part(zip, name, XlsxPart::Xml(xml))
    };

    // root folder
    write_xml(zip, "[Content_Types].xml", get_content_types_xml(workbook))?;

    zip.add_directory("docProps", options)?;
    write_xml(zip, "docProps/app.xml", doc_props::get_app_xml(workbook))?;
    let milliseconds = get_milliseconds_since_epoch();
    write_xml(
        zip,
        "docProps/core.xml",
        doc_props::get_core_xml(workbook, milliseconds)?,
    )?;

    // Package-relationship item
    zip.add_directory("_rels", options)?;
    write_xml(zip, "_rels/.rels", _rels::get_dot_rels(workbook))?;

    zip.add_directory("xl", options)?;
    write_xml(
        zip,
        "xl/sharedStrings.xml",
        shared_strings::get_shared_strings_xml(workbook),
    )?;
    write_xml(zip, "xl/styles.xml", styles::get_styles_xml(workbook))?;
    write_xml(
        zip,
        "xl/workbook.xml",
        workbook::get_workbook_xml(workbook, selected_sheet),
    )?;
    write_xml(
        zip,
        "xl/metadata.xml",
        include_str!("metadata.xml").to_owned(),
    )?;

    zip.add_directory("xl/theme", options)?;
    write_xml(
        zip,
        "xl/theme/theme1.xml",
        theme::get_theme_xml(&workbook.theme),
    )?;

    zip.add_directory("xl/_rels", options)?;
    write_xml(
        zip,
        "xl/_rels/workbook.xml.rels",
        workbook_xml_rels::get_workbook_xml_rels(workbook),
    )?;

    zip.add_directory("xl/worksheets", options)?;
    // sheet rels parts (one per sheet with external hyperlinks)
    let mut has_worksheet_rels = false;
    for (sheet_index, worksheet) in workbook.worksheets.iter().enumerate() {
        if let Some(rels_xml) = worksheets::get_worksheet_xml_rels(worksheet) {
            if !has_worksheet_rels {
                zip.add_directory("xl/worksheets/_rels", options)?;
                has_worksheet_rels = true;
            }
            write_xml(
                zip,
                &format!("xl/worksheets/_rels/sheet{}.xml.rels", sheet_index + 1),
                rels_xml,
            )?;
        }
    }
    for (sheet_index, worksheet) in workbook.worksheets.iter().enumerate() {
        let id = sheet_index + 1;
        let dimension = model
            .workbook
            .worksheet(sheet_index as u32)
            .unwrap()
            .dimension();
        let column_min_str = number_to_column(dimension.min_column).unwrap();
        let column_max_str = number_to_column(dimension.max_column).unwrap();
        let min_row = dimension.min_row;
        let max_row = dimension.max_row;
        let sheet_dimension_str = &format!("{column_min_str}{min_row}:{column_max_str}{max_row}");
        let is_sheet_selected = selected_sheet as usize == sheet_index;
        write_part(
            zip,
            &format!("xl/worksheets/sheet{id}.xml"),
            XlsxPart::Worksheet(worksheets::get_worksheet_xml(
                worksheet,
                &model.parsed_formulas[sheet_index],
                sheet_dimension_str,
                is_sheet_selected,
            )),
        )?;
    }

    Ok(())
}

/// Exports a model to an icalc file
pub fn save_to_icalc(model: &Model, file_name: &str) -> Result<(), XlsxError> {
    let file_path = std::path::Path::new(&file_name);
    if file_path.exists() {
        return Err(XlsxError::IO(format!("file {file_name} already exists")));
    }
    let s = bitcode::encode(&model.workbook);
    let mut file = fs::File::create(file_path)?;
    file.write_all(&s)?;

    Ok(())
}
