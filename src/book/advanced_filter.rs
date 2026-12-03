use super::{
    BlockEdit, Book, Filter, FilterUpdate, GridRange, Result, SavedFilter, set_hidden_rows,
    sort::current_region, table_limits,
};
use crate::{
    filter::{TextBound, date, number},
    xlsx_filter::{ADVANCED_CRITERIA, ADVANCED_UNIQUE, AdvancedFilterState, coordinate},
};
use ironcalc::base::{
    cell::CellValue,
    expressions::parser::Node,
    types::{Cell, Workbook},
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdvancedFilterOptions {
    pub source: GridRange,
    pub criteria: Option<GridRange>,
    pub unique: bool,
}

impl AdvancedFilterOptions {
    pub fn parse_range(text: &str) -> Option<GridRange> {
        parse_range(text)
    }
}

pub struct AdvancedFilterPlan {
    pub(super) sheet: u32,
    pub(super) options: AdvancedFilterOptions,
    pub(super) rows: Vec<i32>,
}

impl AdvancedFilterPlan {
    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

#[derive(Clone, Copy)]
enum Compare {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Compare {
    fn matches(self, order: Ordering) -> bool {
        match self {
            Self::Eq => order == Ordering::Equal,
            Self::Ne => order != Ordering::Equal,
            Self::Lt => order == Ordering::Less,
            Self::Le => order != Ordering::Greater,
            Self::Gt => order == Ordering::Greater,
            Self::Ge => order != Ordering::Less,
        }
    }
}

enum Criterion {
    Number(Compare, f64),
    Logical(Compare, bool),
    Text(TextBound),
    OrderedText(Compare, String),
    Blank(bool),
    Formula(Box<Node>),
}

struct Term {
    column: i32,
    criterion: Criterion,
}

impl Criterion {
    fn from_value(value: CellValue) -> Result<Self> {
        match value {
            CellValue::Number(value) => Ok(Self::Number(Compare::Eq, value)),
            CellValue::Boolean(value) => Ok(Self::Logical(Compare::Eq, value)),
            CellValue::String(value) => Self::from_text(&value),
            CellValue::None => unreachable!("empty criteria are skipped"),
        }
    }

    fn from_text(text: &str) -> Result<Self> {
        let text = text.trim();
        let (compare, value) = [
            (">=", Compare::Ge),
            ("<=", Compare::Le),
            ("<>", Compare::Ne),
            ("=", Compare::Eq),
            (">", Compare::Gt),
            ("<", Compare::Lt),
        ]
        .into_iter()
        .find_map(|(prefix, compare)| text.strip_prefix(prefix).map(|value| (compare, value)))
        .map_or((None, text), |(compare, value)| {
            (Some(compare), value.trim())
        });
        let comparison = compare.unwrap_or(Compare::Eq);
        if value.is_empty() {
            return match comparison {
                Compare::Eq => Ok(Self::Blank(true)),
                Compare::Ne => Ok(Self::Blank(false)),
                _ => Err("Informe um valor depois do operador do critério.".into()),
            };
        }
        if let Ok(value) = number(value).or_else(|_| date(value)) {
            return Ok(Self::Number(comparison, value));
        }
        match value.to_lowercase().as_str() {
            "true" | "verdadeiro" => return Ok(Self::Logical(comparison, true)),
            "false" | "falso" => return Ok(Self::Logical(comparison, false)),
            _ => {}
        }
        if !matches!(comparison, Compare::Eq | Compare::Ne) {
            return Ok(Self::OrderedText(comparison, value.to_lowercase()));
        }
        let pattern = if compare.is_none() && !value.contains(['*', '?', '~']) {
            format!("{value}*")
        } else {
            value.to_owned()
        };
        Ok(Self::Text(TextBound::new(
            pattern,
            matches!(comparison, Compare::Ne),
        )?))
    }
}

impl Book {
    pub fn advanced_filter_options(
        &self,
        sheet: u32,
        selection: GridRange,
    ) -> Result<AdvancedFilterOptions> {
        selection.validate()?;
        let worksheet = self.workbook.worksheet(sheet)?;
        if let Some(saved) = self.saved_filters.get(&sheet).filter(|saved| {
            (saved.top..=saved.bottom).contains(&selection.top)
                && (saved.left..=saved.right).contains(&selection.left)
        }) && let Some(advanced) = saved.advanced
        {
            return Ok(AdvancedFilterOptions {
                source: GridRange::between((saved.top, saved.left), (saved.bottom, saved.right)),
                criteria: advanced.criteria,
                unique: advanced.unique,
            });
        }
        let source = if selection.top == selection.bottom && selection.left == selection.right {
            let anchor = (selection.top, selection.left);
            if let Some(table) = table_limits(self, sheet, anchor.0, anchor.1) {
                GridRange {
                    bottom: table.body_bottom,
                    ..table.area
                }
            } else {
                current_region(worksheet, anchor)
            }
        } else {
            selection
        };
        Ok(AdvancedFilterOptions {
            source,
            criteria: None,
            unique: false,
        })
    }

    pub fn plan_advanced_filter(
        &mut self,
        sheet: u32,
        options: AdvancedFilterOptions,
    ) -> Result<AdvancedFilterPlan> {
        let source = options.source;
        source.validate()?;
        if source.top == source.bottom {
            return Err("O intervalo da lista precisa conter cabeçalhos e dados.".into());
        }
        if let Some(criteria) = options.criteria {
            criteria.validate()?;
            if criteria.top == criteria.bottom {
                return Err("Inclua uma linha de critérios abaixo dos títulos.".into());
            }
            if criteria.intersection(source).is_some() {
                return Err("O intervalo de critérios deve ficar fora da lista.".into());
            }
        }
        if !self.formula_values_current {
            self.evaluate();
        }
        let headers = self.advanced_headers(sheet, source)?;
        let terms = if let Some(criteria) = options.criteria {
            self.advanced_terms(sheet, source, criteria, &headers)?
        } else {
            Vec::new()
        };
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for row in source.top + 1..=source.bottom {
            let mut matches = terms.is_empty();
            for group in &terms {
                let mut accepted = true;
                for term in group {
                    if !self.advanced_matches(sheet, row, term)? {
                        accepted = false;
                        break;
                    }
                }
                if accepted {
                    matches = true;
                    break;
                }
            }
            if matches && options.unique {
                let record: Vec<_> = (source.left..=source.right)
                    .map(|column| {
                        self.get_formatted_cell_value(sheet, row, column)
                            .map(|value| value.to_lowercase())
                    })
                    .collect::<Result<_>>()?;
                matches = seen.insert(record);
            }
            if matches {
                rows.push(row);
            }
        }
        Ok(AdvancedFilterPlan {
            sheet,
            options,
            rows,
        })
    }

    fn advanced_headers(&self, sheet: u32, source: GridRange) -> Result<HashMap<String, i32>> {
        let mut headers = HashMap::new();
        for column in source.left..=source.right {
            let value = self.get_formatted_cell_value(sheet, source.top, column)?;
            let label = value.trim().to_lowercase();
            if !label.is_empty() {
                headers.entry(label).or_insert(column);
            }
        }
        if headers.is_empty() {
            return Err("Preencha os cabeçalhos na primeira linha da lista.".into());
        }
        Ok(headers)
    }

    fn advanced_terms(
        &mut self,
        sheet: u32,
        source: GridRange,
        criteria: GridRange,
        headers: &HashMap<String, i32>,
    ) -> Result<Vec<Vec<Term>>> {
        let columns = (criteria.left..=criteria.right)
            .map(|col| {
                let title = self.get_formatted_cell_value(sheet, criteria.top, col)?;
                Ok((
                    col,
                    headers.get(&title.trim().to_lowercase()).copied(),
                    title,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut terms = Vec::new();
        for row in criteria.top + 1..=criteria.bottom {
            let mut group = Vec::new();
            for (col, source_col, title) in &columns {
                let value = self.get_cell_value_by_index(sheet, row, *col)?;
                if matches!(value, CellValue::None) {
                    continue;
                }
                if let Some(column) = source_col {
                    group.push(Term {
                        column: *column,
                        criterion: Criterion::from_value(value)?,
                    });
                } else {
                    let formula = self.get_localized_cell_content(sheet, row, *col)?;
                    if !formula.starts_with('=')
                        || !self
                            .workbook
                            .worksheet(sheet)?
                            .cell(row, *col)
                            .is_some_and(|cell| cell.has_formula())
                    {
                        return Err(format!(
                            "O cabeçalho de critério «{title}» não está na lista e precisa de uma fórmula."
                        ));
                    }
                    let node = self
                        .model
                        .parse_user_input_formula(sheet, source.top + 1, source.left, &formula)
                        .map_err(|_| "Revise a fórmula no intervalo de critérios.")?
                        .ok_or("O critério precisa ser uma fórmula.")?;
                    group.push(Term {
                        column: source.left,
                        criterion: Criterion::Formula(Box::new(node)),
                    });
                }
            }
            terms.push(group);
        }
        Ok(terms)
    }

    fn advanced_matches(&mut self, sheet: u32, row: i32, term: &Term) -> Result<bool> {
        let col = term.column;
        if let Criterion::Formula(node) = &term.criterion {
            return Ok(self.model.matches_row_predicate(node, sheet, row, col));
        }
        use CellValue::*;
        let value = self.get_cell_value_by_index(sheet, row, col)?;
        Ok(match &term.criterion {
            Criterion::Number(compare, expected) => match value {
                Number(value) => value
                    .partial_cmp(expected)
                    .is_some_and(|order| compare.matches(order)),
                _ => matches!(compare, Compare::Ne),
            },
            Criterion::Logical(compare, expected) => match value {
                Boolean(value) => compare.matches(value.cmp(expected)),
                _ => matches!(compare, Compare::Ne),
            },
            Criterion::Text(pattern) => {
                let display = matches!(value, Number(_) | Boolean(_))
                    .then(|| self.get_formatted_cell_value(sheet, row, col))
                    .transpose()?;
                pattern.matches(&value, display.as_deref())
            }
            Criterion::OrderedText(compare, expected) => {
                matches!(value, String(text) if compare.matches(text.to_lowercase().cmp(expected)))
            }
            Criterion::Blank(blank) => {
                *blank
                    == (matches!(value, None)
                        || matches!(value, String(ref value) if value.is_empty()))
            }
            Criterion::Formula(_) => unreachable!(),
        })
    }

    pub fn apply_advanced_filter(&mut self, plan: AdvancedFilterPlan) -> Result<FilterUpdate> {
        let AdvancedFilterPlan {
            sheet,
            options,
            mut rows,
        } = plan;
        let source = options.source;
        let state = SavedFilter::for_advanced(
            source,
            AdvancedFilterState {
                criteria: options.criteria,
                unique: options.unique,
            },
        )?;
        let mut hidden = vec![true; (source.bottom - source.top) as usize];
        for &row in &rows {
            hidden[(row - source.top - 1) as usize] = false;
        }
        let filter = Filter {
            sheet,
            column: source.left,
            first: source.top + 1,
            last: source.bottom,
            value: String::new(),
        };
        let overlaps: Vec<_> = self
            .active_filters(sheet)
            .filter(|(table, saved)| {
                table.is_none() || saved.top < source.bottom && saved.bottom >= source.top + 1
            })
            .map(|(table, _)| table.map(str::to_owned))
            .collect();
        self.track_filter_change(sheet, |book| {
            book.clear_filters_in_areas(sheet, overlaps.iter().map(Option::as_deref));
            book.saved_filters.insert(sheet, state);
            set_hidden_rows(
                &mut book.workbook.worksheets[sheet as usize].rows,
                filter.first,
                hidden,
            );
            book.recalculate_filter_dependents(sheet);
            let outline = &book.workbook.worksheets[sheet as usize].outline.rows;
            if !outline.hidden_spans().is_empty() {
                rows.retain(|&row| !outline.hides(row));
            }
            Ok(Some((filter, rows)))
        })
    }

    pub fn plan_advanced_copy(
        &self,
        plan: &AdvancedFilterPlan,
        destination: GridRange,
    ) -> Result<(GridRange, Vec<i32>, bool)> {
        destination.validate()?;
        if destination.top != destination.bottom {
            return Err("Informe uma célula ou uma linha com os cabeçalhos de destino.".into());
        }
        let area = plan.options.source;
        let columns = if destination.left == destination.right {
            (area.left..=area.right).collect::<Vec<_>>()
        } else {
            let headers = self.advanced_headers(plan.sheet, area)?;
            (destination.left..=destination.right)
                .map(|column| {
                    let title =
                        self.get_formatted_cell_value(plan.sheet, destination.top, column)?;
                    headers
                        .get(&title.trim().to_lowercase())
                        .copied()
                        .ok_or_else(|| {
                            format!("O cabeçalho de destino «{title}» não existe na lista.")
                        })
                })
                .collect::<Result<Vec<_>>>()?
        };
        let written = GridRange::between(
            (destination.top, destination.left),
            (
                destination.top + plan.rows.len() as i32,
                destination.left + columns.len() as i32 - 1,
            ),
        );
        written.validate()?;
        if written.intersection(area).is_some()
            || plan
                .options
                .criteria
                .is_some_and(|criteria| written.intersection(criteria).is_some())
        {
            return Err("Escolha um destino que não sobreponha a lista nem os critérios.".into());
        }
        let worksheet = self.workbook.worksheet(plan.sheet)?;
        let first =
            written.top + i32::from(destination.left != destination.right && columns.len() > 1);
        let overwrite = (first..=written.bottom).any(|row| {
            worksheet
                .sheet_data
                .cells_in_row_between(row, written.left, written.right)
                .any(|(_, cell)| !matches!(cell.as_ref(), Cell::EmptyCell { .. }))
        });
        Ok((written, columns, overwrite))
    }

    pub fn copy_advanced_filter(
        &mut self,
        plan: AdvancedFilterPlan,
        destination: GridRange,
    ) -> Result<(BlockEdit, GridRange)> {
        let (written, columns, _) = self.plan_advanced_copy(&plan, destination)?;
        let rows = std::iter::once(plan.options.source.top).chain(plan.rows);
        let data = self.capture_grid(plan.sheet, plan.options.source, columns, rows, false)?;
        let (edit, _) =
            self.paste_values_and_number_formats(plan.sheet, (written.top, written.left), &data)?;
        Ok((edit, written))
    }
}

pub(crate) fn parse_range(text: &str) -> Option<GridRange> {
    let text = text.trim().to_ascii_uppercase();
    let (left, right) = text.split_once(':').unwrap_or((&text, &text));
    Some(GridRange::between(coordinate(left)?, coordinate(right)?))
}

pub(super) fn restore_advanced_filters(
    workbook: &Workbook,
    filters: &mut HashMap<u32, SavedFilter>,
) -> Result<()> {
    for (index, sheet) in workbook.worksheets.iter().enumerate() {
        let scope = index as u32;
        if filters.contains_key(&scope) {
            continue;
        }
        let named = |name: &str| {
            workbook.defined_names.iter().find(|entry| {
                entry.sheet_id == Some(sheet.sheet_id) && entry.name.eq_ignore_ascii_case(name)
            })
        };
        if named("_xlnm.Extract").is_some() {
            continue;
        }
        let local_range = |formula: &str| -> Option<GridRange> {
            let (name, reference) = formula.trim_start_matches('=').rsplit_once('!')?;
            let name = name
                .strip_prefix('\'')
                .and_then(|name| name.strip_suffix('\''))
                .unwrap_or(name);
            let name = name.replace("''", "'");
            (name.eq_ignore_ascii_case(&sheet.name))
                .then(|| parse_range(reference))
                .flatten()
        };
        let Some(source) =
            named("_xlnm._FilterDatabase").and_then(|entry| local_range(&entry.formula))
        else {
            continue;
        };
        if source.top == source.bottom {
            continue;
        }
        let criteria_name = named(ADVANCED_CRITERIA);
        let criteria = criteria_name.and_then(|entry| local_range(&entry.formula));
        if criteria_name.is_some() && criteria.is_none() {
            continue;
        }
        let unique = named(ADVANCED_UNIQUE).is_some_and(|entry| {
            entry
                .formula
                .trim_start_matches('=')
                .eq_ignore_ascii_case("TRUE")
        });
        if criteria.is_none()
            && !unique
            && !sheet
                .rows
                .iter()
                .any(|row| row.hidden && row.r > source.top && row.r <= source.bottom)
        {
            continue;
        }
        filters.insert(
            scope,
            SavedFilter::for_advanced(source, AdvancedFilterState { criteria, unique })?,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};

    fn sample() -> (Book, AdvancedFilterOptions) {
        let mut book = blank();
        book.paste_text(
            0,
            (5, 1),
            "Nome\tFrente\tValor\nAna\tNAO\t250\nAna\tNAO\t250\nBia\tSIM\t90\nBruna\tSIM\t300\nCaio\tNAO\t25",
        )
        .unwrap();
        book.paste_text(
            0,
            (1, 5),
            "Frente\tValor\tValor\nNAO\t>=100\t<300\nSIM\t>=300",
        )
        .unwrap();
        let options = AdvancedFilterOptions {
            source: parse_range("A5:C10").unwrap(),
            criteria: parse_range("E1:G3"),
            unique: false,
        };
        (book, options)
    }

    #[test]
    fn grouped_criteria_apply_reapply_and_survive_xlsx_reopening() {
        let (mut book, mut options) = sample();
        assert_eq!(
            book.plan_advanced_filter(0, options).unwrap().rows,
            [6, 7, 9]
        );
        options.unique = true;
        book.set_row_hidden(0, 4, true).unwrap();
        let plan = book.plan_advanced_filter(0, options).unwrap();
        let (view, undo) = book.apply_advanced_filter(plan).unwrap();
        assert_eq!(view.unwrap().1, [6, 9]);
        let mut undo = undo.unwrap();
        undo.swap(&mut book);
        assert!(!book.is_row_hidden(0, 7).unwrap());
        undo.swap(&mut book);
        assert!(book.is_row_hidden(0, 7).unwrap());
        assert!(book.is_row_hidden(0, 4).unwrap());

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("filtro-avancado.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert!(book.range_auto_filter(0).is_none());
        assert_eq!(book.saved_view(0).unwrap().1, [6, 9]);
        assert_eq!(
            book.advanced_filter_options(0, parse_range("A5").unwrap())
                .unwrap(),
            options
        );
        book.paste_text(0, (2, 6), ">=300").unwrap();
        assert_eq!(book.edit_reapply_filter(0, 5, 1).unwrap().0.unwrap().1, [9]);
        let (_, clear) = book.edit_clear_filter(0).unwrap();
        assert!(book.saved_view(0).is_none());
        assert!(!book.is_row_hidden(0, 8).unwrap());
        assert!(book.is_row_hidden(0, 4).unwrap());
        clear.unwrap().swap(&mut book);
        assert_eq!(book.saved_view(0).unwrap().1, [9]);
    }

    #[test]
    fn copies_selected_columns_and_undo_restores_the_previous_contents() {
        let (mut book, mut options) = sample();
        options.unique = true;
        book.paste_text(0, (1, 10), "Valor\tNome\n999\tAnterior")
            .unwrap();
        let plan = book.plan_advanced_filter(0, options).unwrap();
        let destination = parse_range("J1:K1").unwrap();
        let (output, columns, overwrite) = book.plan_advanced_copy(&plan, destination).unwrap();
        assert_eq!(output, parse_range("J1:K3").unwrap());
        assert_eq!(columns, [3, 1]);
        assert!(overwrite);
        assert!(
            book.plan_advanced_copy(&plan, parse_range("A5").unwrap())
                .is_err()
        );
        let (mut edit, _) = book.copy_advanced_filter(plan, destination).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 10).unwrap(),
            CellValue::Number(250.)
        );
        assert_eq!(book.get_formatted_cell_value(0, 3, 11).unwrap(), "Bruna");
        assert!(!book.is_row_hidden(0, 8).unwrap());
        edit.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 2, 11).unwrap(), "Anterior");
    }

    #[test]
    fn evaluates_formula_criteria_relative_to_each_record_and_matches_wildcards() {
        let (mut book, mut options) = sample();
        book.paste_text(0, (1, 9), "Nome\tAcima do limite\nB*")
            .unwrap();
        book.paste_text(0, (2, 10), "=C6>100").unwrap();
        options.criteria = parse_range("I1:J2");
        assert_eq!(book.plan_advanced_filter(0, options).unwrap().rows, [9]);
    }
}
