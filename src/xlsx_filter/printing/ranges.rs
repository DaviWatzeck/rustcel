use super::Result;
use crate::{
    book::GridRange,
    formula_rows::{GridTransform, LAST_COLUMN, LAST_ROW},
};
use ironcalc::base::expressions::utils::{column_to_number, number_to_column};
use std::fmt::Write;

const AREA: &str = "_xlnm.Print_Area";
const TITLES: &str = "_xlnm.Print_Titles";

#[derive(Clone, Default, PartialEq)]
pub(crate) struct PrintRanges {
    area: Vec<PrintRange>,
    titles: Vec<PrintRange>,
}

#[derive(Clone, Copy, PartialEq)]
enum PrintRange {
    Cells(GridRange),
    Rows(i32, i32),
    Columns(i32, i32),
    Invalid,
}

pub(crate) fn is_print_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(AREA) || name.eq_ignore_ascii_case(TITLES)
}

impl PrintRanges {
    pub fn is_empty(&self) -> bool {
        self.area.is_empty() && self.titles.is_empty()
    }

    pub fn area_reference(&self) -> Option<String> {
        if self.area.is_empty() {
            return None;
        }
        let mut reference = String::new();
        for (index, range) in self.area.iter().enumerate() {
            if index > 0 {
                reference.push_str(", ");
            }
            range.write(&mut reference);
        }
        Some(reference)
    }

    pub fn replace_area(&mut self, range: Option<GridRange>) -> bool {
        let next: Vec<_> = range.into_iter().map(PrintRange::Cells).collect();
        if self.area == next {
            return false;
        }
        self.area = next;
        true
    }

    pub fn preview_areas(&self, last_row: i32, last_column: i32) -> Result<Vec<GridRange>> {
        self.area
            .iter()
            .map(|range| match *range {
                PrintRange::Cells(area) => Ok(area),
                PrintRange::Rows(top, bottom) => Ok(GridRange {
                    top,
                    bottom,
                    left: 1,
                    right: last_column,
                }),
                PrintRange::Columns(left, right) => Ok(GridRange {
                    top: 1,
                    bottom: last_row,
                    left,
                    right,
                }),
                PrintRange::Invalid => Err("Redefina a área de impressão desta aba.".into()),
            })
            .collect()
    }

    pub fn preview_titles(&self) -> [Option<(i32, i32)>; 2] {
        let mut titles = [None, None];
        for &range in &self.titles {
            match range {
                PrintRange::Rows(first, last) => titles[0] = Some((first, last)),
                PrintRange::Columns(first, last) => titles[1] = Some((first, last)),
                _ => {}
            }
        }
        titles
    }

    pub fn preview_needs_used_size(&self) -> bool {
        self.area.is_empty()
            || self
                .area
                .iter()
                .any(|range| matches!(range, PrintRange::Rows(..) | PrintRange::Columns(..)))
    }

    pub fn title_references(&self) -> Option<[String; 2]> {
        let mut references = [String::new(), String::new()];
        for &range in &self.titles {
            let field = match range {
                PrintRange::Rows(..) => &mut references[0],
                PrintRange::Columns(..) => &mut references[1],
                _ => return None,
            };
            if !field.is_empty() {
                return None;
            }
            range.write(field);
        }
        Some(references)
    }

    pub fn replace_titles(&mut self, rows: &str, columns: &str) -> Result<bool> {
        let columns = parse_title(columns, false)?;
        let rows = parse_title(rows, true)?;
        let next: Vec<_> = columns.into_iter().chain(rows).collect();
        if self.titles.len() == next.len() && next.iter().all(|title| self.titles.contains(title)) {
            return Ok(false);
        }
        self.titles = next;
        Ok(true)
    }

    pub fn has(&self, name: &str) -> bool {
        if name.eq_ignore_ascii_case(AREA) {
            !self.area.is_empty()
        } else {
            !self.titles.is_empty()
        }
    }

    pub fn read(&mut self, name: &str, formula: &str, sheet: &str) -> Result<()> {
        let ranges = parse_qualified_ranges(formula, sheet)?;
        if name.eq_ignore_ascii_case(AREA) {
            self.area = ranges;
        } else {
            self.titles = ranges;
        }
        Ok(())
    }

    pub fn remap(&self, transform: &GridTransform<'_>) -> Option<Self> {
        if self.is_empty() {
            return None;
        }
        let map =
            |ranges: &[PrintRange]| ranges.iter().map(|range| range.remap(transform)).collect();
        let next = Self {
            area: map(&self.area),
            titles: map(&self.titles),
        };
        (next != *self).then_some(next)
    }

