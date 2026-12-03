use super::{
    BlockEdit, Book, GridRange, Result, RowDataEdit, RowEdit, WholeRowsEdit, address, sheet_rows,
    sort::current_region,
};
use crate::formula_rows::{DeletedRows, GridTransform, LAST_ROW, SummaryReferences};
use crate::xlsx_filter::PageBreakAxisEdit;
use ironcalc::base::{
    cell::CellValue,
    expressions::utils::number_to_column,
    outline::{AxisOutline, OutlineGroup},
    types::SheetData,
};

mod removal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtotalFunction {
    Average,
    CountNumbers,
    Count,
    Max,
    Min,
    Product,
    StdDev,
    PopulationStdDev,
    Sum,
    Variance,
    PopulationVariance,
}

impl SubtotalFunction {
    pub const OPTIONS: [Self; 11] = [
        Self::Sum,
        Self::Count,
        Self::Average,
        Self::Max,
        Self::Min,
        Self::Product,
        Self::CountNumbers,
        Self::StdDev,
        Self::PopulationStdDev,
        Self::Variance,
        Self::PopulationVariance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Average => "Média",
            Self::CountNumbers => "Contar números",
            Self::Count => "Contagem",
            Self::Max => "Máximo",
            Self::Min => "Mínimo",
            Self::Product => "Produto",
            Self::StdDev => "Desvio padrão amostral",
            Self::PopulationStdDev => "Desvio padrão populacional",
            Self::Sum => "Soma",
            Self::Variance => "Variância amostral",
            Self::PopulationVariance => "Variância populacional",
        }
    }

    fn code(self) -> u8 {
        // The 1-11 codes still include detail in a collapsed outline.
        match self {
            Self::Average => 1,
            Self::CountNumbers => 2,
            Self::Count => 3,
            Self::Max => 4,
            Self::Min => 5,
            Self::Product => 6,
            Self::StdDev => 7,
            Self::PopulationStdDev => 8,
            Self::Sum => 9,
            Self::Variance => 10,
            Self::PopulationVariance => 11,
        }
    }
}

#[derive(Clone)]
pub struct SubtotalOptions {
    pub area: GridRange,
    pub group_by: i32,
    pub subgroup_by: Option<i32>,
    pub columns: Vec<i32>,
    pub function: SubtotalFunction,
    pub summary_below: bool,
    pub page_break_between_groups: bool,
}

pub(super) struct SummaryRowsEdit {
    discarded: Option<WholeRowsEdit>,
    moved: Vec<(i32, i32)>,
    inserted: Vec<i32>,
}

impl SummaryRowsEdit {
    pub(super) fn swap(&mut self, data: &mut SheetData, undo: bool) {
        if undo {
            for &row in &self.inserted {
                data.remove_row(row);
            }
            for &(before, after) in &self.moved {
                data.move_row(after, before);
            }
            if let Some(discarded) = &mut self.discarded {
                discarded.swap(data, true);
            }
        } else {
            if let Some(discarded) = &mut self.discarded {
                discarded.swap(data, false);
            }
            for &(before, after) in self.moved.iter().rev() {
                data.move_row(before, after);
            }
        }
    }
}

struct Summary {
    detail_first: i32,
    detail_last: i32,
    depth: u8,
    label_column: i32,
    label: String,
}

struct ResultRow {
    row: i32,
    detail_first: i32,
    detail_last: i32,
    label_column: i32,
    label: String,
}

pub struct SubtotalEdit {
    sheet: u32,
    count: usize,
    change: SubtotalChange,
}

enum SubtotalChange {
    Rows(Box<SubtotalRowsEdit>),
    Formulas {
        edit: BlockEdit,
        breaks: Option<PageBreakAxisEdit>,
    },
}

struct SubtotalRowsEdit {
    rows: RowEdit,
    summaries: Vec<ResultRow>,
    columns: Vec<(i32, String)>,
    function: SubtotalFunction,
}

impl SubtotalEdit {
    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    pub fn subtotal_count(&self) -> usize {
        self.count
    }

    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        match &mut self.change {
            SubtotalChange::Rows(edit) => edit.swap(book, self.sheet),
            SubtotalChange::Formulas { edit, breaks } => {
                if let Some(breaks) = breaks {
                    book.swap_page_break_axis(self.sheet, breaks);
                }
                edit.swap(book);
                Ok(())
            }
        }
    }
}

impl SubtotalRowsEdit {
    fn swap(&mut self, book: &mut Book, sheet: u32) -> Result<()> {
        let undo = self.rows.applied;
        self.rows.swap(book)?;
        if !undo && let Err(error) = self.write_summaries(book, sheet) {
            self.rows.swap(book)?;
            book.evaluate();
            return Err(error);
        }
        book.evaluate();
        Ok(())
    }

    fn write_summaries(&self, book: &mut Book, sheet: u32) -> Result<()> {
        for summary in &self.summaries {
            let ResultRow {
                row,
                detail_first,
                detail_last,
                label_column,
                ref label,
            } = *summary;
            book.update_cell_with_text(sheet, row, label_column, label)?;
            let mut name_style = book.get_style_for_cell(sheet, row, label_column)?;
            name_style.font.b = true;
            book.set_cell_style(sheet, row, label_column, &name_style)?;
            for (column, letter) in &self.columns {
                let mut style = book.get_style_for_cell(sheet, detail_first, *column)?;
                style.font.b = true;
                style.quote_prefix = false;
                book.update_cell_with_formula(
                    sheet,
                    row,
                    *column,
                    format!(
                        "=SUBTOTAL({};{letter}{detail_first}:{letter}{detail_last})",
                        self.function.code()
                    ),
                )?;
                book.set_cell_style(sheet, row, *column, &style)?;
            }
        }
        Ok(())
    }
}

