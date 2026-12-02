use super::{BlockEdit, Book, Cell, CellState, GridRange, HistoryCell, Node, Result, WriteValue};
use crate::{
    book::{
        CellRangeEdit, TableLimits,
        table::{restore_empty_rows, shift_cells, table_area},
    },
    formula_rows::{FormulaEdits, GridTransform, LAST_COLUMN, LAST_ROW, rewrite_table_templates},
    xlsx_filter::{SavedFilter, TableFormulaKind},
};
use ironcalc::base::expressions::{
    parser::new_parser_english, types::CellReferenceRC, utils::number_to_column,
};

pub(super) struct TableExtent {
    name: String,
    reference: String,
    filter: Option<SavedFilter>,
}

impl TableExtent {
    pub(super) fn swap(&mut self, book: &mut Book) {
        let table = book.model.workbook.tables.get_mut(&self.name).unwrap();
        let part = book.table_parts.get_mut(&self.name).unwrap();
        std::mem::swap(&mut table.reference, &mut self.reference);
        std::mem::swap(&mut part.filter, &mut self.filter);
    }
}

pub(super) struct TableAppend {
    extent: TableExtent,
    added: GridRange,
    written: GridRange,
    columns: Vec<AppendColumn>,
}

pub(super) struct TableRowShift {
    sheet: u32,
    moved: Vec<(i32, i32)>,
    empty_rows: Vec<i32>,
    cell_ranges: CellRangeEdit,
    templates: Vec<(String, String)>,
    formulas: FormulaEdits,
    pub(super) applied: bool,
}

impl TableRowShift {
    fn prepare(book: &Book, sheet: u32, band: GridRange) -> Result<Self> {
        let worksheet = book.workbook.worksheet(sheet)?;
        if !worksheet.comments.is_empty()
            || worksheet
                .links
                .keys()
                .any(|&(row, col)| band.contains(row, col))
            || book
                .workbook
                .worksheets
                .iter()
                .any(|tab| !tab.conditional_formatting.is_empty())
            || book.saved_filters.get(&sheet).is_some_and(|filter| {
                let filter =
                    GridRange::between((filter.top, filter.left), (filter.bottom, filter.right));
                intersection(band, filter).is_some()
            })
        {
            return Err(
                "O deslocamento atingiria um filtro ou metadados que exigem preservação.".into(),
            );
        }
        let data = &worksheet.sheet_data;
        if data
            .cells_in_row_between(LAST_ROW, band.left, band.right)
            .next()
            .is_some()
        {
            return Err("Deslocar as células ultrapassaria a última linha.".into());
        }
        let transform = GridTransform::TableInsert {
            sheet,
            first: band.top,
            left: band.left,
            right: band.right,
        };
        let mut templates = Vec::new();
        for (name, part) in &book.table_parts {
            let model = &book.workbook.tables[name];
            let area = table_area(model).ok_or("Intervalo de tabela inválido.")?;
            let owner = book
                .workbook
                .worksheets
                .iter()
                .position(|tab| tab.name == model.sheet_name)
                .ok_or("Aba da tabela ausente.")? as u32;
            let limits = TableLimits {
                name: name.clone(),
                area,
                body_bottom: area.bottom - model.totals_row_count as i32,
            };
            if let Some(replacement) =
                rewrite_table_templates(book, part, owner, &limits, &transform, &transform)?
            {
                templates.push((name.clone(), replacement));
            }
        }
        let rows = data.rows();
        let rows = &rows[rows.partition_point(|&row| row < band.top)..];
        let moved = rows
            .iter()
            .flat_map(|&row| {
                data.cells_in_row_between(row, band.left, band.right)
                    .map(move |(col, _)| (row, col))
            })
            .collect();
        let empty_rows = rows
            .iter()
            .copied()
            .filter(|&row| {
                data.cells_in_row_between(row, 1, LAST_COLUMN)
                    .next()
                    .is_none()
            })
            .collect();
        Ok(Self {
            sheet,
            moved,
            empty_rows,
            cell_ranges: book.remapped_cell_ranges(sheet, &transform)?,
            templates,
            formulas: FormulaEdits::prepare(book, &transform)?,
            applied: false,
        })
    }

