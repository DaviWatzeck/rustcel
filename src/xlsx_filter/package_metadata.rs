use super::{Result, attr, read_xml};
use quick_xml::{Reader, escape::escape, events::Event};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const CONTENT_TYPES: &str = "[Content_Types].xml";
const PACKAGE_RELS: &str = "_rels/.rels";
const WORKBOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
const CUSTOM_PROPERTIES: &str = "docProps/custom.xml";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

#[derive(Default)]
pub(crate) struct PackageMetadata {
    parts: BTreeMap<String, Vec<u8>>,
    types: String,
    package_rels: String,
    workbook_rels: String,
}

impl PackageMetadata {
    pub(crate) fn preserves(name: &str) -> bool {
        name == CUSTOM_PROPERTIES
            || (name.starts_with("customXml/")
                && name
                    .split('/')
                    .all(|segment| !matches!(segment, "" | "." | ".."))
                && (name.ends_with(".xml") || name.ends_with(".rels")))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub(crate) fn read(
        archive: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
        names: &[String],
    ) -> Result<Self> {
        let mut metadata = Self::default();
        for name in names.iter().filter(|name| Self::preserves(name)) {
            let mut bytes = Vec::new();
            archive
                .by_name(name)
                .map_err(|e| e.to_string())?
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            metadata.parts.insert(name.clone(), bytes);
        }
        if metadata.is_empty() {
            return Ok(metadata);
        }
        let manifest = read_xml(archive, CONTENT_TYPES)?;
        let mut reader = Reader::from_str(&manifest);
        let mut defaults = HashMap::new();
        let mut overrides = HashMap::new();
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Empty(tag) | Event::Start(tag) => match tag.local_name().as_ref() {
                    "Default" => {
                        if let (Some(extension), Some(kind)) =
                            (attr(&tag, "Extension")?, attr(&tag, "ContentType")?)
                        {
                            defaults.insert(extension.to_ascii_lowercase(), kind);
                        }
                    }
                    "Override" => {
                        if let (Some(part), Some(kind)) =
                            (attr(&tag, "PartName")?, attr(&tag, "ContentType")?)
                        {
                            overrides.insert(part.trim_start_matches('/').to_owned(), kind);
                        }
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        for name in metadata.parts.keys() {
            if !name.ends_with(".rels") {
                let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
                let content_type = overrides
                    .get(name)
                    .or_else(|| defaults.get(extension))
                    .ok_or("Parte personalizada sem tipo de conteúdo.")?;
                metadata.types.push_str(&format!(
                    r#"<Override PartName="/{}" ContentType="{}"/>"#,
                    escape(name),
                    escape(content_type)
                ));
            }
        }
        metadata.package_rels =
            metadata.relationships(archive, PACKAGE_RELS, &format!("{RELS}/custom-properties"))?;
        metadata.workbook_rels =
            metadata.relationships(archive, WORKBOOK_RELS, &format!("{RELS}/customXml"))?;
        Ok(metadata)
    }

    fn relationships(
        &self,
        archive: &mut ZipArchive<impl std::io::Read + std::io::Seek>,
        path: &str,
        kind: &str,
    ) -> Result<String> {
        let xml = read_xml(archive, path)?;
        let mut reader = Reader::from_str(&xml);
        let mut added = String::new();
        let mut next = 1;
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Empty(tag) | Event::Start(tag)
                    if tag.local_name().as_ref() == "Relationship" =>
                {
                    if attr(&tag, "Type")?.as_deref() != Some(kind) {
                        continue;
                    }
                    let target = attr(&tag, "Target")?.ok_or("Relacionamento sem destino.")?;
                    if attr(&tag, "TargetMode")?
                        .as_deref()
                        .is_some_and(|mode| mode != "Internal")
                        || !resolve_target(path, &target)
                            .is_some_and(|name| self.parts.contains_key(&name))
                    {
                        return Err("O relacionamento de metadados personalizados aponta para uma parte indisponível.".into());
                    }
                    added.push_str(&format!(r#"<Relationship Id="rIdRustcelMetadata{next}" Type="{kind}" Target="{}"/>"#, escape(&target)));
                    next += 1;
                }
                Event::Eof => return Ok(added),
                _ => {}
            }
        }
    }

    pub(crate) fn append_xml(&self, path: &str, xml: &mut String) -> Result<()> {
        let (extra, root) = match path {
            CONTENT_TYPES => (&self.types, "</Types>"),
            PACKAGE_RELS => (&self.package_rels, "</Relationships>"),
            WORKBOOK_RELS => (&self.workbook_rels, "</Relationships>"),
            _ => return Ok(()),
        };
        if !extra.is_empty() {
            let offset = xml
                .rfind(root)
                .ok_or("Metadados de gravação sem fechamento XML.")?;
            xml.insert_str(offset, extra);
        }
        Ok(())
    }

    pub(crate) fn write_parts(&self, dest: &mut ZipWriter<File>) -> Result<()> {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in &self.parts {
            dest.start_file(name, options).map_err(|e| e.to_string())?;
            dest.write_all(bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn resolve_target(owner: &str, target: &str) -> Option<String> {
    let mut directory = if owner == WORKBOOK_RELS && !target.starts_with('/') {
        vec!["xl"]
    } else {
        Vec::new()
    };
    for component in target.trim_start_matches('/').split('/') {
        match component {
            "" | "." => {}
            ".." => {
                directory.pop()?;
            }
            name => directory.push(name),
        }
    }
    Some(directory.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book;
    use std::path::Path;

    fn copy_xlsx(
        input: &Path,
        output: &Path,
        change: impl Fn(&str, &mut String),
        parts: &[(&str, &str)],
    ) {
        let mut source = ZipArchive::new(File::open(input).unwrap()).unwrap();
        let names: Vec<_> = source
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        let mut dest = ZipWriter::new(File::create(output).unwrap());
        for name in names {
            let mut xml = read_xml(&mut source, &name).unwrap();
            change(&name, &mut xml);
            dest.start_file(name, SimpleFileOptions::default()).unwrap();
            dest.write_all(xml.as_bytes()).unwrap();
        }
        for &(name, xml) in parts {
            dest.start_file(name, SimpleFileOptions::default()).unwrap();
            dest.write_all(xml.as_bytes()).unwrap();
        }
        dest.finish().unwrap();
    }

    #[test]
    fn custom_parts_stay_editable_and_survive_filter_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.xlsx");
        let with_metadata = dir.path().join("metadados.xlsx");
        let saved = dir.path().join("editado.xlsx");
        let mut before = book::blank();
        before
            .paste_text(0, (1, 1), "ID\tEstado\n1\tApagar\n2\tManter\n3\tApagar")
            .unwrap();
        let target = before.filter_target(0, 1, 2).unwrap();
        before
            .apply_filter_values(target, vec!["Apagar".into()])
            .unwrap();
        book::save(&before, &original).unwrap();
        let attached = [
            (
                "customXml/item1.xml",
                r#"<meta xmlns="urn:rustcel:test">preservar</meta>"#,
            ),
            (
                "customXml/itemProps1.xml",
                r#"<props xmlns="urn:rustcel:test"/>"#,
            ),
            (
                "customXml/_rels/item1.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps" Target="itemProps1.xml"/></Relationships>"#,
            ),
            (
                "docProps/custom.xml",
                r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"/>"#,
            ),
        ];
        copy_xlsx(
            &original,
            &with_metadata,
            |name, xml| {
                let (root, insert) = match name {
                CONTENT_TYPES => ("</Types>", r#"<Override PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>"#.to_owned()),
                PACKAGE_RELS => ("</Relationships>", format!(r#"<Relationship Id="rIdExtra" Type="{RELS}/custom-properties" Target="docProps/custom.xml"/>"#)),
                WORKBOOK_RELS => ("</Relationships>", format!(r#"<Relationship Id="rIdExtra" Type="{RELS}/customXml" Target="../customXml/item1.xml"/>"#)),
                _ => return,
            };
                xml.insert_str(xml.rfind(root).unwrap(), &insert);
            },
            &attached,
        );
        let mut progress = Vec::new();
        let (mut editable, limitations) =
            book::open_with_progress(&with_metadata, |state| progress.push(state)).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(progress.first().unwrap().percent, 0);
        assert_eq!(progress.last().unwrap().percent, 100);
        assert!(
            progress
                .windows(2)
                .all(|steps| steps[0].percent < steps[1].percent)
        );
        assert_eq!(editable.saved_view(0).unwrap().1, [2, 4]);
        let target = editable.filter_target(0, 1, 2).unwrap();
        editable
            .apply_filter_values(target, vec!["Manter".into()])
            .unwrap();
        assert!(
            editable
                .edit_value(0, 1, 4, "Conferido".into())
                .unwrap()
                .is_some()
        );
        book::save(&editable, &saved).unwrap();
        let (reopened, limitations) = book::open(&saved).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(reopened.saved_view(0).unwrap().1, [3]);
        assert_eq!(
            reopened.get_formatted_cell_value(0, 1, 4).unwrap(),
            "Conferido"
        );
        let mut zip = ZipArchive::new(File::open(saved).unwrap()).unwrap();
        for (name, xml) in attached {
            assert_eq!(read_xml(&mut zip, name).unwrap(), xml);
        }
        assert!(
            read_xml(&mut zip, WORKBOOK_RELS)
                .unwrap()
                .contains("../customXml/item1.xml")
        );
        assert!(
            read_xml(&mut zip, PACKAGE_RELS)
                .unwrap()
                .contains("docProps/custom.xml")
        );
        assert!(
            read_xml(&mut zip, CONTENT_TYPES)
                .unwrap()
                .contains("customXmlProperties+xml")
        );
    }

    #[test]
    fn opening_uses_complete_excel_results_and_honors_forced_calculation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.xlsx");
        let mut original = book::blank();
        original.update_cell_with_number(0, 1, 1, 4.).unwrap();
        original
            .update_cell_with_formula(0, 1, 2, "=A1*2".into())
            .unwrap();
        original.evaluate();
        book::save(&original, &path).unwrap();
        for (force, missing, force_sheet, expected) in [
            (false, false, false, "8"),
            (true, false, false, "14"),
            (false, true, false, "14"),
            (false, false, true, "14"),
        ] {
            let excel = dir
                .path()
                .join(format!("excel-{force}-{missing}-{force_sheet}.xlsx"));
            copy_xlsx(
                &path,
                &excel,
                |name, xml| match name {
                    "xl/workbook.xml" => {
                        let extra = if force { r#" fullCalcOnLoad="1""# } else { "" };
                        xml.insert_str(
                            xml.rfind("</workbook>").unwrap(),
                            &format!(r#"<calcPr calcId="191028"{extra}/>"#),
                        );
                    }
                    "docProps/app.xml" => {
                        let start = xml.find("<Application>").unwrap() + "<Application>".len();
                        let end = xml.find("</Application>").unwrap();
                        xml.replace_range(start..end, "Microsoft Excel");
                    }
                    "xl/worksheets/sheet1.xml" => {
                        assert!(xml.contains("<v>4</v>"));
                        *xml = xml.replacen("<v>4</v>", "<v>7</v>", 1);
                        if missing {
                            assert!(xml.contains("<v>8</v>"));
                            *xml = xml.replacen("<v>8</v>", "", 1);
                        }
                        if force_sheet {
                            let position = xml.find("</sheetData>").unwrap() + "</sheetData>".len();
                            xml.insert_str(position, r#"<sheetCalcPr fullCalcOnLoad="1"/>"#);
                        }
                    }
                    _ => {}
                },
                &[],
            );
            let (mut opened, limitations) = book::open(&excel).unwrap();
            assert!(limitations.is_empty(), "{limitations:?}");
            assert_eq!(opened.get_formatted_cell_value(0, 1, 2).unwrap(), expected);
            opened.edit_value(0, 1, 1, "9".into()).unwrap().unwrap();
            opened.evaluate();
            assert_eq!(opened.get_formatted_cell_value(0, 1, 2).unwrap(), "18");
        }
    }
}
