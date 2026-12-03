use super::{Reader, Result};
use ironcalc::{export::escape_xml, import::decode_xlsx_escapes};
use quick_xml::{
    XmlVersion,
    escape::resolve_predefined_entity,
    events::{BytesEnd, Event},
};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderFooterSections {
    pub left: String,
    pub center: String,
    pub right: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrintedPageText {
    pub header: HeaderFooterSections,
    pub footer: HeaderFooterSections,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderFooterSettings {
    pub different_even: bool,
    pub different_first: bool,
    pub scale_with_document: bool,
    pub align_with_margins: bool,
    pub regular: PrintedPageText,
    pub even: PrintedPageText,
    pub first: PrintedPageText,
}

impl Default for HeaderFooterSettings {
    fn default() -> Self {
        Self {
            different_even: false,
            different_first: false,
            scale_with_document: true,
            align_with_margins: true,
            regular: PrintedPageText::default(),
            even: PrintedPageText::default(),
            first: PrintedPageText::default(),
        }
    }
}

const PARTS: [(&str, &str); 6] = [
    ("oddHeader", "Cabeçalho padrão"),
    ("oddFooter", "Rodapé padrão"),
    ("evenHeader", "Cabeçalho das páginas pares"),
    ("evenFooter", "Rodapé das páginas pares"),
    ("firstHeader", "Cabeçalho da primeira página"),
    ("firstFooter", "Rodapé da primeira página"),
];

#[derive(Default)]
struct HeaderFooterXml<'a> {
    attributes: BTreeMap<String, String>,
    parts: [Option<(&'a str, HeaderFooterSections)>; 6],
}

impl<'a> HeaderFooterXml<'a> {
    fn read(xml: &'a str) -> Result<Self> {
        let mut result = Self::default();
        if xml.is_empty() {
            return Ok(result);
        }
        let mut reader = Reader::from_str(xml);
        let event = reader.read_event().map_err(|error| error.to_string())?;
        let (Event::Start(ref tag) | Event::Empty(ref tag)) = event else {
            return Err("Configuração de cabeçalho e rodapé inválida.".into());
        };
        for attribute in tag.attributes() {
            let attribute = attribute.map_err(|error| error.to_string())?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|error| error.to_string())?;
            result
                .attributes
                .insert(attribute.key.as_ref().to_owned(), value.into_owned());
        }
        if matches!(event, Event::Empty(_)) {
            return Ok(result);
        }
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event().map_err(|error| error.to_string())?;
            match event {
                Event::Start(ref child) | Event::Empty(ref child) => {
                    let index = PARTS
                        .iter()
                        .position(|(name, _)| *name == child.name().as_ref())
                        .ok_or(
                            "O cabeçalho ou rodapé contém um elemento que o editor não reconhece.",
                        )?;
                    if result.parts[index].is_some() {
                        return Err("O XLSX contém cabeçalhos ou rodapés duplicados.".into());
                    }
                    let value = if matches!(event, Event::Start(_)) {
                        let text = read_text(&mut reader, child.to_end())?;
                        parse_sections(&decode_xlsx_escapes(&text))
                    } else {
                        HeaderFooterSections::default()
                    };
                    let end = reader.buffer_position() as usize;
                    result.parts[index] = Some((&xml[start..end], value));
                }
                Event::End(_) => return Ok(result),
                Event::Eof => return Err("Cabeçalho ou rodapé incompleto.".into()),
                _ => {}
            }
        }
    }

    fn settings(&self) -> HeaderFooterSettings {
        let flag = |name: &str, default| match self.attributes.get(name).map(String::as_str) {
            Some("1" | "true") => true,
            Some("0" | "false") => false,
            _ => default,
        };
        let part = |index: usize| {
            self.parts[index]
                .as_ref()
                .map_or_else(HeaderFooterSections::default, |(_, value)| value.clone())
        };
        let pair = |index| PrintedPageText {
            header: part(index),
            footer: part(index + 1),
        };
        HeaderFooterSettings {
            different_even: flag("differentOddEven", false),
            different_first: flag("differentFirst", false),
            scale_with_document: flag("scaleWithDoc", true),
            align_with_margins: flag("alignWithMargins", true),
            regular: pair(0),
            even: pair(2),
            first: pair(4),
        }
    }

    fn replace(mut self, requested: &HeaderFooterSettings) -> Result<Option<String>> {
        let before = self.settings();
        if before == *requested {
            return Ok(None);
        }
        for (name, original, value, default) in [
            (
                "differentOddEven",
                before.different_even,
                requested.different_even,
                false,
            ),
            (
                "differentFirst",
                before.different_first,
                requested.different_first,
                false,
            ),
            (
                "scaleWithDoc",
                before.scale_with_document,
                requested.scale_with_document,
                true,
            ),
            (
                "alignWithMargins",
                before.align_with_margins,
                requested.align_with_margins,
                true,
            ),
        ] {
            if original != value {
                if value == default {
                    self.attributes.remove(name);
                } else {
                    self.attributes
                        .insert(name.into(), if value { "1" } else { "0" }.into());
                }
            }
        }
        let values = [
            &requested.regular.header,
            &requested.regular.footer,
            &requested.even.header,
            &requested.even.footer,
            &requested.first.header,
            &requested.first.footer,
        ];
        let mut content = String::new();
        for (index, &value) in values.iter().enumerate() {
            if let Some((original, sections)) = &self.parts[index]
                && sections == value
            {
                content.push_str(original);
                continue;
            }
            let (tag, label) = PARTS[index];
            let encoded = encode_sections(value);
            if encoded.is_empty() {
                continue;
            }
            if encoded.encode_utf16().count() > 255 {
                return Err(format!(
                    "{label} excede o limite do Excel de 255 caracteres, incluindo os campos e as marcações."
                ));
            }
            if parse_sections(&encoded) != *value {
                return Err(format!(
                    "{label} contém uma marcação de posição ou de fonte incompleta. Use && para escrever um & literal."
                ));
            }
            if encoded.contains(['\u{fffe}', '\u{ffff}']) {
                return Err(format!("{label} contém um caractere inválido no XLSX."));
            }
            write!(content, "<{tag}>{}</{tag}>", escape_xml(&encoded)).unwrap();
        }
        if self.attributes.is_empty() && content.is_empty() {
            return Ok(Some(String::new()));
        }
        let mut xml = String::from("<headerFooter");
        for (key, value) in self.attributes {
            write!(xml, " {key}=\"{}\"", quick_xml::escape::escape(value)).unwrap();
        }
        write!(xml, ">{content}</headerFooter>").unwrap();
        Ok(Some(xml))
    }
}

pub(super) fn settings(xml: &str) -> Result<HeaderFooterSettings> {
    Ok(HeaderFooterXml::read(xml)?.settings())
}

pub(super) fn replace(xml: &str, settings: &HeaderFooterSettings) -> Result<Option<String>> {
    HeaderFooterXml::read(xml)?.replace(settings)
}

fn read_text(reader: &mut Reader<&[u8]>, end: BytesEnd<'_>) -> Result<String> {
    let mut text = String::new();
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Text(body) => text.push_str(&body.xml_content(XmlVersion::Implicit1_0)),
            Event::CData(body) => text.push_str(&body.xml_content(XmlVersion::Implicit1_0)),
            Event::GeneralRef(reference) => {
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|error| error.to_string())?
                {
                    text.push(ch);
                } else {
                    text.push_str(
                        resolve_predefined_entity(&reference)
                            .ok_or("Referência inválida no cabeçalho ou rodapé.")?,
                    );
                }
            }
            Event::End(tag) if tag.name() == end.name() => return Ok(text),
            Event::Comment(_) => {}
            _ => return Err("Texto de cabeçalho ou rodapé não reconhecido.".into()),
        }
    }
}