impl Book {
    pub fn subtotal_target(
        &self,
        sheet: u32,
        selection: GridRange,
        active: (i32, i32),
    ) -> Result<GridRange> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let area = if selection.top == selection.bottom && selection.left == selection.right {
            current_region(worksheet, active)
        } else {
            selection
        };
        self.validate_subtotal_target(sheet, area)?;
        Ok(area)
    }

    fn validate_subtotal_target(&self, sheet: u32, area: GridRange) -> Result<()> {
        area.validate()?;
        if area.top == area.bottom || area.left == area.right {
            return Err(
                "Selecione uma lista com cabeçalho, detalhes e pelo menos duas colunas.".into(),
            );
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        if self
            .workbook
            .tables
            .values()
            .filter(|table| table.sheet_name == worksheet.name)
            .any(|table| {
                table
                    .reference
                    .split_once(':')
                    .and_then(|(start, end)| address(start).zip(address(end)))
                    .is_some_and(|(start, end)| {
                        GridRange::between(start, end).intersection(area).is_some()
                    })
            })
        {
            return Err("Use Subtotal em um intervalo comum, fora de uma tabela.".into());
        }
        if worksheet.outline.rows.groups().iter().any(|group| {
            let summary = group.summary(worksheet.outline.summary_below);
            group.first.min(summary) <= area.bottom && area.top <= group.last.max(summary)
        }) {
            return Err("Escolha uma lista sem grupos de linhas ou subtotais já inseridos.".into());
        }
        Ok(())
    }

    pub fn insert_subtotals(
        &mut self,
        sheet: u32,
        options: SubtotalOptions,
    ) -> Result<SubtotalEdit> {
        self.validate_subtotal_target(sheet, options.area)?;
        if !self.formula_values_current {
            self.evaluate();
        }
        let mut edit = prepare(self, sheet, options, None)?;
        edit.swap(self)?;
        Ok(edit)
    }
}

