use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use quick_xml::{Reader, events::Event};

use super::{Result, attr};
use crate::{
    book::{GridRange, PageBreakDirection},
    formula_rows::{GridTransform, LAST_COLUMN, LAST_ROW},
};

const MAX_MANUAL_BREAKS: usize = 1_026;
pub(crate) const SUBTOTAL_BREAKS_NS: &str =
    "https://github.com/DaviWatzeck/rustcel/subtotal-page-breaks/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageBreak {
    pub before: i32,
    pub manual: bool,
    min: Option<u32>,
    max: Option<u32>,
    pivot: bool,
    owner: Option<i32>,
}

impl PageBreak {
    pub(crate) fn intersects(&self, first: i32, last: i32) -> bool {
        self.min.is_none_or(|min| min < last as u32)
            && self.max.is_none_or(|max| max >= (first - 1) as u32)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct PageBreaks {
    pub rows: RowPageBreaks,
    pub columns: Vec<PageBreak>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct RowPageBreaks {
    pub entries: Vec<PageBreak>,
    subtotal_headers: BTreeSet<i32>,
}

pub(crate) enum PageBreakAxisEdit {
    Rows(RowPageBreaks),
    Columns(Vec<PageBreak>),
}

impl PageBreakAxisEdit {
    pub fn swap(&mut self, breaks: &mut PageBreaks) {
        match self {
            Self::Rows(rows) => std::mem::swap(&mut breaks.rows, rows),
            Self::Columns(columns) => std::mem::swap(&mut breaks.columns, columns),
        }
    }
}

impl PageBreaks {
    pub fn is_empty(&self) -> bool {
        self.rows.entries.is_empty()
            && self.rows.subtotal_headers.is_empty()
            && self.columns.is_empty()
    }

    pub fn read(&mut self, collection: &str, xml: &str) -> Result<()> {
        let (breaks, limit) = if collection == "rowBreaks" {
            (&mut self.rows.entries, LAST_ROW)
        } else {
            (&mut self.columns, LAST_COLUMN)
        };
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(true);
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == "brk" => {
                    let integer = |name| -> Result<Option<u32>> {
                        attr(&tag, name)?
                            .map(|text| {
                                text.parse()
                                    .map_err(|_| "Índice de quebra inválido.".into())
                            })
                            .transpose()
                    };
                    let flag = |name| -> Result<bool> {
                        match attr(&tag, name)?.as_deref() {
                            None | Some("0" | "false") => Ok(false),
                            Some("1" | "true") => Ok(true),
                            _ => Err("Atributo de quebra inválido.".into()),
                        }
                    };
                    let id = integer("id")?.unwrap_or(0);
                    if id > limit as u32 {
                        return Err("Quebra de página fora da planilha.".into());
                    }
                    for field in tag.attributes() {
                        let field = field.map_err(|e| e.to_string())?;
                        let name = field.key.as_ref();
                        if !matches!(name, "id" | "min" | "max" | "man" | "pt" | "xmlns")
                            && !name.starts_with("xmlns:")
                        {
                            return Err("Quebra de página com extensão desconhecida.".into());
                        }
                    }
                    breaks.push(PageBreak {
                        before: id as i32 + 1,
                        min: integer("min")?,
                        max: integer("max")?,
                        manual: flag("man")?,
                        pivot: flag("pt")?,
                        owner: None,
                    });
                }
                Event::Start(tag) | Event::Empty(tag)
                    if tag.local_name().as_ref() == collection => {}
                Event::End(_) | Event::Comment(_) => {}
                Event::Eof => break,
                _ => return Err("Estrutura de quebras de página desconhecida.".into()),
            }
        }
        breaks.sort_by_key(|entry| entry.before);
        Ok(())
    }

    pub fn render(&self) -> String {
        let mut xml = String::new();
        for (tag, breaks) in [
            ("rowBreaks", &self.rows.entries),
            ("colBreaks", &self.columns),
        ] {
            if breaks.is_empty() {
                continue;
            }
            let manual = breaks.iter().filter(|entry| entry.manual).count();
            write!(
                xml,
                r#"<{tag} count="{}" manualBreakCount="{manual}">"#,
                breaks.len()
            )
            .unwrap();
            for entry in breaks {
                write!(xml, r#"<brk id="{}""#, entry.before - 1).unwrap();
                if let Some(min) = entry.min {
                    write!(xml, r#" min="{min}""#).unwrap();
                }
                if let Some(max) = entry.max {
                    write!(xml, r#" max="{max}""#).unwrap();
                }
                if entry.manual {
                    xml.push_str(r#" man="1""#);
                }
                if entry.pivot {
                    xml.push_str(r#" pt="1""#);
                }
                xml.push_str("/>");
            }
            write!(xml, "</{tag}>").unwrap();
        }
        xml
    }

    pub fn change(&mut self, selection: GridRange, insert: bool) -> Result<()> {
        let whole_rows = selection.left == 1 && selection.right == LAST_COLUMN;
        let whole_columns = selection.top == 1 && selection.bottom == LAST_ROW;
        if selection.top > 1 && !whole_columns {
            change_axis(
                &mut self.rows.entries,
                selection.top,
                LAST_COLUMN,
                insert,
                None,
            )?;
        }
        if selection.left > 1 && !whole_rows {
            change_axis(&mut self.columns, selection.left, LAST_ROW, insert, None)?;
        }
        Ok(())
    }

    pub fn reposition(
        &mut self,
        direction: PageBreakDirection,
        area: GridRange,
        manual_at: Option<i32>,
        destination: Option<i32>,
    ) -> Result<()> {
        let (axis, across_first, across_last, span) = match direction {
            PageBreakDirection::Horizontal => {
                (&mut self.rows.entries, area.left, area.right, LAST_COLUMN)
            }
            PageBreakDirection::Vertical => (&mut self.columns, area.top, area.bottom, LAST_ROW),
        };
        if let Some(before) = manual_at {
            if destination.is_some_and(|target| {
                axis.iter().any(|b| {
                    b.before == target && b.manual && b.intersects(across_first, across_last)
                })
            }) {
                return Ok(());
            }
            let Some(index) = axis.iter().position(|b| {
                b.before == before && b.manual && b.intersects(across_first, across_last)
            }) else {
                return Ok(());
            };
            let mut entry = axis.remove(index);
            if let Some(target) = destination {
                entry.before = target;
                entry.owner = None;
                let index = axis.partition_point(|b| b.before < target);
                axis.insert(index, entry);
            }
        } else if let Some(target) = destination {
            change_axis(axis, target, span, true, None)?;
        }
        Ok(())
    }

    pub fn clear_manual(&mut self) {
        self.rows.entries.retain(|entry| !entry.manual);
        self.rows.subtotal_headers.clear();
        self.columns.retain(|entry| !entry.manual);
    }

    pub fn remap(&self, transform: &GridTransform<'_>) -> Option<PageBreakAxisEdit> {
        if transform.is_column_edit() {
            let mapped = remapped_entries(&self.columns, transform, LAST_COLUMN);
            return (mapped != self.columns).then_some(PageBreakAxisEdit::Columns(mapped));
        }
        if transform.moves_whole_rows() {
            let mapped = self.rows.remap(transform);
            return (mapped != self.rows).then_some(PageBreakAxisEdit::Rows(mapped));
        }
        None
    }
}

impl RowPageBreaks {
    pub fn has_subtotals(&self, header: i32) -> bool {
        self.subtotal_headers.contains(&header)
    }

    pub fn remove_subtotals(&mut self, header: i32) {
        if self.subtotal_headers.remove(&header) {
            self.entries.retain(|entry| entry.owner != Some(header));
        }
    }

    pub fn insert_subtotal_breaks(&mut self, header: i32, boundaries: Vec<i32>) -> Result<()> {
        for row in boundaries {
            change_axis(&mut self.entries, row, LAST_COLUMN, true, Some(header))?;
        }
        self.subtotal_headers.insert(header);
        Ok(())
    }

    pub fn remap(&self, transform: &GridTransform<'_>) -> Self {
        let mut entries = remapped_entries(&self.entries, transform, LAST_ROW);
        for entry in &mut entries {
            entry.owner = entry.owner.and_then(|header| transform.map_index(header));
        }
        let independent: BTreeSet<_> = entries
            .iter()
            .filter(|entry| entry.manual && entry.owner.is_none())
            .map(|entry| entry.before)
            .collect();
        entries.retain(|entry| entry.owner.is_none() || !independent.contains(&entry.before));
        Self {
            entries,
            subtotal_headers: self
                .subtotal_headers
                .iter()
                .filter_map(|&header| transform.map_index(header))
                .collect(),
        }
    }

    pub fn render_tracking(&self) -> String {
        if self.subtotal_headers.is_empty() {
            return String::new();
        }
        let mut owned = BTreeMap::<i32, Vec<i32>>::new();
        for entry in &self.entries {
            if let Some(owner) = entry.owner {
                owned.entry(owner).or_default().push(entry.before);
            }
        }
        let mut xml = format!(
            r#"<ext uri="{SUBTOTAL_BREAKS_NS}"><rc:subtotalBreaks xmlns:rc="{SUBTOTAL_BREAKS_NS}">"#
        );
        for header in &self.subtotal_headers {
            let rows = owned
                .get(header)
                .into_iter()
                .flatten()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            write!(xml, r#"<rc:list header="{header}" rows="{rows}"/>"#).unwrap();
        }
        xml.push_str("</rc:subtotalBreaks></ext>");
        xml
    }

    pub fn read_tracking(&mut self, xml: &str) -> Result<()> {
        let mut reader = Reader::from_str(xml);
        let mut headers = BTreeSet::new();
        let mut owners = BTreeMap::new();
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Start(tag)
                    if tag.local_name().as_ref() == "ext"
                        && attr(&tag, "uri")?.as_deref() != Some(SUBTOTAL_BREAKS_NS) =>
                {
                    reader.read_to_end(tag.name()).map_err(|e| e.to_string())?;
                }
                Event::Empty(tag) if tag.local_name().as_ref() == "list" => {
                    let header = attr(&tag, "header")?
                        .and_then(|id| id.parse::<i32>().ok())
                        .filter(|id| (1..=LAST_ROW).contains(id))
                        .ok_or("Cabeçalho de subtotais inválido.")?;
                    if !headers.insert(header) {
                        return Err("Cabeçalho duplicado nas quebras dos subtotais.".into());
                    }
                    let list = attr(&tag, "rows")?.unwrap_or_default();
                    for value in list.split_ascii_whitespace() {
                        let row = value
                            .parse::<i32>()
                            .ok()
                            .filter(|row| (header + 1..=LAST_ROW).contains(row))
                            .ok_or("Posição de quebra de subtotal inválida.")?;
                        if owners.insert(row, header).is_some() {
                            return Err("Quebra de subtotal com mais de um proprietário.".into());
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        for entry in &mut self.entries {
            if entry.manual
                && entry.max == Some(LAST_COLUMN as u32 - 1)
                && entry.min.unwrap_or(0) == 0
                && !entry.pivot
            {
                entry.owner = owners.remove(&entry.before);
            }
        }
        self.subtotal_headers = headers;
        Ok(())
    }
}

fn remapped_entries(
    source: &[PageBreak],
    transform: &GridTransform<'_>,
    limit: i32,
) -> Vec<PageBreak> {
    let mut mapped: Vec<_> = source
        .iter()
        .filter_map(|entry| {
            if !(2..=limit).contains(&entry.before) {
                return Some(*entry);
            }
            let (before, _) = transform.map_physical_range(entry.before, limit)?;
            (before > 1).then_some(PageBreak { before, ..*entry })
        })
        .collect();
    mapped.dedup();
    mapped
}

fn change_axis(
    breaks: &mut Vec<PageBreak>,
    before: i32,
    span: i32,
    insert: bool,
    owner: Option<i32>,
) -> Result<()> {
    if !insert {
        breaks.retain(|entry| entry.before != before || !entry.manual);
        return Ok(());
    }
    if let Some(existing) = breaks
        .iter_mut()
        .find(|entry| entry.before == before && entry.manual)
    {
        if owner.is_none() {
            existing.owner = None;
        }
        return Ok(());
    }
    if breaks.iter().filter(|entry| entry.manual).count() >= MAX_MANUAL_BREAKS {
        return Err("Limite de 1.026 quebras manuais no mesmo eixo.".into());
    }
    breaks.retain(|entry| entry.before != before);
    let index = breaks.partition_point(|entry| entry.before < before);
    breaks.insert(
        index,
        PageBreak {
            before,
            min: None,
            max: Some(span as u32 - 1),
            manual: true,
            pivot: false,
            owner,
        },
    );
    Ok(())
}
