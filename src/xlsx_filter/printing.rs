use super::{Result, attr, read_xml};
use quick_xml::{
    Reader, Writer,
    events::{BytesEnd, BytesStart, Event},
};
use std::{fs::File, io::Read};
use zip::ZipArchive;

mod page_breaks;
mod ranges;
mod settings;
pub use page_breaks::PageBreak;
pub(super) use page_breaks::SUBTOTAL_BREAKS_NS;
pub(crate) use page_breaks::{PageBreakAxisEdit, PageBreaks};
pub(crate) use ranges::{PrintRanges, is_print_name};
pub(crate) use settings::PrintElements;
pub use settings::{PageMargins, PageOrientation, PagePaper, PageSettings};

pub(crate) const PRINTER_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings";
const PRINTER_RELATIONSHIP: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings";
const PRINTER_ID: &str = "rIdRustcelPrinter";

#[derive(Clone, Default)]
pub(crate) struct SavedPrintLayout {
    pub sheet_properties: String,
    pub elements: PrintElements,
    pub printer: Option<Vec<u8>>,
    pub ranges: PrintRanges,
    pub breaks: PageBreaks,
}

impl SavedPrintLayout {
    pub fn is_empty(&self) -> bool {
        self.sheet_properties.is_empty()
            && self.elements.is_empty()
            && self.printer.is_none()
            && self.ranges.is_empty()
            && self.breaks.is_empty()
    }

    pub fn read(
        archive: &mut ZipArchive<File>,
        worksheet: &str,
        xml: &str,
    ) -> Result<Option<(Self, Option<String>)>> {
        if ![
            "pageSetUpPr",
            "printOptions",
            "pageMargins",
            "pageSetup",
            "headerFooter",
            "rowBreaks",
            "colBreaks",
            SUBTOTAL_BREAKS_NS,
        ]
        .iter()
        .any(|element| xml.contains(element))
        {
            return Ok(None);
        }
        let mut layout = Self::default();
        let mut relationship = None;
        let mut reader = Reader::from_str(xml);
        let mut inside_sheet_properties = false;
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event().map_err(|e| e.to_string())?;
            match event {
                Event::Start(ref tag) if tag.local_name().as_ref() == "worksheet" => {}
                Event::Start(ref tag) if tag.local_name().as_ref() == "sheetPr" => {
                    inside_sheet_properties = true;
                }
                Event::End(ref tag) if tag.local_name().as_ref() == "sheetPr" => {
                    inside_sheet_properties = false;
                }
                Event::Start(ref tag)
                    if tag.local_name().as_ref() == "extLst" && !inside_sheet_properties =>
                {
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    let extension = &xml[start..reader.buffer_position() as usize];
                    if extension.contains(SUBTOTAL_BREAKS_NS) {
                        layout.breaks.rows.read_tracking(extension)?;
                    }
                }
                Event::Start(ref tag) | Event::Empty(ref tag)
                    if !inside_sheet_properties
                        && matches!(tag.local_name().as_ref(), "rowBreaks" | "colBreaks") =>
                {
                    if matches!(event, Event::Start(_)) {
                        reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    }
                    let end = reader.buffer_position() as usize;
                    layout
                        .breaks
                        .read(tag.local_name().as_ref(), &xml[start..end])?;
                }
                Event::Start(ref tag) | Event::Empty(ref tag)
                    if if inside_sheet_properties {
                        tag.local_name().as_ref() == "pageSetUpPr"
                    } else {
                        matches!(
                            tag.local_name().as_ref(),
                            "printOptions" | "pageMargins" | "pageSetup" | "headerFooter"
                        )
                    } =>
                {
                    if matches!(event, Event::Start(_)) {
                        reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                    }
                    let end = reader.buffer_position() as usize;
                    let (element, id) = normalize_print_element(&xml[start..end])?;
                    if let Some(id) = id {
                        relationship = Some(id);
                    }
                    if inside_sheet_properties {
                        layout.sheet_properties.push_str(&element);
                    } else {
                        layout.elements.read(tag.local_name().as_ref(), element)?;
                    }
                }
                Event::Start(tag) => {
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if layout.is_empty() {
            return Ok(None);
        }
        let source = if let Some(id) = relationship {
            let path = find_printer_path(archive, worksheet, &id)?;
            let mut bin = Vec::new();
            archive
                .by_name(&path)
                .map_err(|e| e.to_string())?
                .read_to_end(&mut bin)
                .map_err(|e| e.to_string())?;
            layout.printer = Some(bin);
            Some(path)
        } else {
            None
        };
        Ok(Some((layout, source)))
    }
}

fn normalize_print_element(xml: &str) -> Result<(String, Option<String>)> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::new());
    let mut printer_id = None;
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag) => {
                let local = tag.local_name();
                let name = local.as_ref();
                let mut normalized = BytesStart::new(name);
                for field in tag.attributes() {
                    let field = field.map_err(|e| e.to_string())?;
                    let key = field.key.as_ref();
                    if key == "xmlns" || key.starts_with("xmlns:") {
                        continue;
                    }
                    if name == "pageSetup" && key.ends_with(":id") {
                        if printer_id.is_some() {
                            return Err("Configuração de impressão com mais de um vínculo.".into());
                        }
                        printer_id = Some(
                            field
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map_err(|e| e.to_string())?
                                .into_owned(),
                        );
                        normalized.push_attribute(("r:id", PRINTER_ID));
                    } else if !key.contains(':') {
                        let value = field
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|e| e.to_string())?;
                        normalized.push_attribute((key, value.as_ref()));
                    } else {
                        return Err("Atributo de impressão com extensão desconhecida.".into());
                    }
                }
                writer
                    .write_event(if matches!(event, Event::Start(_)) {
                        Event::Start(normalized)
                    } else {
                        Event::Empty(normalized)
                    })
                    .map_err(|e| e.to_string())?;
            }
            Event::End(tag) => {
                let local = tag.local_name();
                let name = local.as_ref();
                writer
                    .write_event(Event::End(BytesEnd::new(name)))
                    .map_err(|e| e.to_string())?;
            }
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                writer.write_event(event).map_err(|e| e.to_string())?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let rendered = String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())?;
    Ok((rendered, printer_id))
}

