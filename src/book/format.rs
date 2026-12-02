use super::{Book, GridRange, Result};
use ironcalc::base::types::{
    BorderItem, BorderStyle, Cell, Color, FontScheme, HorizontalAlignment, Style, Worksheet,
};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberPreset {
    #[default]
    General,
    Number,
    Currency,
    Percentage,
    Date,
    DateTime,
    Time,
    Text,
}

#[derive(Clone, Debug, Deserialize)]
pub struct NumberFormat {
    pub preset: NumberPreset,
    #[serde(default)]
    pub decimals: u8,
    #[serde(default)]
    pub grouping: bool,
}

impl NumberFormat {
    pub fn from_code(code: &str) -> Option<Self> {
        let fixed = match code {
            "@" => Some(NumberPreset::Text),
            "dd/mm/yyyy" => Some(NumberPreset::Date),
            "dd/mm/yyyy hh:mm" => Some(NumberPreset::DateTime),
            "hh:mm" => Some(NumberPreset::Time),
            _ if code.eq_ignore_ascii_case("general") => Some(NumberPreset::General),
            _ => None,
        };
        if let Some(preset) = fixed {
            return Some(Self {
                preset,
                decimals: 0,
                grouping: false,
            });
        }
        let (preset, body) = if let Some(body) = code.strip_prefix("\"R$\" ") {
            (NumberPreset::Currency, body)
        } else if let Some(body) = code.strip_suffix('%') {
            (NumberPreset::Percentage, body)
        } else {
            (NumberPreset::Number, code)
        };
        let (integer, fraction) = body.split_once('.').map_or((body, ""), |parts| parts);
        let grouping = integer == "#,##0";
        if (integer != "0" && !grouping)
            || (body.contains('.') && fraction.is_empty())
            || fraction.len() > 10
            || fraction.bytes().any(|ch| ch != b'0')
            || grouping != (preset == NumberPreset::Currency) && preset != NumberPreset::Number
        {
            return None;
        }
        Some(Self {
            preset,
            decimals: fraction.len() as u8,
            grouping,
        })
    }

    pub fn shifted_decimals(mut self, change: DecimalPlaces) -> Option<Self> {
        match self.preset {
            NumberPreset::General if change == DecimalPlaces::Increase => {
                self.preset = NumberPreset::Number;
            }
            NumberPreset::Number | NumberPreset::Currency | NumberPreset::Percentage => {}
            _ => return None,
        }
        self.decimals = match change {
            DecimalPlaces::Increase if self.decimals < 10 => self.decimals + 1,
            DecimalPlaces::Decrease if self.decimals > 0 => self.decimals - 1,
            _ => return None,
        };
        Some(self)
    }