fn prepare(
    book: &Book,
    sheet: u32,
    options: SubtotalOptions,
    removal: Option<&removal::Removal>,
) -> Result<SubtotalEdit> {
    let SubtotalOptions {
        area,
        group_by,
        subgroup_by,
        mut columns,
        function,
        summary_below,
        page_break_between_groups,
    } = options;
    let selected = area.left..=area.right;
    let mut group_columns = vec![group_by];
    group_columns.extend(subgroup_by);
    columns.sort_unstable();
    columns.dedup();
    if group_columns
        .iter()
        .any(|column| !selected.contains(column))
        || subgroup_by == Some(group_by)
        || columns.is_empty()
        || columns
            .iter()
            .any(|column| !selected.contains(column) || group_columns.contains(column))
    {
        return Err(
            "Escolha categorias distintas e pelo menos uma coluna de valores na lista.".into(),
        );
    }

    let mask = removal.map(removal::Removal::row_mask);
    let offsets: Vec<_> = mask
        .iter()
        .flatten()
        .scan(0, |count, &removed| {
            *count += i32::from(removed);
            Some(*count)
        })
        .collect();
    let deleted = mask.as_ref().map(|removed| {
        DeletedRows::new(
            sheet,
            removed,
            &offsets,
            *offsets.last().expect("subtotals to replace"),
        )
    });
    let compact = deleted.as_ref().map(GridTransform::Delete);
    let compact_row = |row| {
        compact
            .as_ref()
            .map_or(Some(row), |edit| edit.map_index(row))
    };
    let mut summaries = if let Some(removal) = removal {
        let mut summaries = find_summaries(book, sheet, removal.detail_rows(), &group_columns)?;
        for summary in &mut summaries {
            summary.detail_first =
                compact_row(summary.detail_first).ok_or("Início de grupo inválido.")?;
            summary.detail_last =
                compact_row(summary.detail_last).ok_or("Fim de grupo inválido.")?;
        }
        summaries
    } else {
        find_summaries(book, sheet, area.top + 1..=area.bottom, &group_columns)?
    };
    let original_position = |summary: &Summary| {
        if summary_below {
            summary.detail_last + 1
        } else {
            summary.detail_first
        }
    };
    // Nested totals precede their parent below the detail, and follow it above the detail.
    summaries.sort_unstable_by_key(|summary| {
        (
            original_position(summary),
            if summary_below {
                u8::MAX - summary.depth
            } else {
                summary.depth
            },
        )
    });
    if area.bottom + summaries.len() as i32 > LAST_ROW {
        return Err("Os subtotais ultrapassariam a última linha da planilha.".into());
    }
    let positions: Vec<_> = summaries.iter().map(original_position).collect();
    let first = removal.map_or(positions[0], |_| area.top + 1);
    let worksheet = sheet_rows::validate_rows(book, sheet, first, first, true)?;
    let original_bottom = removal.map_or(area.bottom, |removal| removal.last_row());
    if worksheet.merged_cells.iter().any(|merged| {
        merged.intersects(
            area.top,
            area.left,
            area.right - area.left + 1,
            original_bottom - area.top + 1,
        )
    }) {
        return Err("Desfaça as mesclagens dentro da lista antes de inserir subtotais.".into());
    }
    let retained_outline = removal.map(|removal| removal.retained_outline(&worksheet.outline));
    let existing_outline = retained_outline.as_ref().unwrap_or(&worksheet.outline);
    if !existing_outline.rows.groups().is_empty() && existing_outline.summary_below != summary_below
    {
        return Err(
            "Use a mesma posição de resumo dos grupos de linhas existentes nesta aba.".into(),
        );
    }
    let insert = GridTransform::InsertAt {
        sheet,
        positions: &positions,
    };
    let (references, collapsed) = removal
        .zip(compact.as_ref())
        .map(|(removal, compact)| {
            removal.match_replacements(compact, &summaries, &positions, &columns)
        })
        .unwrap_or_else(|| (SummaryReferences::new(), Vec::new()));
    let transform = if let Some(deleted) = &deleted {
        GridTransform::ReplaceSummaryRows {
            deleted,
            positions: &positions,
            summaries: &references,
        }
    } else {
        GridTransform::InsertAt {
            sheet,
            positions: &positions,
        }
    };
    let relocate = |edit: &GridTransform<'_>, row| {
        edit.map_index(row)
            .ok_or_else(|| "Os subtotais deslocariam dados para além da última linha.".to_owned())
    };
    let moved = worksheet
        .sheet_data
        .row_indices()
        .filter_map(compact_row)
        .skip_while(|&row| row < positions[0])
        .map(|row| Ok((row, relocate(&insert, row)?)))
        .collect::<Result<_>>()?;
    for &(row, _) in worksheet.links.keys() {
        relocate(&transform, row)?;
    }
    for group in existing_outline.rows.groups() {
        relocate(&transform, group.last)?;
        let summary = group.summary(existing_outline.summary_below);
        if (1..=LAST_ROW).contains(&summary) {
            if compact_row(summary).is_some() {
                relocate(&transform, summary)?;
            }
        }
    }
    let rows = worksheet
        .rows
        .iter()
        .filter(|row| compact_row(row.r).is_some())
        .map(|row| {
            let mut copied = row.clone();
            copied.r = relocate(&transform, row.r)?;
            Ok(copied)
        })
        .collect::<Result<_>>()?;
    let saved_filter = book
        .saved_filters
        .get(&sheet)
        .map(|filter| -> Result<_> {
            let mut moved = filter.clone();
            let Some(top) = compact_row(filter.top) else {
                return Ok(None);
            };
            let bottom = if let Some(compact) = &compact {
                compact
                    .map_physical_range(filter.top, filter.bottom)
                    .map_or(top, |(_, bottom)| bottom)
            } else {
                filter.bottom
            };
            moved.set_rows(relocate(&insert, top)?, relocate(&insert, bottom)?);
            Ok(Some(moved))
        })
        .transpose()?;
    let mut ranges = book.remapped_cell_ranges(sheet, &transform)?;
    let mut outline = if removal.is_some() {
        super::outline::remap_outline(existing_outline, &transform)
    } else {
        ranges.outline.take()
    }
    .unwrap_or_else(|| existing_outline.clone());
    let mut groups = outline.rows.groups().to_vec();
    let retained = groups.len();
    let mut inserted = Vec::with_capacity(summaries.len());
    let mut result_rows = Vec::with_capacity(summaries.len());
    for (index, summary) in summaries.into_iter().enumerate() {
        let row = positions[index] + index as i32;
        let detail_first = relocate(&insert, summary.detail_first)?;
        let detail_last = relocate(&insert, summary.detail_last)?;
        let (first, last) = if summary_below {
            (detail_first, row - 1)
        } else {
            (row + 1, detail_last)
        };
        groups.push(OutlineGroup {
            first,
            last,
            depth: summary.depth + 1,
            collapsed: collapsed.get(index).copied().unwrap_or(false),
        });
        inserted.push(row);
        result_rows.push(ResultRow {
            row,
            detail_first,
            detail_last,
            label_column: summary.label_column,
            label: summary.label,
        });
    }
    let removed_breaks = removal.and_then(removal::Removal::page_break_header);
    if page_break_between_groups || removed_breaks.is_some() {
        let added = page_break_between_groups.then(|| {
            (
                area.top,
                page_boundaries(groups[retained..].iter().copied(), summary_below),
            )
        });
        ranges.breaks =
            book.prepare_subtotal_page_breaks(sheet, removed_breaks, added, Some(&transform))?;
    }
    outline.rows = AxisOutline::from_groups(groups);
    outline.summary_below = summary_below;
    outline.show_symbols = true;
    ranges.outline = Some(outline);

    let frozen = worksheet.frozen_rows;
    let frozen = if let Some(compact) = &compact
        && frozen > 0
    {
        compact
            .map_physical_range(1, frozen)
            .map_or(0, |(_, last)| last)
    } else {
        frozen
    };
    let rows = RowEdit {
        sheet: sheet as usize,
        frozen_rows: if frozen == 0 {
            0
        } else {
            relocate(&insert, frozen)?.min(LAST_ROW - 1)
        },
        data: RowDataEdit::SummaryRows(SummaryRowsEdit {
            discarded: mask.as_ref().map(|removed| {
                WholeRowsEdit::new(
                    &worksheet.sheet_data,
                    removed,
                    &offsets,
                    *offsets.last().unwrap(),
                )
            }),
            moved,
            inserted,
        }),
        rows,
        tables: Vec::new(),
        cell_ranges: ranges,
        saved_filter,
        saved_sort: book
            .saved_sorts
            .get(&sheet)
            .map(|sort| sort.remap_rows(|a, b| transform.map_physical_range(a, b)))
            .transpose()?
            .flatten(),
        clear_sheet_sort: true,
        formulas: sheet_rows::prepare_formulas(book, &transform)?,
        applied: false,
    };
    Ok(SubtotalEdit {
        sheet,
        count: result_rows.len() - 1,
        change: SubtotalChange::Rows(Box::new(SubtotalRowsEdit {
            rows,
            summaries: result_rows,
            columns: columns
                .into_iter()
                .map(|column| (column, number_to_column(column).expect("validated column")))
                .collect(),
            function,
        })),
    })
}