fn parse_sections(encoded: &str) -> HeaderFooterSections {
    let mut sections = [String::new(), String::new(), String::new()];
    let mut position = 1;
    let mut chars = encoded.chars();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            sections[position].push(ch);
            continue;
        }
        match chars.next() {
            Some('L') => position = 0,
            Some('C') => position = 1,
            Some('R') => position = 2,
            Some(code) => {
                let section = &mut sections[position];
                section.push('&');
                section.push(code);
                if code == '"' {
                    for ch in chars.by_ref() {
                        section.push(ch);
                        if ch == '"' {
                            break;
                        }
                    }
                }
            }
            None => sections[position].push('&'),
        }
    }
    let [left, center, right] = sections;
    HeaderFooterSections {
        left,
        center,
        right,
    }
}

fn encode_sections(sections: &HeaderFooterSections) -> String {
    let mut text = String::new();
    for (marker, field) in [
        ("&L", &sections.left),
        ("&C", &sections.center),
        ("&R", &sections.right),
    ] {
        if !field.is_empty() {
            text.push_str(marker);
            text.push_str(field);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_parts_keep_rich_codes_and_original_xml_when_another_part_changes() {
        let original = r#"<headerFooter differentOddEven="1" scaleWithDoc="0"><oddHeader>&amp;L&amp;&quot;A&amp;Cptos,Bold&quot;A &amp;&amp; B&amp;C&lt;Resumo&gt;&amp;R&amp;P&amp;L final</oddHeader><evenFooter><![CDATA[&CPar]]></evenFooter><firstHeader>&amp;CCapa</firstHeader></headerFooter>"#;
        let mut settings = super::settings(original).unwrap();
        assert!(settings.different_even);
        assert!(!settings.scale_with_document);
        assert_eq!(
            settings.regular.header.left,
            "&\"A&Cptos,Bold\"A && B final"
        );
        assert_eq!(settings.regular.header.center, "<Resumo>");
        assert_eq!(settings.regular.header.right, "&P");
        assert_eq!(settings.even.footer.center, "Par");
        assert_eq!(settings.first.header.center, "Capa");

        settings.different_first = true;
        settings.regular.footer.center = "Página &P de &N\n_x0001_".into();
        let xml = replace(original, &settings).unwrap().unwrap();
        assert!(xml.contains("<evenFooter><![CDATA[&CPar]]></evenFooter>"));
        assert!(xml.contains("_x005F_x0001_"));
        assert_eq!(super::settings(&xml).unwrap(), settings);
        assert!(replace(&xml, &settings).unwrap().is_none());
    }

    #[test]
    fn edited_parts_use_the_excel_limit_and_do_not_accept_embedded_section_switches() {
        let mut settings = HeaderFooterSettings::default();
        settings.regular.header.left = "X".repeat(253);
        let max = replace("", &settings).unwrap().unwrap();
        settings.regular.header.center = "Y".into();
        assert!(replace(&max, &settings).unwrap_err().contains("255"));
        settings.regular.header.left = "A&R".into();
        assert!(replace(&max, &settings).is_err());
        settings.regular.header.left = "A&&R".into();
        let valid = replace(&max, &settings).unwrap().unwrap();
        assert_eq!(super::settings(&valid).unwrap(), settings);
        assert_eq!(
            replace(&valid, &HeaderFooterSettings::default()).unwrap(),
            Some(String::new())
        );
    }
}