    pub(super) fn swap(&mut self, book: &mut Book) -> Result<()> {
        let undo = self.applied;
        self.swap_grid(book, undo);
        if let Err(error) = self.formulas.apply_changes(&mut book.model, undo) {
            self.swap_grid(book, !undo);
            self.formulas.apply_changes(&mut book.model, true)?;
            book.evaluate();
            return Err(error);
        }
        self.applied = !undo;
        Ok(())
    }

    fn swap_grid(&mut self, book: &mut Book, undo: bool) {
        let data = &mut book.model.workbook.worksheets[self.sheet as usize].sheet_data;
        shift_cells(data, &self.moved, !undo);
        if undo {
            restore_empty_rows(data, &self.empty_rows);
        }
        book.swap_cell_ranges(self.sheet, &mut self.cell_ranges);
        for (name, alternate) in &mut self.templates {
            book.table_parts
                .get_mut(name)
                .expect("preserved table")
                .swap_column_formulas(alternate);
        }
    }
}

pub(super) struct AppendColumn {
    style: i32,
    quote_prefix: bool,
    number_format: String,
    formula: Option<Node>,
}

impl AppendColumn {
    pub(super) fn prepare_input(
        &self,
        book: &mut Book,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<()> {
        book.workbook.worksheets[sheet as usize]
            .sheet_data
            .set_cell(row, column, Cell::EmptyCell { s: self.style });
        if self.quote_prefix {
            let mut style = book.get_style_for_cell(sheet, row, column)?;
            style.quote_prefix = false;
            book.model.set_cell_style(sheet, row, column, &style)?;
        }
        Ok(())
    }

    pub(super) fn format_paste(
        &self,
        book: &mut Book,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<()> {
        let worksheet = &mut book.model.workbook.worksheets[sheet as usize];
        if self.style != 0
            && worksheet
                .cell(row, column)
                .is_some_and(|cell| cell.get_style() == 0)
        {
            worksheet.set_cell_style(row, column, self.style)?;
            if self.quote_prefix {
                let mut style = book.model.get_style_for_cell(sheet, row, column)?;
                style.quote_prefix = false;
                book.model.set_cell_style(sheet, row, column, &style)?;
            }
        }
        if self.number_format != "General" {
            let mut style = book.get_style_for_cell(sheet, row, column)?;
            if style.num_fmt != self.number_format {
                style.num_fmt.clone_from(&self.number_format);
                book.model.set_cell_style(sheet, row, column, &style)?;
            }
        }
        Ok(())
    }
}

fn intersection(a: GridRange, b: GridRange) -> Option<GridRange> {
    let overlap = GridRange {
        top: a.top.max(b.top),
        bottom: a.bottom.min(b.bottom),
        left: a.left.max(b.left),
        right: a.right.min(b.right),
    };
    (overlap.top <= overlap.bottom && overlap.left <= overlap.right).then_some(overlap)
}

impl TableAppend {
    pub(super) fn added_area(&self) -> GridRange {
        self.added
    }

    pub(super) fn extend(&self, book: &mut Book) -> TableExtent {
        let mut extent = TableExtent {
            name: self.extent.name.clone(),
            reference: self.extent.reference.clone(),
            filter: self.extent.filter.clone(),
        };
        extent.swap(book);
        book.table_parts.get_mut(&extent.name).unwrap().empty = false;
        extent
    }

    pub(super) fn column_at(&self, row: i32, col: i32) -> Option<&AppendColumn> {
        self.added
            .contains(row, col)
            .then(|| &self.columns[(col - self.added.left) as usize])
    }

    pub(super) fn fill(&self, book: &mut Book, edit: &mut BlockEdit) -> Result<()> {
        let sheet = edit.sheet;
        for (index, column) in self.columns.iter().enumerate() {
            if column.style == 0 && column.formula.is_none() {
                continue;
            }
            let col = self.added.left + index as i32;
            let formula_index = column
                .formula
                .as_ref()
                .map(|formula| book.model.register_shared_formula(sheet, formula.clone()))
                .transpose()?;
            for row in self.added.top..=self.added.bottom {
                let worksheet = &book.workbook.worksheets[sheet as usize];
                let previous = worksheet.cell(row, col);
                if self.written.contains(row, col) {
                    if column.formula.is_none()
                        || previous
                            .is_some_and(|cell| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
                    {
                        continue;
                    }
                } else {
                    edit.cells.push(HistoryCell {
                        row,
                        column: col,
                        previous: CellState {
                            cell: previous.map(|cell| cell.into_owned()),
                            link: worksheet.links.get(&(row, col)).cloned(),
                        },
                    });
                    column.prepare_input(book, sheet, row, col)?;
                }
                if let Some(index) = formula_index {
                    let worksheet = &mut book.workbook.worksheets[sheet as usize];
                    let style = worksheet
                        .cell(row, col)
                        .map_or(column.style, |cell| cell.get_style());
                    worksheet.set_cell_with_formula(row, col, index, style)?;
                }
            }
        }
        Ok(())
    }
}

impl Book {
    pub fn append_blank_table_row(
        &mut self,
        sheet: u32,
        anchor: (i32, i32),
    ) -> Result<Option<BlockEdit>> {
        let Some(table) = super::super::table_limits(self, sheet, anchor.0, anchor.1) else {
            return Ok(None);
        };
        if table.area.bottom >= LAST_ROW {
            return Ok(None);
        }
        let current = GridRange {
            bottom: table.body_bottom,
            ..table.area
        };
        let row = current.bottom + 1;
        let column = current.left;
        let added = GridRange {
            top: row,
            bottom: row,
            ..current
        };
        let worksheet = self.workbook.worksheet(sheet)?;
        let needs_shift = table.area.bottom != table.body_bottom
            || worksheet
                .sheet_data
                .cells_in_row_between(row, added.left, added.right)
                .any(|(_, cell)| !matches!(cell.as_ref(), Cell::EmptyCell { .. }));
        let band = GridRange {
            bottom: if needs_shift { LAST_ROW } else { row },
            ..added
        };
        if self.workbook.tables.iter().any(|(name, other)| {
            name != &table.name
                && other.sheet_name == worksheet.name
                && table_area(other).is_some_and(|area| intersection(band, area).is_some())
        }) || worksheet.merged_cells.iter().any(|cell| {
            let area = GridRange::between(
                (cell.row, cell.column),
                (cell.last_row(), cell.last_column()),
            );
            intersection(band, area).is_some()
        }) {
            return Err("A nova linha deslocaria outra tabela ou uma célula mesclada.".into());
        }
        let mut shift = needs_shift
            .then(|| TableRowShift::prepare(self, sheet, band))
            .transpose()?;
        if let Some(shift) = &mut shift {
            shift.swap(self)?;
        }
        let written = GridRange::between((row, column), (row, column));
        let edit = self
            .prepare_table_append(sheet, &table.name, current, added, written)
            .and_then(|append| {
                let writes = std::iter::once((row, column, WriteValue::Input(String::new())));
                self.write_cells(sheet, writes, &[append], &[])
            });
        match edit {
            Ok(mut edit) => {
                edit.shift = shift;
                Ok(Some(edit))
            }
            Err(error) => {
                if let Some(shift) = &mut shift {
                    shift.swap(self)?;
                    self.evaluate();
                }
                Err(error)
            }
        }
    }

    pub(super) fn prepare_table_append(
        &self,
        sheet: u32,
        name: &str,
        current: GridRange,
        added: GridRange,
        written: GridRange,
    ) -> Result<TableAppend> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let part = self
            .table_parts
            .get(name)
            .ok_or("Metadados da tabela ausentes.")?;
        let mut columns = (added.left..=added.right)
            .map(|col| {
                let style = self.get_cell_style_index(sheet, current.bottom, col)?;
                let source_style = self.get_style_for_cell(sheet, current.bottom, col)?;
                Ok(AppendColumn {
                    style,
                    quote_prefix: source_style.quote_prefix,
                    number_format: source_style.num_fmt,
                    formula: None,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut parser = None;
        part.map_column_formulas(|index, kind, formula| {
            if matches!(kind, TableFormulaKind::Calculated) {
                let column = columns
                    .get_mut(index)
                    .ok_or("Coluna calculada fora da tabela.")?;
                let parser = parser.get_or_insert_with(|| {
                    new_parser_english(
                        self.workbook
                            .worksheets
                            .iter()
                            .map(|sheet| sheet.name.clone())
                            .collect(),
                        self.workbook.get_defined_names_with_scope(),
                        self.workbook.tables.clone(),
                    )
                });
                let node = parser.parse(
                    formula.strip_prefix('=').unwrap_or(formula),
                    &CellReferenceRC {
                        sheet: worksheet.name.clone(),
                        row: current.top + 1,
                        column: added.left + index as i32,
                    },
                );
                if matches!(node, Node::ParseErrorKind { .. }) {
                    return Err("A coluna calculada da tabela contém uma fórmula inválida.".into());
                }
                column.formula = Some(node);
            }
            Ok(None)
        })?;
        let mut filter = part.filter.clone();
        if let Some(filter) = &mut filter {
            filter.set_rows(current.top, added.bottom);
        }
        let left = number_to_column(added.left).ok_or("Coluna inicial inválida.")?;
        let right = number_to_column(added.right).ok_or("Coluna final inválida.")?;
        let bottom = added.bottom + self.workbook.tables[name].totals_row_count as i32;
        Ok(TableAppend {
            extent: TableExtent {
                name: name.into(),
                reference: format!("{left}{}:{right}{bottom}", current.top),
                filter,
            },
            added,
            written,
            columns,
        })
    }

    pub(super) fn table_appends(
        &self,
        sheet: u32,
        written: GridRange,
        has_value: impl Fn(GridRange) -> bool,
    ) -> Result<Vec<TableAppend>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let tables: Vec<_> = self
            .workbook
            .tables
            .iter()
            .filter(|(_, table)| table.sheet_name == worksheet.name)
            .filter_map(|(name, table)| table_area(table).map(|area| (name, table, area)))
            .collect();
        let mut appends = Vec::new();
        for &(name, table, current) in &tables {
            if table.header_row_count != 1
                || table.totals_row_count != 0
                || !(current.left..=current.right).contains(&written.left)
                || written.top > current.bottom + 1
                || (written.top > current.bottom && written.right > current.right)
                || written.bottom <= current.bottom
            {
                continue;
            }
            let added = GridRange {
                top: current.bottom + 1,
                bottom: written.bottom,
                ..current
            };
            if !intersection(added, written).is_some_and(&has_value)
                || tables
                    .iter()
                    .any(|(other, _, area)| *other != name && intersection(added, *area).is_some())
                || worksheet.merged_cells.iter().any(|cell| {
                    intersection(
                        added,
                        GridRange::between(
                            (cell.row, cell.column),
                            (cell.last_row(), cell.last_column()),
                        ),
                    )
                    .is_some()
                })
                || (added.top..=added.bottom).any(|row| {
                    worksheet
                        .sheet_data
                        .cells_in_row_between(row, added.left, added.right)
                        .any(|(col, cell)| {
                            !written.contains(row, col)
                                && !matches!(cell.as_ref(), Cell::EmptyCell { .. })
                        })
                })
            {
                continue;
            }
            appends.push(self.prepare_table_append(sheet, name, current, added, written)?);
        }
        Ok(appends)
    }
}
