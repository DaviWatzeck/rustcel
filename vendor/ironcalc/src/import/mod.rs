mod conditional_formatting;
mod metadata;
pub(crate) mod shared_strings;
mod sheet_data;
mod styles;
mod tables;
mod theme;
mod util;
mod workbook;
mod worksheets;
mod xml;

pub use shared_strings::decode_xlsx_escapes;

use std::{
    collections::HashMap,
    fs,
    io::{BufReader, Cursor, Read, Seek},
};

use xml::XmlNode;

use ironcalc_base::{
    expressions::{
        parser::{new_parser_english, stringify::to_english_string},
        types::CellReferenceRC,
    },
    types::{Metadata, Workbook, WorkbookSettings},
    Model,
};

use crate::error::XlsxError;

use shared_strings::{read_shared_strings, SharedStringTable};

use metadata::load_metadata;
use styles::load_styles;
use util::get_attribute;
use workbook::load_workbook;
use worksheets::{load_sheets, Relationship};

fn load_relationships<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<HashMap<String, Relationship>, XlsxError> {
    let file = archive.by_name("xl/_rels/workbook.xml.rels")?;
    let doc = XmlNode::parse(BufReader::new(file))?;
    let nodes: Vec<&XmlNode> = doc
        .descendants()
        .filter(|n| n.has_tag_name("Relationship"))
        .collect();
    let mut rels = HashMap::new();
    for node in nodes {
        rels.insert(
            get_attribute(node, "Id")?.to_string(),
            Relationship {
                rel_type: get_attribute(node, "Type")?.to_string(),
                target: get_attribute(node, "Target")?.to_string(),
            },
        );
    }
    Ok(rels)
}

fn resolve_theme_path(rels: &HashMap<String, Relationship>) -> Option<String> {
    let target = rels
        .values()
        .find(|r| r.rel_type.ends_with("/theme"))?
        .target
        .clone();
    Some(if let Some(absolute) = target.strip_prefix('/') {
        absolute.to_string()
    } else {
        format!("xl/{target}")
    })
}

// FIXME: This is a bit of a HACK. We basically re-parse all the defined names assuming the context is `A1`
// and there is no tables or defined names.
fn reparse_formula_hack(formula: &str, worksheets: &[String]) -> Result<String, XlsxError> {
    let defined_names = Vec::new();
    let tables = HashMap::new();
    let mut parser = new_parser_english(worksheets.to_owned(), defined_names, tables);
    let cell_reference = CellReferenceRC {
        sheet: worksheets[0].clone(),
        column: 1,
        row: 1,
    };
    let t = parser.parse(formula, &cell_reference);

    Ok(to_english_string(&t, &cell_reference))
}

fn load_xlsx_from_reader<R: Read + std::io::Seek>(
    name: String,
    reader: R,
    locale: &str,
    tz: &str,
) -> Result<Workbook, XlsxError> {
    let mut archive = zip::ZipArchive::new(reader)?;
    load_xlsx_archive(name, &mut archive, locale, tz, None, None, None)
        .map(|(workbook, _)| workbook)
}

fn load_xlsx_archive<R: Read + Seek>(
    name: String,
    archive: &mut zip::ZipArchive<R>,
    locale: &str,
    tz: &str,
    sheet_metadata: Option<&mut HashMap<String, String>>,
    progress: Option<&mut dyn FnMut(u64, u64)>,
    parallel_source: Option<&[u8]>,
) -> Result<(Workbook, bool), XlsxError> {
    let mut shared_strings = SharedStringTable::new(read_shared_strings(archive)?);
    let mut workbook = load_workbook(archive)?;
    let rels = load_relationships(archive)?;
    let theme_path = resolve_theme_path(&rels);
    let theme = theme::load(archive, theme_path.as_deref());
    let mut tables = HashMap::new();
    // Styles must be loaded before the worksheets: conditional-formatting rules
    // stored in x14 `extLst` extensions carry inline `<x14:dxf>` formats that we
    // append to `styles.dxfs`, referencing them back by index from the rule.
    let mut styles = load_styles(archive, &theme)?;
    let (worksheets, formula_cache_complete) = load_sheets(
        archive,
        &rels,
        &workbook,
        &mut tables,
        &mut shared_strings,
        &theme,
        &mut styles.dxfs,
        sheet_metadata,
        progress,
        parallel_source,
    )?;
    // reparse formulas in defined names, since they may refer to sheets and tables that have been loaded
    let worksheet_names = worksheets
        .iter()
        .map(|s| s.name.clone())
        .collect::<Vec<_>>();
    for dn in &mut workbook.defined_names {
        if !dn.has_broken_reference() {
            dn.formula = reparse_formula_hack(&dn.formula, &worksheet_names)?;
        }
    }
    let metadata = match load_metadata(archive) {
        Ok(metadata) => metadata,
        Err(_) => {
            // In case there is no metadata, add some
            Metadata {
                application: "Unknown application".to_string(),
                app_version: "".to_string(),
                creator: "".to_string(),
                last_modified_by: "".to_string(),
                created: "".to_string(),
                last_modified: "".to_string(),
            }
        }
    };
    Ok((
        Workbook {
            shared_strings: shared_strings.into_strings(),
            defined_names: workbook.defined_names,
            worksheets,
            styles,
            name,
            settings: WorkbookSettings {
                tz: tz.to_string(),
                locale: locale.to_string(),
            },
            metadata,
            tables,
            theme,
        },
        formula_cache_complete,
    ))
}

