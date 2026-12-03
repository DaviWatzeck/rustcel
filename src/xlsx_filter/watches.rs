use super::{Result, attr, coordinate, number_to_column};
use quick_xml::{Reader, events::Event};
use std::{collections::BTreeSet, fmt::Write};

pub(crate) type WatchCells = BTreeSet<(i32, i32)>;

pub(super) fn read(xml: &str) -> Result<WatchCells> {
    let mut cells = WatchCells::new();
    if !xml.contains("cellWatches") {
        return Ok(cells);
    }
    let mut reader = Reader::from_str(xml);
    let mut inside = false;
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Start(tag) if tag.local_name().as_ref() == b"cellWatches" => inside = true,
            Event::Empty(tag) | Event::Start(tag)
                if inside && tag.local_name().as_ref() == b"cellWatch" =>
            {
                let address = attr(&tag, "r")?.ok_or("Inspeção sem referência.")?;
                let cell = coordinate(&address).ok_or("Referência de inspeção inválida.")?;
                cells.insert(cell);
            }
            Event::End(tag) if tag.local_name().as_ref() == b"cellWatches" => break,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(cells)
}

pub(super) fn render(cells: &WatchCells) -> String {
    let mut output = String::from("<cellWatches>");
    for &(row, column) in cells {
        let letter = number_to_column(column).expect("validated watch column");
        write!(output, r#"<cellWatch r="{letter}{row}"/>"#).unwrap();
    }
    output.push_str("</cellWatches>");
    output
}
