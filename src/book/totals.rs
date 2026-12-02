use super::{Book, CellRangeEdit, Result, TableLimits, address, table_limits};
use crate::{
    formula_rows::{DeletedRows, FormulaEdits, GridTransform, LAST_COLUMN, LAST_ROW, rewrite},
    xlsx_filter::SavedTable,
};
use ironcalc::base::{
    cell::CellValue,
    expressions::{
        parser::{
            new_parser_english,
            stringify::{to_excel_string, to_localized_string},
        },
        types::CellReferenceRC,
        utils::number_to_column,
    },
    language::get_language,
    locale::get_locale,
    types::{Cell, Row, SheetData, Table},
};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TotalFunction {
    None,
    Sum,
    Average,
    Count,
    CountNumbers,
    Min,
    Max,
    StdDev,
    Variance,
}

impl TotalFunction {
    pub const OPTIONS: [Self; 9] = [
        Self::None,
        Self::Sum,
        Self::Average,
        Self::Count,
        Self::CountNumbers,
        Self::Min,
        Self::Max,
        Self::StdDev,
        Self::Variance,
    ];

    pub(crate) fn xml(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Sum => "sum",
            Self::Average => "average",
            Self::Count => "count",
            Self::CountNumbers => "countNums",
            Self::Min => "min",
            Self::Max => "max",
            Self::StdDev => "stdDev",
            Self::Variance => "var",
        }
    }

    pub(crate) fn from_xml(name: &str) -> Option<Self> {
        Self::OPTIONS
            .into_iter()
            .find(|choice| choice.xml() == name)
    }

    fn code(self) -> Option<u16> {
        Some(match self {
            Self::None => return None,
            Self::Sum => 109,
            Self::Average => 101,
            Self::Count => 103,
            Self::CountNumbers => 102,
            Self::Min => 105,
            Self::Max => 104,
            Self::StdDev => 107,
            Self::Variance => 110,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TotalSetting {
    Blank,
    Label(String),
    Function(TotalFunction),
    Formula(String),
}

pub struct TotalsInfo {
    pub name: String,
    pub visible: bool,
    pub column: String,
    pub filtered: bool,
}

#[derive(Clone, Copy)]
enum Shift {
    Unchanged,
    Show,
    Hide,
}

pub struct TotalsEdit {
    sheet: u32,
    name: String,
    first_col: i32,
    row: i32,
    shift: Shift,
    moved: Vec<(i32, i32)>,
    alternate_row: Vec<Option<Cell>>,
    alternate_table: Table,
    alternate_part: SavedTable,
    alternate_rows: Option<Vec<Row>>,
    cell_ranges: CellRangeEdit,
    formulas: FormulaEdits,
    applied: bool,
}

fn shift_below(data: &mut SheetData, moved: &[(i32, i32)], down: bool) {
    let mut shift = |(row, col)| {
        let (from, to) = if down { (row, row + 1) } else { (row + 1, row) };
        if let Some(cell) = data.remove_cell(from, col) {
            data.set_cell(to, col, cell);
        }
    };
    if down {
        moved.iter().rev().copied().for_each(&mut shift);
    } else {
        moved.iter().copied().for_each(&mut shift);
    }
}

impl TotalsEdit {
    fn swap_grid(&mut self, book: &mut Book, undo: bool) {
        book.swap_cell_ranges(self.sheet, &mut self.cell_ranges);
        let data = &mut book.model.workbook.worksheets[self.sheet as usize].sheet_data;
        let down = matches!(
            (self.shift, undo),
            (Shift::Show, false) | (Shift::Hide, true)
        );
        if down {
            shift_below(data, &self.moved, true);
        }
        for (offset, alternate) in self.alternate_row.iter_mut().enumerate() {
            let col = self.first_col + offset as i32;
            let cell = data.remove_cell(self.row, col);
            if let Some(alternate) = alternate.take() {
                data.set_cell(self.row, col, alternate);
            }
            *alternate = cell;
        }
        if !down {
            shift_below(data, &self.moved, false);
        }
        if let Some(rows) = &mut self.alternate_rows {
            std::mem::swap(
                &mut book.model.workbook.worksheets[self.sheet as usize].rows,
                rows,
            );
        }
        std::mem::swap(
            book.model
                .workbook
                .tables
                .get_mut(&self.name)
                .expect("edited table"),
            &mut self.alternate_table,
        );
        std::mem::swap(
            book.table_parts.get_mut(&self.name).expect("table part"),
            &mut self.alternate_part,
        );
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        self.swap_grid(book, undo);
        if let Err(error) = self.formulas.apply_changes(&mut book.model, undo) {
            self.formulas.restore_after_failed_edit(&mut book.model);
            self.swap_grid(book, !undo);
            book.evaluate();
            return Err(error);
        }
        book.evaluate();
        self.applied = !undo;
        Ok(())
    }
}

impl Book {
    pub fn totals_info(&self, sheet: u32, row: i32, col: i32) -> Option<TotalsInfo> {
        let area = table_limits(self, sheet, row, col)?;
        let table = self.workbook.tables.get(&area.name)?;
        let column = table
            .columns
            .get((col - area.area.left) as usize)?
            .name
            .clone();
        Some(TotalsInfo {
            filtered: self
                .table_parts
                .get(&area.name)
                .and_then(|part| part.filter.as_ref())
                .is_some_and(|filter| filter.column.is_some()),
            name: area.name,
            visible: table.totals_row_count == 1,
            column,
        })
    }

    fn total_settings(
        &self,
        sheet: u32,
        row: i32,
        left: i32,
        table: &Table,
    ) -> Result<Vec<TotalSetting>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        table
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let col = left + index as i32;
                if let Some(cell) = worksheet.cell(row, col)
                    && let Some(formula) = cell.get_formula()
                {
                    let node = &self.parsed_formulas[sheet as usize][formula as usize].0;
                    let context = CellReferenceRC {
                        sheet: worksheet.name.clone(),
                        row,
                        column: col,
                    };
                    let body = to_excel_string(node, &context);
                    let normalized = body.trim().to_uppercase();
                    for choice in TotalFunction::OPTIONS {
                        if let Some(code) = choice.code() {
                            let key = column_reference(&column.name);
                            if [
                                format!("SUBTOTAL({code},{key})"),
                                format!("SUBTOTAL({code},{}{key})", table.name),
                            ]
                            .iter()
                            .any(|candidate| candidate.to_uppercase() == normalized)
                            {
                                return Ok(TotalSetting::Function(choice));
                            }
                        }
                    }
                    Ok(TotalSetting::Formula(body))
                } else {
                    Ok(match self.get_cell_value_by_index(sheet, row, col)? {
                        CellValue::None => TotalSetting::Blank,
                        CellValue::String(text) => TotalSetting::Label(text),
                        CellValue::Number(value) => TotalSetting::Label(value.to_string()),
                        CellValue::Boolean(value) => {
                            TotalSetting::Label(value.to_string().to_uppercase())
                        }
                    })
                }
            })
            .collect()
    }

    pub(crate) fn visible_table_totals(&self) -> Result<HashMap<String, Vec<TotalSetting>>> {
        self.workbook
            .tables
            .values()
            .filter(|table| table.totals_row_count == 1)
            .map(|table| {
                let (start, end) = table
                    .reference
                    .split_once(':')
                    .ok_or("Intervalo da tabela inválido.")?;
                let (_, left) = address(start).ok_or("Endereço da tabela inválido.")?;
                let (row, _) = address(end).ok_or("Endereço da tabela inválido.")?;
                let sheet = self
                    .workbook
                    .worksheets
                    .iter()
                    .position(|ws| ws.name == table.sheet_name)
                    .ok_or("Planilha da tabela ausente.")? as u32;
                Ok((
                    table.name.clone(),
                    self.total_settings(sheet, row, left, table)?,
                ))
            })
            .collect()
    }

    pub fn edit_totals(
        &mut self,
        sheet: u32,
        anchor: (i32, i32),
        visible: bool,
        choice: Option<TotalFunction>,
    ) -> Result<Option<TotalsEdit>> {
        let limits = table_limits(self, sheet, anchor.0, anchor.1)
            .ok_or("Selecione uma célula em uma tabela com cabeçalho.")?;
        let TableLimits {
            name,
            area,
            body_bottom,
        } = limits;
        let current = &self.workbook.tables[&name];
        let shown = current.totals_row_count != 0;
        if shown == visible && (!shown || choice.is_none()) {
            return Ok(None);
        }
        if !visible && choice.is_some() {
            return Err("Ative a linha de totais para escolher uma função.".into());
        }
        let row = body_bottom + 1;
        let shift = match (shown, visible) {
            (false, true) => Shift::Show,
            (true, false) => Shift::Hide,
            _ => Shift::Unchanged,
        };
        let (left, right) = (area.left, area.right);
        let part = self
            .table_parts
            .get(&name)
            .ok_or("Metadados da tabela ausentes.")?;
        let whole_row = matches!(shift, Shift::Hide)
            && part
                .filter
                .as_ref()
                .is_some_and(|filter| filter.column.is_some());
        let (shift_left, shift_right) = if whole_row {
            (1, LAST_COLUMN)
        } else {
            (left, right)
        };
        let worksheet = self.workbook.worksheet(sheet)?;
        let data = &worksheet.sheet_data;
        let moved = if matches!(shift, Shift::Unchanged) {
            Vec::new()
        } else {
            if row > LAST_ROW
                || (!shown
                    && data
                        .cells_in_row_between(LAST_ROW, left, right)
                        .next()
                        .is_some())
            {
                return Err("A linha de totais excederia o limite da planilha.".into());
            }
            let conflict = self.workbook.tables.values().any(|other| {
                other.name != name
                    && other.sheet_name == worksheet.name
                    && super::table::table_area(other).is_some_and(|a| {
                        a.bottom >= row && a.left <= shift_right && a.right >= shift_left
                    })
            });
            if conflict
                || !worksheet.merged_cells.is_empty()
                || !worksheet.comments.is_empty()
                || !worksheet.links.is_empty()
                || self
                    .workbook
                    .worksheets
                    .iter()
                    .any(|sheet| !sheet.conditional_formatting.is_empty())
                || self.saved_filters.get(&sheet).is_some_and(|filter| {
                    filter.bottom >= row && filter.left <= shift_right && filter.right >= shift_left
                })
            {
                return Err("A alteração deslocaria uma área com outra tabela, filtro ou metadados vinculados.".into());
            }
            let first = if shown { row + 1 } else { row };
            data.cells()
                .filter(|(r, c, _)| *r >= first && (shift_left..=shift_right).contains(c))
                .map(|(r, c, _)| (r - i32::from(shown), c))
                .collect()
        };
        let mut settings = if shown {
            self.total_settings(sheet, row, left, current)?
        } else if let Some(saved) = part.total_settings(current.columns.len())? {
            saved
        } else {
            let mut values = vec![TotalSetting::Blank; current.columns.len()];
            if values.len() > 1 {
                values[0] = TotalSetting::Label("Total".into());
            }
            let numeric = (area.top + 1..=body_bottom)
                .try_fold(None, |prior, r| {
                    let value = self.get_cell_value_by_index(sheet, r, right)?;
                    Result::Ok(match value {
                        CellValue::None => prior,
                        CellValue::Number(_) if prior != Some(false) => Some(true),
                        _ => Some(false),
                    })
                })?
                .unwrap_or(false);
            *values.last_mut().ok_or("Tabela sem colunas.")? = TotalSetting::Function(if numeric {
                TotalFunction::Sum
            } else {
                TotalFunction::Count
            });
            values
        };
        let mut table = current.clone();
        let mut removed = Vec::new();
        let mut offsets = Vec::new();
        if matches!(shift, Shift::Hide) {
            removed.resize(row as usize + 1, false);
            offsets.resize(row as usize + 1, 0);
            removed[row as usize] = true;
            offsets[row as usize] = 1;
        }
        let deleted = DeletedRows::new(sheet, &removed, &offsets, 1);
        let transform = match shift {
            Shift::Show => Some(GridTransform::TableInsert {
                sheet,
                first: row,
                left,
                right,
            }),
            Shift::Hide => Some(GridTransform::TableRows {
                rows: &deleted,
                left: shift_left,
                right: shift_right,
                protect: true,
            }),
            Shift::Unchanged => None,
        };
        let formulas = transform
            .as_ref()
            .map(|transform| FormulaEdits::prepare(self, transform))
            .transpose()?
            .unwrap_or_default();
        let alternate_rows = whole_row.then(|| {
            worksheet
                .rows
                .iter()
                .filter(|meta| meta.r != row)
                .cloned()
                .map(|mut meta| {
                    if meta.r > row {
                        meta.r -= 1;
                    }
                    meta
                })
                .collect()
        });
        let template_transform = if shown && !visible {
            Some(GridTransform::TableRows {
                rows: &deleted,
                left: shift_left,
                right: shift_right,
                protect: false,
            })
        } else {
            transform
        };
        let cell_ranges = template_transform
            .as_ref()
            .map(|transform| self.remapped_cell_ranges(sheet, transform))
            .transpose()?
            .unwrap_or_default();
        let sheet_name = worksheet.name.clone();
        let names = self
            .workbook
            .worksheets
            .iter()
            .map(|sheet| sheet.name.clone())
            .collect();
        let mut parser = new_parser_english(names, Vec::new(), self.workbook.tables.clone());
        let language = self.get_language();
        let locale = self.get_locale();
        let language = get_language(&language)?;
        let locale = get_locale(&locale)?;
        let mut writes = Vec::new();
        for (index, setting) in settings.iter_mut().enumerate() {
            let col = left + index as i32;
            let context = CellReferenceRC {
                sheet: sheet_name.clone(),
                row,
                column: col,
            };
            if let TotalSetting::Formula(body) = setting
                && let Some(transform) = &template_transform
            {
                let mut node = parser.parse(body, &context);
                rewrite(&mut node, (row, col), (row, col), transform)?;
                *body = to_excel_string(&node, &context);
            }
            if visible
                && col == anchor.1
                && let Some(choice) = choice
            {
                *setting = if choice == TotalFunction::None {
                    TotalSetting::Blank
                } else {
                    TotalSetting::Function(choice)
                };
            }
            let write = match setting {
                TotalSetting::Formula(body) => {
                    let node = parser.parse(body, &context);
                    CellWrite::Formula(format!(
                        "={}",
                        to_localized_string(&node, &context, locale, language)
                    ))
                }
                TotalSetting::Function(choice) => {
                    let key = column_reference(&table.columns[index].name);
                    let body = format!("SUBTOTAL({},{}{key})", choice.code().unwrap(), table.name);
                    let node = parser.parse(&body, &context);
                    CellWrite::Formula(format!(
                        "={}",
                        to_localized_string(&node, &context, locale, language)
                    ))
                }
                TotalSetting::Label(value) => CellWrite::Label(value.clone()),
                TotalSetting::Blank => CellWrite::Blank,
            };
            writes.push(write);
        }
        let mut part = part.clone();
        part.replace_total_settings(&settings)?;
        table.totals_row_count = u32::from(visible);
        table.reference = format!(
            "{}{}:{}{}",
            number_to_column(left).ok_or("Coluna inicial inválida.")?,
            area.top,
            number_to_column(right).ok_or("Coluna final inválida.")?,
            body_bottom + i32::from(visible)
        );
        let alternate_row = if visible {
            writes
                .into_iter()
                .enumerate()
                .map(|(index, write)| {
                    let col = left + index as i32;
                    if shown && col != anchor.1 {
                        return Ok(self.workbook.worksheets[sheet as usize]
                            .cell(row, col)
                            .map(|c| c.into_owned()));
                    }
                    self.prepare_total_cell(sheet, row, col, shown, write)
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![None; (shift_right - shift_left + 1) as usize]
        };
        let mut edit = TotalsEdit {
            sheet,
            name,
            first_col: shift_left,
            row,
            shift,
            moved,
            alternate_row,
            alternate_table: table,
            alternate_part: part,
            alternate_rows,
            cell_ranges,
            formulas,
            applied: false,
        };
        edit.swap(self)?;
        Ok(Some(edit))
    }

    fn prepare_total_cell(
        &mut self,
        sheet: u32,
        row: i32,
        col: i32,
        preserve_style: bool,
        write: CellWrite,
    ) -> Result<Option<Cell>> {
        let data = &mut self.workbook.worksheets[sheet as usize].sheet_data;
        let previous = data.remove_cell(row, col);
        if preserve_style
            && let Some(s) = previous.as_ref().map(Cell::get_style)
            && s != 0
        {
            data.set_cell(row, col, Cell::EmptyCell { s });
        }
        let result = match write {
            CellWrite::Blank => Ok(()),
            CellWrite::Formula(formula) => self.update_cell_with_formula(sheet, row, col, formula),
            CellWrite::Label(value) => {
                if let Ok(number) = value.parse::<f64>()
                    && number.is_finite()
                {
                    self.update_cell_with_number(sheet, row, col, number)
                } else {
                    self.update_cell_with_text(sheet, row, col, &value)
                }
            }
        };
        let data = &mut self.workbook.worksheets[sheet as usize].sheet_data;
        let prepared = data.remove_cell(row, col);
        if let Some(previous) = previous {
            data.set_cell(row, col, previous);
        }
        result.map(|()| prepared)
    }
}

fn column_reference(name: &str) -> String {
    let escaped: String = name
        .chars()
        .flat_map(|ch| {
            if "[]#@'".contains(ch) {
                [Some('\''), Some(ch)]
            } else {
                [None, Some(ch)]
            }
        })
        .flatten()
        .collect();
    format!("[{escaped}]")
}

enum CellWrite {
    Blank,
    Label(String),
    Formula(String),
}