fn find_printer_path(archive: &mut ZipArchive<File>, worksheet: &str, id: &str) -> Result<String> {
    let (parent, filename) = worksheet
        .rsplit_once('/')
        .ok_or("Caminho de planilha inválido.")?;
    let rels = read_xml(archive, &format!("{parent}/_rels/{filename}.rels"))?;
    let mut reader = Reader::from_str(&rels);
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) | Event::Empty(tag)
                if tag.local_name().as_ref() == "Relationship"
                    && attr(&tag, "Id")?.as_deref() == Some(id) =>
            {
                if attr(&tag, "Type")?.as_deref() != Some(PRINTER_RELATIONSHIP)
                    || attr(&tag, "TargetMode")?.is_some_and(|mode| mode != "Internal")
                {
                    return Err("Vínculo de impressão desconhecido ou externo.".into());
                }
                let target = attr(&tag, "Target")?.ok_or("Vínculo de impressão sem destino.")?;
                let absolute = if let Some(path) = target.strip_prefix('/') {
                    path.to_owned()
                } else {
                    format!("{parent}/{target}")
                };
                let mut segments = Vec::new();
                for segment in absolute.split('/') {
                    match segment {
                        "." | "" => {}
                        ".." => {
                            segments
                                .pop()
                                .ok_or("Vínculo de impressão fora da pasta.")?;
                        }
                        segment => segments.push(segment),
                    }
                }
                if matches!(segments.as_slice(), ["xl", "printerSettings", file] if file.ends_with(".bin"))
                {
                    return Ok(segments.join("/"));
                }
                return Err("Caminho de configurações da impressora desconhecido.".into());
            }
            Event::Eof => return Err("Vínculo de impressão não encontrado.".into()),
            _ => {}
        }
    }
}

pub(crate) fn printer_part(number: u32) -> String {
    format!("xl/printerSettings/printerSettings{number}.bin")
}

pub(crate) fn printer_relationship(number: u32) -> String {
    let part = printer_part(number);
    let target = part.strip_prefix("xl/").unwrap();
    format!(
        r#"<Relationship Id="{PRINTER_ID}" Type="{PRINTER_RELATIONSHIP}" Target="../{target}"/>"#
    )
}
