use std::fmt::Write;

use quick_xml::{Reader, events::Event};

use super::{Result, attr};
use crate::{
    book::GridRange,
    formula_rows::{GridTransform, LAST_COLUMN, LAST_ROW},
};

const MAX_MANUAL_BREAKS: usize = 1_026;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageBreak {
    pub before: i32,
    pub manual: bool,
    min: Option<u32>,
    max: Option<u32>,
    pivot: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct PageBreaks {
    pub rows: Vec<PageBreak>,
    pub columns: Vec<PageBreak>,
}

pub(crate) enum PageBreakAxisEdit {
    Rows(Vec<PageBreak>),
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
        self.rows.is_empty() && self.columns.is_empty()
    }

    pub fn read(&mut self, collection: &str, xml: &str) -> Result<()> {
        let (breaks, limit) = if collection == "rowBreaks" {
            (&mut self.rows, LAST_ROW)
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
        for (tag, breaks) in [("rowBreaks", &self.rows), ("colBreaks", &self.columns)] {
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
            change_axis(&mut self.rows, selection.top, LAST_COLUMN, insert)?;
        }
        if selection.left > 1 && !whole_rows {
            change_axis(&mut self.columns, selection.left, LAST_ROW, insert)?;
        }
        Ok(())
    }

    pub fn clear_manual(&mut self) {
        self.rows.retain(|entry| !entry.manual);
        self.columns.retain(|entry| !entry.manual);
    }

    pub fn remap(&self, transform: &GridTransform<'_>) -> Option<PageBreakAxisEdit> {
        let (source, limit) = if transform.is_column_edit() {
            (&self.columns, LAST_COLUMN)
        } else if transform.moves_whole_rows() {
            (&self.rows, LAST_ROW)
        } else {
            return None;
        };
        let mut mapped = source
            .iter()
            .filter_map(|entry| {
                if !(2..=limit).contains(&entry.before) {
                    return Some(*entry);
                }
                let (before, _) = transform.map_physical_range(entry.before, limit)?;
                (before > 1).then_some(PageBreak { before, ..*entry })
            })
            .collect::<Vec<_>>();
        mapped.dedup();
        if *source == mapped {
            return None;
        }
        Some(if transform.is_column_edit() {
            PageBreakAxisEdit::Columns(mapped)
        } else {
            PageBreakAxisEdit::Rows(mapped)
        })
    }
}

fn change_axis(breaks: &mut Vec<PageBreak>, before: i32, span: i32, insert: bool) -> Result<()> {
    if !insert {
        breaks.retain(|entry| entry.before != before || !entry.manual);
        return Ok(());
    }
    if breaks
        .iter()
        .any(|entry| entry.before == before && entry.manual)
    {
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
        },
    );
    Ok(())
}