    pub fn write(&self, output: &mut impl std::io::Write, index: usize, sheet: &str) -> Result<()> {
        let escaped_name = sheet.replace('\'', "''");
        for (name, ranges) in [(AREA, &self.area), (TITLES, &self.titles)] {
            if ranges.is_empty() {
                continue;
            }
            let mut formula = String::new();
            for range in ranges {
                if !formula.is_empty() {
                    formula.push(',');
                }
                write!(formula, "'{escaped_name}'!").expect("format into String");
                range.write(&mut formula);
            }
            let formula = quick_xml::escape::escape(&formula);
            write!(
                output,
                r#"<definedName name="{name}" localSheetId="{index}">{formula}</definedName>"#
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl PrintRange {
    fn from_address(address: &str) -> Option<Self> {
        if address == "#REF!" {
            return Some(Self::Invalid);
        }
        let Some((first, last)) = address.split_once(':') else {
            let cell = cell_coordinates(address)?;
            return Some(Self::Cells(GridRange::between(cell, cell)));
        };
        let (first, last) = (first.trim(), last.trim());
        match (cell_coordinates(first), cell_coordinates(last)) {
            (Some(first), Some(last)) => Some(Self::Cells(GridRange::between(first, last))),
            _ => {
                if let Some((first, last)) = row_index(first).zip(row_index(last)) {
                    return Some(Self::Rows(first.min(last), first.max(last)));
                }
                let (first, last) = column_index(first).zip(column_index(last))?;
                Some(Self::Columns(first.min(last), first.max(last)))
            }
        }
    }

    fn remap(self, transform: &GridTransform<'_>) -> Self {
        match self {
            Self::Cells(area) => transform
                .map_reference_range((area.top, area.bottom), (area.left, area.right), false)
                .map_or(Self::Invalid, |((top, bottom), (left, right))| {
                    Self::Cells(GridRange {
                        top,
                        bottom,
                        left,
                        right,
                    })
                }),
            Self::Rows(first, last) if transform.moves_whole_rows() => transform
                .map_physical_range(first, last)
                .map_or(Self::Invalid, |(first, last)| Self::Rows(first, last)),
            Self::Columns(first, last) if transform.is_column_edit() => transform
                .map_physical_range(first, last)
                .map_or(Self::Invalid, |(first, last)| Self::Columns(first, last)),
            _ => self,
        }
    }

    fn write(self, text: &mut String) {
        let column = |n| number_to_column(n).expect("validated print column");
        match self {
            Self::Cells(area) => {
                write!(text, "${}${}", column(area.left), area.top).unwrap();
                if area.left != area.right || area.top != area.bottom {
                    write!(text, ":${}${}", column(area.right), area.bottom).unwrap();
                }
            }
            Self::Rows(first, last) => write!(text, "${first}:${last}").unwrap(),
            Self::Columns(first, last) => {
                write!(text, "${}:${}", column(first), column(last)).unwrap()
            }
            Self::Invalid => text.push_str("#REF!"),
        }
    }
}

fn parse_title(input: &str, rows: bool) -> Result<Option<PrintRange>> {
    let address = input.trim().to_ascii_uppercase();
    if address.is_empty() {
        return Ok(None);
    }
    let error = if rows {
        "Informe um intervalo contínuo de linhas, como $1:$3."
    } else {
        "Informe um intervalo contínuo de colunas, como $A:$B."
    };
    let range = PrintRange::from_address(&address)
        .or_else(|| row_index(&address).map(|row| PrintRange::Rows(row, row)))
        .or_else(|| column_index(&address).map(|column| PrintRange::Columns(column, column)));
    let title = match (rows, range) {
        (true, Some(title @ PrintRange::Rows(..)))
        | (false, Some(title @ PrintRange::Columns(..))) => title,
        (true, Some(PrintRange::Cells(area))) => PrintRange::Rows(area.top, area.bottom),
        (false, Some(PrintRange::Cells(area))) => PrintRange::Columns(area.left, area.right),
        _ => return Err(error.into()),
    };
    Ok(Some(title))
}

fn parse_qualified_ranges(mut formula: &str, sheet: &str) -> Result<Vec<PrintRange>> {
    formula = formula.trim().strip_prefix('=').unwrap_or(formula.trim());
    let simple = format!("{sheet}!");
    let quoted = format!("'{}'!", sheet.replace('\'', "''"));
    let mut ranges = Vec::new();
    loop {
        let component = formula
            .trim_start()
            .strip_prefix(&quoted)
            .or_else(|| formula.trim_start().strip_prefix(&simple))
            .or_else(|| {
                formula
                    .trim_start()
                    .starts_with("#REF!")
                    .then(|| formula.trim_start())
            })
            .ok_or("O intervalo de impressão deve pertencer à própria aba.")?;
        let (address, rest) = component
            .split_once(',')
            .map_or((component, None), |(address, rest)| (address, Some(rest)));
        let range = PrintRange::from_address(address.trim())
            .ok_or("Intervalo de impressão não reconhecido.")?;
        ranges.push(range);
        let Some(rest) = rest else {
            return Ok(ranges);
        };
        formula = rest;
    }
}

fn row_index(text: &str) -> Option<i32> {
    let text = text.strip_prefix('$').unwrap_or(text);
    if !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let row = text.parse().ok()?;
    (1..=LAST_ROW).contains(&row).then_some(row)
}

fn column_index(text: &str) -> Option<i32> {
    let text = text.strip_prefix('$').unwrap_or(text);
    if text.is_empty() || text.len() > 3 || !text.bytes().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let column = column_to_number(text).ok()?;
    (1..=LAST_COLUMN).contains(&column).then_some(column)
}

fn cell_coordinates(text: &str) -> Option<(i32, i32)> {
    let text = text.strip_prefix('$').unwrap_or(text);
    let split = text.find(|c: char| !c.is_ascii_uppercase())?;
    let (column, row) = text.split_at(split);
    Some((row_index(row)?, column_index(column)?))
}