// Imports a file from disk into an internal representation
fn load_from_excel(file_name: &str, locale: &str, tz: &str) -> Result<Workbook, XlsxError> {
    let file_path = std::path::Path::new(file_name);
    let file = fs::File::open(file_path)?;
    let reader = BufReader::new(file);
    let name = file_path
        .file_stem()
        .ok_or_else(|| XlsxError::IO("Could not extract workbook name".to_string()))?
        .to_string_lossy()
        .to_string();
    load_xlsx_from_reader(name, reader, locale, tz)
}

/// Loads a [Workbook] from the bytes of an xlsx file.
/// This is useful, for instance, when bytes are transferred over the network
pub fn load_from_xlsx_bytes(
    bytes: &[u8],
    name: &str,
    locale: &str,
    tz: &str,
) -> Result<Workbook, XlsxError> {
    let cursor = Cursor::new(bytes);
    let reader = BufReader::new(cursor);
    load_xlsx_from_reader(name.to_string(), reader, locale, tz)
}

/// Loads a [Model] from an xlsx file
pub fn load_from_xlsx<'a>(
    file_name: &str,
    locale: &str,
    tz: &str,
    language: &'a str,
) -> Result<Model<'a>, XlsxError> {
    let workbook = load_from_excel(file_name, locale, tz)?;
    Model::from_workbook(workbook, language).map_err(XlsxError::Workbook)
}

/// Loads a model and the XML outside of each worksheet's cell data, keyed by
/// the archive path. Both come from the same reading of each worksheet part.
pub fn load_with_sheet_metadata<'a, R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: String,
    locale: &str,
    tz: &str,
    language: &'a str,
) -> Result<(Model<'a>, HashMap<String, String>), XlsxError> {
    let mut sheet_metadata = HashMap::new();
    let (workbook, _) = load_xlsx_archive(
        name,
        archive,
        locale,
        tz,
        Some(&mut sheet_metadata),
        None,
        None,
    )?;
    let model = Model::from_workbook(workbook, language).map_err(XlsxError::Workbook)?;
    Ok((model, sheet_metadata))
}

/// Reads workbook data and worksheet metadata. Progress counts uncompressed worksheet bytes.
pub fn load_workbook_with_sheet_progress<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: String,
    locale: &str,
    tz: &str,
    mut progress: impl FnMut(u64, u64),
) -> Result<(Workbook, HashMap<String, String>, bool), XlsxError> {
    let mut metadata = HashMap::new();
    let (workbook, cached) = load_xlsx_archive(
        name,
        archive,
        locale,
        tz,
        Some(&mut metadata),
        Some(&mut progress),
        None,
    )?;
    Ok((workbook, metadata, cached))
}

/// Reads an XLSX snapshot and allows independent worksheet streams to run concurrently.
pub fn load_workbook_snapshot_with_sheet_progress(
    source: &[u8],
    name: String,
    locale: &str,
    tz: &str,
    mut progress: impl FnMut(u64, u64),
) -> Result<(Workbook, HashMap<String, String>, bool), XlsxError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(source))?;
    let mut metadata = HashMap::new();
    let (workbook, cached) = load_xlsx_archive(
        name,
        &mut archive,
        locale,
        tz,
        Some(&mut metadata),
        Some(&mut progress),
        Some(source),
    )?;
    Ok((workbook, metadata, cached))
}

/// Loads a [Model] from an `ic` file (a file in the IronCalc internal representation)
pub fn load_from_icalc<'a>(file_name: &str, language_id: &'a str) -> Result<Model<'a>, XlsxError> {
    let contents = fs::read(file_name)
        .map_err(|e| XlsxError::IO(format!("Could not extract workbook name: {e}")))?;
    let workbook: Workbook = bitcode::decode(&contents)
        .map_err(|e| XlsxError::IO(format!("Failed to decode file: {e}")))?;
    Model::from_workbook(workbook, language_id).map_err(XlsxError::Workbook)
}

#[cfg(test)]
mod zip_input_tests {
    use super::{load_from_xlsx_bytes, XlsxError};

    #[test]
    fn malformed_zip_inputs_remain_zip_errors() {
        for bytes in [b"".as_slice(), b"not a ZIP archive", b"PK\x03\x04"] {
            let result = load_from_xlsx_bytes(bytes, "invalid", "en", "UTC");
            assert!(matches!(result, Err(XlsxError::Zip(_))));
        }
    }
}