fn page_boundaries(groups: impl Iterator<Item = OutlineGroup>, summary_below: bool) -> Vec<i32> {
    let mut starts: Vec<_> = groups
        .filter(|group| group.depth == 2)
        .map(|group| group.first.min(group.summary(summary_below)))
        .collect();
    starts.sort_unstable();
    starts.into_iter().skip(1).collect()
}

fn find_summaries(
    book: &Book,
    sheet: u32,
    mut rows: impl Iterator<Item = i32>,
    group_columns: &[i32],
) -> Result<Vec<Summary>> {
    let start = rows.next().ok_or("A lista não contém linhas de detalhe.")?;
    let mut last = start;
    let mut result = Vec::new();
    let mut first = vec![start; group_columns.len()];
    let mut previous = Vec::with_capacity(group_columns.len());
    let mut current = Vec::with_capacity(group_columns.len());
    let summary = |depth: usize, detail_first, detail_last| -> Result<Summary> {
        let label_column = group_columns[depth];
        let value = book.get_formatted_cell_value(sheet, detail_first, label_column)?;
        let label = if value.is_empty() {
            "(Em branco) Total".into()
        } else {
            format!("{value} Total")
        };
        Ok(Summary {
            detail_first,
            detail_last,
            depth: depth as u8 + 1,
            label_column,
            label,
        })
    };
    for row in std::iter::once(start).chain(rows) {
        for &column in group_columns {
            let key = match book.get_cell_value_by_index(sheet, row, column)? {
                CellValue::String(text) => CellValue::String(text.to_lowercase()),
                other => other,
            };
            current.push(key);
        }
        if row != start {
            let shared = previous
                .iter()
                .zip(&current)
                .take_while(|(old, new)| old == new)
                .count();
            for (depth, first) in first.iter_mut().enumerate().skip(shared) {
                result.push(summary(depth, *first, last)?);
                *first = row;
            }
        }
        std::mem::swap(&mut previous, &mut current);
        current.clear();
        last = row;
    }
    for (depth, first) in first.into_iter().enumerate() {
        result.push(summary(depth, first, last)?);
    }
    result.push(Summary {
        detail_first: start,
        detail_last: last,
        depth: 0,
        label_column: group_columns[0],
        label: "Total geral".into(),
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{OutlineAction, OutlineAxis, PageBreakAction, blank, insertion, open, save};
    use crate::formula_rows::LAST_COLUMN;

    fn value(book: &Book, row: i32, column: i32) -> CellValue {
        book.get_cell_value_by_index(0, row, column).unwrap()
    }

    fn row_breaks(book: &Book) -> Vec<i32> {
        book.page_breaks(0)
            .0
            .iter()
            .map(|entry| entry.before)
            .collect()
    }

    #[test]
    fn group_page_breaks_round_trip_and_removal_keeps_independent_breaks() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tTipo\tValor\nA\tX\t10\nA\tY\t20\nB\tP\t30\nB\tQ\t40\nC\tR\t50",
        )
        .unwrap();
        for position in [(6, 3), (12, 1)] {
            book.edit_page_breaks(
                0,
                GridRange::between(position, position),
                PageBreakAction::Insert,
            )
            .unwrap();
        }
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (6, 3)),
                group_by: 1,
                subgroup_by: Some(2),
                columns: vec![3],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: true,
            },
        )
        .unwrap();
        assert_eq!(row_breaks(&book), [7, 12, 21]);
        assert_eq!(book.page_breaks(0).1[0].before, 3);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grupos-paginados.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(row_breaks(&reopened), [7, 12, 21]);
        assert!(
            reopened
                .existing_subtotals(0, (1, 1))
                .unwrap()
                .unwrap()
                .page_break_between_groups
        );
        let mut insert = insertion(&reopened, 0, 1, 1).unwrap();
        insert.swap(&mut reopened).unwrap();
        assert_eq!(row_breaks(&reopened), [8, 13, 22]);
        let (mut remove, count) = reopened.remove_subtotals(0, (2, 1)).unwrap();
        assert_eq!(count, 9);
        assert_eq!(row_breaks(&reopened), [7, 13]);
        assert_eq!(reopened.page_breaks(0).1[0].before, 3);
        remove.swap(&mut reopened).unwrap();
        assert_eq!(row_breaks(&reopened), [8, 13, 22]);
        insert.swap(&mut reopened).unwrap();
        assert_eq!(row_breaks(&reopened), [7, 12, 21]);
    }

    #[test]
    fn replacement_changes_pagination_without_breaking_subtotal_references() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: true,
            },
        )
        .unwrap();
        book.update_cell_with_formula(0, 1, 4, "=$B$7".into())
            .unwrap();
        assert_eq!(row_breaks(&book), [5]);
        let mut options = book.existing_subtotals(0, (1, 1)).unwrap().unwrap();
        options.function = SubtotalFunction::Average;
        options.page_break_between_groups = false;
        let mut edit = book.replace_subtotals(0, (1, 1), options).unwrap();
        assert!(row_breaks(&book).is_empty());
        assert_eq!(value(&book, 1, 4), CellValue::Number(40.));
        edit.swap(&mut book).unwrap();
        assert_eq!(row_breaks(&book), [5]);
        let mut options = book.existing_subtotals(0, (1, 1)).unwrap().unwrap();
        options.summary_below = false;
        book.replace_subtotals(0, (1, 1), options).unwrap();
        assert_eq!(row_breaks(&book), [6]);
        assert_eq!(
            book.get_cell_formula(0, 1, 4).unwrap().as_deref(),
            Some("=$B$2")
        );
        let selected = GridRange::between((6, 1), (6, LAST_COLUMN));
        book.edit_page_breaks(0, selected, PageBreakAction::Insert)
            .unwrap()
            .unwrap();
        book.remove_subtotals(0, (1, 1)).unwrap();
        assert_eq!(row_breaks(&book), [4]);
    }

    #[test]
    fn a_single_group_remembers_pagination_even_without_a_break() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (3, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: true,
            },
        )
        .unwrap();
        assert!(row_breaks(&book).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grupo-unico.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert!(
            reopened
                .existing_subtotals(0, (1, 1))
                .unwrap()
                .unwrap()
                .page_break_between_groups
        );
    }

    #[test]
    fn exceeding_the_manual_break_limit_preserves_original_rows() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor").unwrap();
        for row in 2..=1_029 {
            book.update_cell_with_number(0, row, 1, f64::from(row))
                .unwrap();
            book.update_cell_with_number(0, row, 2, 1.).unwrap();
        }
        let result = book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (1_029, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: true,
            },
        );
        assert!(result.err().unwrap().contains("1.026"));
        assert!(row_breaks(&book).is_empty());
        assert_eq!(value(&book, 1_029, 1), CellValue::Number(1_029.));
        assert_eq!(book.workbook.worksheets[0].outline.rows.max_depth(), 0);
    }

    #[test]
    fn moved_subtotals_retarget_formulas_and_names_through_xlsx_and_history() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        book.update_cell_with_formula(0, 2, 4, "=B4+B7".into())
            .unwrap();
        book.add_sheet("Resumo").unwrap();
        book.new_defined_name("TotalDaLista", None, "Planilha1!$B$7")
            .unwrap();
        book.update_cell_with_formula(1, 1, 1, "=Planilha1!$B$7".into())
            .unwrap();
        book.update_cell_with_formula(1, 1, 2, "=TotalDaLista".into())
            .unwrap();
        book.update_cell_with_formula(1, 1, 3, "=SUM(Planilha1!$A$4:$B$4)".into())
            .unwrap();
        let group = book.workbook.worksheets[0]
            .outline
            .rows
            .group_near(5, 2, true)
            .unwrap();
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Toggle(group))
            .unwrap();
        book.evaluate();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subtotais-movidos.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        let mut options = book.existing_subtotals(0, (4, 2)).unwrap().unwrap();
        options.function = SubtotalFunction::Average;
        options.summary_below = false;
        let mut edit = book.replace_subtotals(0, (4, 2), options).unwrap();
        assert_eq!(
            book.get_cell_formula(0, 4, 4).unwrap().as_deref(),
            Some("=B3+B2")
        );
        assert_eq!(value(&book, 4, 4), CellValue::Number(55.));
        assert!(book.workbook.worksheets[0].outline.rows.hides(7));
        assert_eq!(
            book.get_cell_formula(1, 1, 1).unwrap().as_deref(),
            Some("=Planilha1!$B$2")
        );
        assert_eq!(book.get_formatted_cell_value(1, 1, 2).unwrap(), "40");
        assert_eq!(book.get_formatted_cell_value(1, 1, 3).unwrap(), "15");
        edit.swap(&mut book).unwrap();
        assert_eq!(book.get_formatted_cell_value(1, 1, 2).unwrap(), "120");
        assert_eq!(
            book.get_cell_formula(0, 2, 4).unwrap().as_deref(),
            Some("=B4+B7")
        );
        assert!(book.workbook.worksheets[0].outline.rows.hides(5));
        edit.swap(&mut book).unwrap();
        save(&book, &path).unwrap();
        let (reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(
            reopened.get_cell_formula(1, 1, 1).unwrap().as_deref(),
            Some("=Planilha1!$B$2")
        );
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 2).unwrap(), "40");
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 3).unwrap(), "15");
    }

    #[test]
    fn replacement_keeps_the_grand_total_and_breaks_only_discarded_group_references() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Grupo\tProduto\tValor\nA\tP\t10\nA\tP\t20\nB\tP\t90",
        )
        .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 3)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![3],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        for (col, formula) in [(5, "=C7"), (6, "=C4"), (7, "=A7")] {
            book.update_cell_with_formula(0, 1, col, formula.into())
                .unwrap();
        }
        let mut options = book.existing_subtotals(0, (1, 1)).unwrap().unwrap();
        options.group_by = 2;
        let mut edit = book.replace_subtotals(0, (1, 1), options).unwrap();
        assert_eq!(edit.subtotal_count(), 1);
        assert_eq!(value(&book, 1, 5), CellValue::Number(120.));
        assert_eq!(
            book.get_cell_formula(0, 1, 5).unwrap().as_deref(),
            Some("=C6")
        );
        assert_eq!(book.get_formatted_cell_value(0, 1, 6).unwrap(), "#REF!");
        assert_eq!(
            book.get_cell_formula(0, 1, 7).unwrap().as_deref(),
            Some("=B6")
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(value(&book, 1, 6), CellValue::Number(30.));
    }

    #[test]
    fn changing_function_keeps_cross_sheet_references_styles_and_collapse_after_reopening() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        book.update_cell_with_formula(0, 4, 2, "=SUBTOTAL(109;$B$2:$B$3)".into())
            .unwrap();
        let mut style = book.get_style_for_cell(0, 4, 2).unwrap();
        style.num_fmt = "0.00".into();
        book.set_cell_style(0, 4, 2, &style).unwrap();
        let group = book.workbook.worksheets[0]
            .outline
            .rows
            .group_near(5, 2, true)
            .unwrap();
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Toggle(group))
            .unwrap();
        book.add_sheet("Resumo").unwrap();
        book.new_defined_name("TotalDaLista", None, "Planilha1!$B$7")
            .unwrap();
        book.update_cell_with_formula(0, 1, 4, "=B4".into())
            .unwrap();
        book.update_cell_with_formula(1, 1, 1, "=Planilha1!$B$7".into())
            .unwrap();
        book.update_cell_with_formula(1, 1, 2, "=TotalDaLista".into())
            .unwrap();
        book.evaluate();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("referencias.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        let outline = book.workbook.worksheets[0].outline.clone();
        assert!(outline.rows.hides(5));
        let mut options = book.existing_subtotals(0, (4, 2)).unwrap().unwrap();
        options.function = SubtotalFunction::Average;
        let mut edit = book.replace_subtotals(0, (4, 2), options).unwrap();
        assert_eq!(edit.subtotal_count(), 2);
        assert_eq!(value(&book, 1, 4), CellValue::Number(15.));
        for column in [1, 2] {
            assert_eq!(
                book.get_cell_value_by_index(1, 1, column).unwrap(),
                CellValue::Number(40.)
            );
        }
        assert_eq!(
            book.get_cell_formula(1, 1, 1).unwrap().as_deref(),
            Some("=Planilha1!$B$7")
        );
        assert_eq!(
            book.get_cell_formula(0, 4, 2).unwrap().as_deref(),
            Some("=SUBTOTAL(101;$B$2:$B$3)")
        );
        assert_eq!(book.get_style_for_cell(0, 4, 2).unwrap(), style);
        assert_eq!(book.workbook.worksheets[0].outline, outline);
        edit.swap(&mut book).unwrap();
        assert_eq!(value(&book, 1, 4), CellValue::Number(30.));
        assert_eq!(book.get_formatted_cell_value(1, 1, 2).unwrap(), "120");
        edit.swap(&mut book).unwrap();
        save(&book, &path).unwrap();
        let (reopened, _) = open(&path).unwrap();
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 1).unwrap(), "40");
        assert_eq!(reopened.get_formatted_cell_value(1, 1, 2).unwrap(), "40");
        assert_eq!(reopened.workbook.worksheets[0].outline, outline);
    }

    #[test]
    fn replacement_regroups_when_a_detail_category_changes() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        book.update_cell_with_text(0, 3, 1, "B").unwrap();
        let mut options = book.existing_subtotals(0, (1, 1)).unwrap().unwrap();
        options.function = SubtotalFunction::Average;
        book.replace_subtotals(0, (1, 1), options).unwrap();
        assert_eq!(value(&book, 3, 1), CellValue::String("A Total".into()));
        assert_eq!(value(&book, 3, 2), CellValue::Number(10.));
        assert_eq!(value(&book, 6, 2), CellValue::Number(55.));
    }

    #[test]
    fn replaces_reopened_subtotals_and_restores_previous_groups_on_undo() {
        let mut book = blank();
        book.paste_text(
            0,
            (1, 1),
            "Região\tProduto\tValor\nNorte\tFruta\t10\nNorte\tGrão\t20\nSul\tGrão\t90",
        )
        .unwrap();
        book.update_cell_with_formula(0, 10, 5, "=C4".into())
            .unwrap();
        book.edit_toggle_range_auto_filter(0, GridRange::between((1, 1), (4, 3)))
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (4, 3)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![3],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(1))
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("substituir.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        let before = reopened.workbook.worksheets[0].outline.clone();
        assert!(before.rows.hides(2));
        let mut options = reopened.existing_subtotals(0, (7, 1)).unwrap().unwrap();
        assert_eq!(options.area, GridRange::between((1, 1), (4, 3)));
        assert_eq!(options.columns, vec![3]);
        assert_eq!(options.group_by, 1);
        assert_eq!(options.function, SubtotalFunction::Sum);
        options.group_by = 2;
        options.function = SubtotalFunction::Average;
        options.summary_below = false;
        let mut edit = reopened.replace_subtotals(0, (7, 1), options).unwrap();
        assert_eq!(edit.subtotal_count(), 2);
        assert_eq!(value(&reopened, 2, 3), CellValue::Number(40.));
        assert_eq!(value(&reopened, 5, 3), CellValue::Number(55.));
        assert_eq!(value(&reopened, 7, 3), CellValue::Number(90.));
        assert_eq!(value(&reopened, 13, 5), CellValue::Number(90.));
        assert_eq!(
            reopened.get_cell_formula(0, 13, 5).unwrap().as_deref(),
            Some("=C7")
        );
        assert_eq!(reopened.saved_filters.get(&0).unwrap().bottom, 7);
        edit.swap(&mut reopened).unwrap();
        assert_eq!(reopened.workbook.worksheets[0].outline, before);
        assert_eq!(value(&reopened, 7, 3), CellValue::Number(120.));
        assert_eq!(
            reopened.get_cell_formula(0, 13, 5).unwrap().as_deref(),
            Some("=C5")
        );
        edit.swap(&mut reopened).unwrap();
        save(&reopened, &path).unwrap();
        let (reopened, _) = open(&path).unwrap();
        assert_eq!(value(&reopened, 2, 3), CellValue::Number(40.));
        assert_eq!(
            reopened
                .existing_subtotals(0, (4, 2))
                .unwrap()
                .unwrap()
                .group_by,
            2
        );
    }

    #[test]
    fn failed_replacement_restores_the_existing_subtotals() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nB\t90")
            .unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (3, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        let before = book.workbook.worksheets[0].outline.clone();
        let mut options = book.existing_subtotals(0, (1, 1)).unwrap().unwrap();
        options.columns.clear();
        assert!(book.replace_subtotals(0, (1, 1), options).is_err());
        assert_eq!(book.workbook.worksheets[0].outline, before);
        assert_eq!(book.subtotal_removal_count(0, (1, 1)).unwrap(), Some(3));
        assert_eq!(value(&book, 6, 2), CellValue::Number(100.));
    }

    #[test]
    fn removes_reopened_subtotals_with_filters_and_keeps_other_groups() {
        for summary_below in [false, true] {
            let mut book = blank();
            book.paste_text(
                0,
                (1, 1),
                "Grupo\tTipo\tValor\tDetalhe\nA\tF\t10\tum\nA\tF\t20\tdois\nB\tG\t90\ttrês",
            )
            .unwrap();
            book.update_cell_with_formula(0, 11, 6, "=C4".into())
                .unwrap();
            book.update_cell_with_formula(0, 2, 4, "=SUBTOTAL(9;C2:C3)".into())
                .unwrap();
            let area = GridRange::between((1, 1), (4, 4));
            book.edit_toggle_range_auto_filter(0, area).unwrap();
            book.insert_subtotals(
                0,
                SubtotalOptions {
                    area,
                    group_by: 1,
                    subgroup_by: Some(2),
                    columns: vec![3],
                    function: SubtotalFunction::Sum,
                    summary_below,
                    page_break_between_groups: false,
                },
            )
            .unwrap();
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(12, 13))
                .unwrap();
            book.edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(1))
                .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("subtotais.xlsx");
            save(&book, &path).unwrap();
            let (mut reopened, limitations) = open(&path).unwrap();
            assert!(limitations.is_empty());
            let before = reopened.workbook.worksheets[0].outline.clone();
            assert!(before.rows.hides(if summary_below { 2 } else { 5 }));
            assert_eq!(reopened.subtotal_removal_count(0, (1, 4)).unwrap(), Some(5));
            let settings = reopened.existing_subtotals(0, (1, 4)).unwrap().unwrap();
            assert_eq!((settings.group_by, settings.subgroup_by), (1, Some(2)));
            assert_eq!(settings.columns, vec![3]);
            assert_eq!(reopened.subtotal_removal_count(0, (1, 6)).unwrap(), None);
            let (mut edit, rows) = reopened.remove_subtotals(0, (1, 4)).unwrap();
            assert_eq!(rows, 5);
            assert_eq!(value(&reopened, 4, 3), CellValue::Number(90.));
            assert_eq!(value(&reopened, 2, 4), CellValue::Number(30.));
            assert_eq!(value(&reopened, 11, 6), CellValue::Number(90.));
            assert_eq!(
                reopened.get_cell_formula(0, 11, 6).unwrap().as_deref(),
                Some("=C4")
            );
            assert_eq!(reopened.saved_filters.get(&0).unwrap().bottom, 4);
            let groups = reopened.workbook.worksheets[0].outline.rows.groups();
            assert_eq!(groups.len(), 1);
            assert_eq!(
                (groups[0].first, groups[0].last, groups[0].collapsed),
                (7, 8, true)
            );
            edit.swap(&mut reopened).unwrap();
            assert_eq!(reopened.workbook.worksheets[0].outline, before);
            assert_eq!(reopened.subtotal_removal_count(0, (1, 4)).unwrap(), Some(5));
            edit.swap(&mut reopened).unwrap();
            assert_eq!(reopened.subtotal_removal_count(0, (1, 4)).unwrap(), None);
        }
    }

    #[test]
    fn preserves_manual_groups_and_blocks_deletion_of_notes_in_summary_rows() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nB\t90")
            .unwrap();
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Group(2, 3))
            .unwrap();
        book.update_cell_with_formula(0, 4, 2, "=SUBTOTAL(9;B2:B3)".into())
            .unwrap();
        assert_eq!(book.subtotal_removal_count(0, (2, 1)).unwrap(), None);
        assert!(book.remove_subtotals(0, (2, 1)).is_err());
        book.edit_outline(0, OutlineAxis::Rows, OutlineAction::Clear)
            .unwrap();
        book.update_cell_with_text(0, 4, 2, "").unwrap();
        book.insert_subtotals(
            0,
            SubtotalOptions {
                area: GridRange::between((1, 1), (3, 2)),
                group_by: 1,
                subgroup_by: None,
                columns: vec![2],
                function: SubtotalFunction::Sum,
                summary_below: true,
                page_break_between_groups: false,
            },
        )
        .unwrap();
        book.update_cell_with_text(0, 3, 5, "Nota do usuário")
            .unwrap();
        assert!(book.remove_subtotals(0, (2, 1)).is_err());
        assert_eq!(
            value(&book, 3, 5),
            CellValue::String("Nota do usuário".into())
        );
        assert_eq!(value(&book, 6, 2), CellValue::Number(100.));
    }

    #[test]
    fn nested_subtotals_keep_weighted_averages_and_rebase_existing_data_through_xlsx() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Região\tProduto\tValor\tUnidades\nNorte\tFruta\t10\t1\nnorte\tFruta\t20\t3\nNorte\tGrão\t60\t2\nSul\tGrão\t110\t4").unwrap();
        book.update_cell_with_formula(0, 6, 5, "=C5".into())
            .unwrap();
        book.evaluate();
        let area = GridRange::between((1, 1), (5, 4));
        let mut edit = book
            .insert_subtotals(
                0,
                SubtotalOptions {
                    area,
                    group_by: 1,
                    subgroup_by: Some(2),
                    columns: vec![3, 4],
                    function: SubtotalFunction::Average,
                    summary_below: true,
                    page_break_between_groups: false,
                },
            )
            .unwrap();
        assert_eq!(edit.subtotal_count(), 5);
        assert_eq!(value(&book, 4, 3), CellValue::Number(15.));
        assert_eq!(value(&book, 7, 3), CellValue::Number(30.));
        assert_eq!(value(&book, 11, 3), CellValue::Number(50.));
        assert_eq!(value(&book, 11, 4), CellValue::Number(2.5));
        assert_eq!(value(&book, 12, 5), CellValue::Number(110.));
        assert!(book.get_style_for_cell(0, 11, 3).unwrap().font.b);
        let overlay = &book.workbook.worksheets[0].outline.rows;
        assert_eq!(overlay.max_depth(), 3);
        let mut collapse = book
            .edit_outline(0, OutlineAxis::Rows, OutlineAction::ShowLevel(1))
            .unwrap()
            .unwrap();
        assert!(book.is_row_hidden(0, 2).unwrap());
        assert!(!book.is_row_hidden(0, 11).unwrap());
        assert_eq!(value(&book, 11, 3), CellValue::Number(50.));
        collapse.swap(&mut book).unwrap();
        edit.swap(&mut book).unwrap();
        assert!(book.workbook.worksheets[0].outline.rows.groups().is_empty());
        assert_eq!(value(&book, 5, 3), CellValue::Number(110.));
        assert_eq!(book.get_localized_cell_content(0, 6, 5).unwrap(), "=C5");
        edit.swap(&mut book).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("subtotais.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(value(&reopened, 11, 3), CellValue::Number(50.));
        assert_eq!(value(&reopened, 12, 5), CellValue::Number(110.));
        assert_eq!(
            reopened.workbook.worksheets[0].outline,
            book.workbook.worksheets[0].outline
        );
    }

    #[test]
    fn summaries_above_respect_the_existing_filter_and_restore_detail_visibility() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Nome\tValor\nA\t5\nA\t7\nB\t100")
            .unwrap();
        let area = GridRange::between((1, 1), (4, 2));
        book.edit_toggle_range_auto_filter(0, area).unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        book.edit_filter_values(target, vec!["A".into()]).unwrap();
        let mut edit = book
            .insert_subtotals(
                0,
                SubtotalOptions {
                    area,
                    group_by: 1,
                    subgroup_by: None,
                    columns: vec![2],
                    function: SubtotalFunction::Sum,
                    summary_below: false,
                    page_break_between_groups: false,
                },
            )
            .unwrap();
        assert_eq!(value(&book, 2, 1), CellValue::String("Total geral".into()));
        assert_eq!(value(&book, 2, 2), CellValue::Number(12.));
        assert_eq!(value(&book, 6, 2), CellValue::Number(0.));
        assert!(book.is_row_hidden(0, 7).unwrap());
        assert!(!book.workbook.worksheets[0].outline.summary_below);
        edit.swap(&mut book).unwrap();
        assert_eq!(book.saved_view(0).unwrap().1, [2, 3]);
        assert_eq!(value(&book, 4, 2), CellValue::Number(100.));
    }

    #[test]
    fn tables_and_rows_beyond_the_grid_are_left_untouched() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Grupo\tValor\nA\t1\nB\t2")
            .unwrap();
        book.update_cell_with_number(0, LAST_ROW, 4, 33.).unwrap();
        let area = GridRange::between((1, 1), (3, 2));
        let options = SubtotalOptions {
            area,
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: false,
        };
        assert!(book.insert_subtotals(0, options.clone()).is_err());
        assert_eq!(value(&book, LAST_ROW, 4), CellValue::Number(33.));
        book.create_table(0, area, "Registros", true).unwrap();
        assert!(book.insert_subtotals(0, options).is_err());
        assert_eq!(value(&book, 3, 2), CellValue::Number(2.));
    }
}