    pub fn code(&self) -> Result<String> {
        if self.decimals > 10 {
            return Err("Escolha até dez casas decimais.".into());
        }
        let fraction = if self.decimals == 0 {
            String::new()
        } else {
            format!(".{}", "0".repeat(self.decimals as usize))
        };
        let code = match self.preset {
            NumberPreset::General => "general".into(),
            NumberPreset::Number if self.grouping => format!("#,##0{fraction}"),
            NumberPreset::Number => format!("0{fraction}"),
            NumberPreset::Currency => format!(r#""R$" #,##0{fraction}"#),
            NumberPreset::Percentage => format!("0{fraction}%"),
            NumberPreset::Date => "dd/mm/yyyy".into(),
            NumberPreset::DateTime => "dd/mm/yyyy hh:mm".into(),
            NumberPreset::Time => "hh:mm".into(),
            NumberPreset::Text => "@".into(),
        };
        Ok(code)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecimalPlaces {
    Increase,
    Decrease,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellBorders {
    All,
    None,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FormatPatch {
    pub number: Option<NumberFormat>,
    pub decimal_places: Option<DecimalPlaces>,
    pub font_name: Option<String>,
    pub font_size: Option<i32>,
    pub borders: Option<CellBorders>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub alignment: Option<HorizontalAlignment>,
    /// Empty string removes the fill. An RGB value uses #RRGGBB.
    pub fill: Option<String>,
    /// Empty string restores automatic font color.
    pub text_color: Option<String>,
}

impl FormatPatch {
    pub fn is_empty(&self) -> bool {
        self.number.is_none()
            && self.decimal_places.is_none()
            && self.font_name.is_none()
            && self.font_size.is_none()
            && self.borders.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underline.is_none()
            && self.alignment.is_none()
            && self.fill.is_none()
            && self.text_color.is_none()
    }

    fn apply(
        &self,
        style: &mut Style,
        number: Option<&str>,
        fill: Option<&Color>,
        text: Option<&Color>,
    ) {
        if let Some(number) = number {
            style.num_fmt = number.to_owned();
        }
        if number.is_none()
            && let Some(change) = self.decimal_places
            && let Some(format) = NumberFormat::from_code(&style.num_fmt)
                .and_then(|format| format.shifted_decimals(change))
        {
            style.num_fmt = format.code().expect("supported decimal places");
        }
        if let Some(name) = &self.font_name {
            style.font.name.clone_from(name);
            style.font.scheme = FontScheme::None;
            style.font.family = if name == "Consolas" { 3 } else { 2 };
        }
        if let Some(size) = self.font_size {
            style.font.sz = size;
        }
        if let Some(borders) = self.borders {
            let border = match borders {
                CellBorders::All => Some(BorderItem {
                    style: BorderStyle::Thin,
                    color: Color::None,
                }),
                CellBorders::None => {
                    style.border.diagonal = None;
                    style.border.diagonal_up = false;
                    style.border.diagonal_down = false;
                    None
                }
            };
            style.border.left = border.clone();
            style.border.top = border.clone();
            style.border.right = border.clone();
            style.border.bottom = border;
        }
        if let Some(bold) = self.bold {
            style.font.b = bold;
        }
        if let Some(italic) = self.italic {
            style.font.i = italic;
        }
        if let Some(underline) = self.underline {
            style.font.u = underline;
        }
        if let Some(alignment) = &self.alignment {
            style
                .alignment
                .get_or_insert_with(Default::default)
                .horizontal = alignment.clone();
        }
        if let Some(fill) = fill {
            style.fill.color = fill.clone();
        }
        if let Some(text) = text {
            style.font.color = text.clone();
        }
    }
}

struct StyleChange {
    row: i32,
    column: i32,
    alternate: Option<i32>,
}

pub struct StyleEdit {
    sheet: u32,
    cells: Vec<StyleChange>,
    originally_empty_rows: Vec<i32>,
    applied: bool,
}

pub(super) struct GridStyles {
    rows: HashMap<i32, i32>,
    columns: Vec<i32>,
}

impl GridStyles {
    pub(super) fn new(
        worksheet: &Worksheet,
        range: GridRange,
        columns: impl IntoIterator<Item = i32>,
    ) -> Result<Self> {
        let rows = worksheet
            .rows
            .iter()
            .filter(|row| row.custom_format && (range.top..=range.bottom).contains(&row.r))
            .map(|row| (row.r, row.s))
            .collect();
        let columns = columns
            .into_iter()
            .map(|column| {
                worksheet
                    .get_column_style(column)
                    .map(Option::unwrap_or_default)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { rows, columns })
    }

    pub(super) fn inherited(&self, row: i32, column_offset: usize) -> i32 {
        self.rows
            .get(&row)
            .copied()
            .unwrap_or(self.columns[column_offset])
    }
}

impl StyleEdit {
    fn new(sheet: u32) -> Self {
        Self {
            sheet,
            cells: Vec::new(),
            originally_empty_rows: Vec::new(),
            applied: false,
        }
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn swap(&mut self, book: &mut Book) {
        let data = &mut book.model.workbook.worksheets[self.sheet as usize].sheet_data;
        for entry in &mut self.cells {
            let current = data
                .cell(entry.row, entry.column)
                .map(|cell| cell.get_style());
            if let Some(index) = std::mem::replace(&mut entry.alternate, current) {
                if let Some(cell) = data.cell_mut(entry.row, entry.column) {
                    cell.set_style(index);
                } else {
                    data.set_cell(entry.row, entry.column, Cell::EmptyCell { s: index });
                }
            } else {
                data.remove_cell(entry.row, entry.column);
            }
        }
        if self.applied {
            for &row in &self.originally_empty_rows {
                if data.cells_in_row_between(row, 1, 16_384).next().is_none() {
                    data.set_row(row, []);
                }
            }
        }
        self.applied = !self.applied;
    }
}

impl Book {
    pub fn format_grid(
        &mut self,
        sheet: u32,
        range: GridRange,
        patch: &FormatPatch,
    ) -> Result<StyleEdit> {
        self.format_cells(sheet, range, None, patch)
    }

    pub fn format_cell_areas(
        &mut self,
        sheet: u32,
        areas: &super::CellAreas,
        patch: &FormatPatch,
    ) -> Result<StyleEdit> {
        self.format_cells(sheet, areas.bounds(), Some(areas), patch)
    }

    fn format_cells(
        &mut self,
        sheet: u32,
        range: GridRange,
        areas: Option<&super::CellAreas>,
        patch: &FormatPatch,
    ) -> Result<StyleEdit> {
        range.validate()?;
        if patch
            .font_size
            .is_some_and(|size| !(6..=72).contains(&size))
        {
            return Err("Escolha um tamanho de fonte entre 6 e 72 pontos.".into());
        }
        if patch
            .font_name
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            return Err("Informe o nome da fonte.".into());
        }
        let number = patch.number.as_ref().map(NumberFormat::code).transpose()?;
        let color = |input: &str| -> Result<Color> {
            if input.is_empty() {
                Ok(Color::None)
            } else {
                Color::from_rgb(input).map_err(|_| "Use uma cor no formato #RRGGBB.".into())
            }
        };
        let fill = patch.fill.as_deref().map(color).transpose()?;
        let text = patch.text_color.as_deref().map(color).transpose()?;
        if patch.is_empty() {
            self.workbook.worksheet(sheet)?;
            return Ok(StyleEdit::new(sheet));
        }
        let mut styles = HashMap::new();
        let style = |book: &mut Self, row, column, old_style| {
            if let Some(&index) = styles.get(&old_style) {
                return Ok(index);
            }
            let old = book.model.get_style_for_cell(sheet, row, column)?;
            let mut style = old.clone();
            patch.apply(&mut style, number.as_deref(), fill.as_ref(), text.as_ref());
            let index = if style == old {
                old_style
            } else {
                let styles = &mut book.model.workbook.styles;
                styles
                    .get_style_index(&style)
                    .unwrap_or_else(|| styles.create_new_style(&style))
            };
            styles.insert(old_style, index);
            Ok(index)
        };
        if let Some(areas) = areas {
            self.restyle_cells(sheet, range, areas.coordinates(), style)
        } else {
            self.restyle_grid(sheet, range, None, style)
        }
    }

    pub(super) fn restyle_grid(
        &mut self,
        sheet: u32,
        range: GridRange,
        includes: Option<&dyn Fn(i32, i32) -> bool>,
        desired_style: impl FnMut(&mut Self, i32, i32, i32) -> Result<i32>,
    ) -> Result<StyleEdit> {
        let worksheet = self.workbook.worksheet(sheet)?;
        for merged in &worksheet.merged_cells {
            let merged = GridRange::between(
                (merged.row, merged.column),
                (merged.last_row(), merged.last_column()),
            );
            let Some(overlap) = range.intersection(merged) else {
                continue;
            };
            if includes.is_some_and(|filter| overlap.all(|row, col| !filter(row, col))) {
                continue;
            }
            if overlap != merged || includes.is_some_and(|filter| !overlap.all(filter)) {
                return Err("Inclua toda a área da célula mesclada para formatá-la.".into());
            }
        }
        let cells = (range.top..=range.bottom)
            .flat_map(|row| (range.left..=range.right).map(move |column| (row, column)))
            .filter(|&(row, column)| includes.is_none_or(|filter| filter(row, column)));
        self.restyle_cells(sheet, range, cells, desired_style)
    }

    fn restyle_cells(
        &mut self,
        sheet: u32,
        range: GridRange,
        cells: impl Iterator<Item = (i32, i32)>,
        mut desired_style: impl FnMut(&mut Self, i32, i32, i32) -> Result<i32>,
    ) -> Result<StyleEdit> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut edit = StyleEdit::new(sheet);
        let styles = GridStyles::new(worksheet, range, range.left..=range.right)?;
        edit.originally_empty_rows = worksheet
            .sheet_data
            .rows()
            .into_iter()
            .filter(|row| {
                (range.top..=range.bottom).contains(row)
                    && worksheet
                        .sheet_data
                        .cells_in_row_between(*row, 1, 16_384)
                        .next()
                        .is_none()
            })
            .collect();
        for (row, column) in cells {
            let offset = (column - range.left) as usize;
            let old_style = self.model.workbook.worksheets[sheet as usize]
                .cell(row, column)
                .map_or_else(|| styles.inherited(row, offset), |cell| cell.get_style());
            let index = desired_style(self, row, column, old_style)?;
            if index != old_style {
                edit.cells.push(StyleChange {
                    row,
                    column,
                    alternate: Some(index),
                });
            }
        }
        edit.swap(self);
        Ok(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbon_formatting_preserves_each_cells_number_format_on_reopen() {
        let mut book = crate::book::blank();
        let selection = GridRange::between((1, 1), (1, 4));
        for col in 1..=4 {
            book.update_cell_with_number(0, 1, col, 0.25).unwrap();
        }
        for (col, preset, decimals) in [
            (1, NumberPreset::Currency, 2),
            (2, NumberPreset::Percentage, 0),
            (3, NumberPreset::Date, 0),
        ] {
            book.format_grid(
                0,
                GridRange::between((1, col), (1, col)),
                &FormatPatch {
                    number: Some(NumberFormat {
                        preset,
                        decimals,
                        grouping: false,
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let mut edit = book
            .format_grid(
                0,
                selection,
                &FormatPatch {
                    decimal_places: Some(DecimalPlaces::Increase),
                    font_name: Some("Consolas".into()),
                    font_size: Some(14),
                    borders: Some(CellBorders::All),
                    ..Default::default()
                },
            )
            .unwrap();
        edit.swap(&mut book);
        assert_eq!(
            book.get_style_for_cell(0, 1, 1).unwrap().num_fmt,
            "\"R$\" #,##0.00"
        );
        edit.swap(&mut book);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("estilos.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty());
        for (col, expected) in [
            (1, "\"R$\" #,##0.000"),
            (2, "0.0%"),
            (3, "dd/mm/yyyy"),
            (4, "0.0"),
        ] {
            let style = saved.get_style_for_cell(0, 1, col).unwrap();
            assert_eq!(style.num_fmt, expected);
            assert_eq!(style.font.name, "Consolas");
            assert_eq!(style.font.sz, 14);
            assert_eq!(style.border.left.as_ref().unwrap().style, BorderStyle::Thin);
        }
    }
}
