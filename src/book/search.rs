use super::{BlockEdit, Book, GridRange, Result};
use ironcalc::base::{
    language::get_language,
    locale::get_locale,
    types::{Cell, SheetState},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScope {
    Sheet(u32),
    Selection(u32, GridRange),
    Workbook,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchIn {
    #[default]
    Formulas,
    Values,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchOrder {
    #[default]
    Rows,
    Columns,
}

impl SearchOrder {
    pub fn key(self, address: SearchAddress) -> (u32, i32, i32) {
        match self {
            Self::Rows => (address.sheet, address.row, address.column),
            Self::Columns => (address.sheet, address.column, address.row),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SearchQuery {
    pub text: String,
    pub look_in: SearchIn,
    pub match_case: bool,
    pub whole_cell: bool,
    pub order: SearchOrder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct SearchAddress {
    pub sheet: u32,
    pub row: i32,
    pub column: i32,
}

struct SearchPattern {
    expression: Regex,
}

impl SearchPattern {
    fn new(query: &SearchQuery) -> Result<Self> {
        if query.text.is_empty() {
            return Err("Digite o que deseja localizar.".into());
        }
        let expression = crate::wildcard::compile(&query.text, query.match_case, query.whole_cell)
            .map_err(|error| format!("O critério de busca é muito complexo. {error}"))?;
        Ok(Self { expression })
    }

    fn replace(&self, source: &str, value: &str) -> Option<String> {
        let mut matches = self
            .expression
            .find_iter(source)
            .filter(|found| !found.is_empty());
        let first = matches.next()?;
        let mut output = String::with_capacity(source.len());
        let mut end = 0;
        for found in std::iter::once(first).chain(matches) {
            output.push_str(&source[end..found.start()]);
            output.push_str(value);
            end = found.end();
        }
        output.push_str(&source[end..]);
        (output != source).then_some(output)
    }
}

pub struct SearchEdit {
    blocks: Vec<BlockEdit>,
    cells: usize,
    applied: bool,
}

impl SearchEdit {
    pub fn len(&self) -> usize {
        self.cells
    }

    pub fn is_empty(&self) -> bool {
        self.cells == 0
    }

    pub fn swap(&mut self, book: &mut Book) {
        if self.applied {
            for edit in self.blocks.iter_mut().rev() {
                edit.swap_states(book);
            }
        } else {
            for edit in &mut self.blocks {
                edit.swap_states(book);
            }
        }
        book.evaluate();
        self.applied = !self.applied;
    }
}

impl Book {
    pub fn find_cells(
        &self,
        scope: SearchScope,
        query: &SearchQuery,
    ) -> Result<Vec<SearchAddress>> {
        self.find_matching(scope, query, false)
    }

    pub fn find_replaceable_cells(
        &self,
        scope: SearchScope,
        query: &SearchQuery,
    ) -> Result<Vec<SearchAddress>> {
        self.find_matching(scope, query, true)
    }

    fn find_matching(
        &self,
        scope: SearchScope,
        query: &SearchQuery,
        raw: bool,
    ) -> Result<Vec<SearchAddress>> {
        let pattern = SearchPattern::new(query)?;
        let look_in = if raw {
            SearchIn::Formulas
        } else {
            query.look_in
        };
        let locale = get_locale(&self.get_locale())?;
        let language = get_language(&self.get_language())?;
        let mut results = Vec::new();
        self.visit_search(scope, look_in, |address, cell| {
            let candidate = match cell {
                Cell::SharedString { si, .. } => {
                    match self.workbook.shared_strings.get(*si as usize) {
                        Some(text) => Cow::Borrowed(text.as_str()),
                        None => return Ok(()),
                    }
                }
                Cell::CellFormula { .. } | Cell::ArrayFormula { .. }
                    if look_in == SearchIn::Formulas =>
                {
                    Cow::Owned(self.get_localized_cell_content(
                        address.sheet,
                        address.row,
                        address.column,
                    )?)
                }
                Cell::SpillCell { .. } if look_in == SearchIn::Formulas => return Ok(()),
                _ if raw => Cow::Owned(cell.get_localized_text(
                    &self.workbook.shared_strings,
                    locale,
                    language,
                )),
                _ => Cow::Owned(self.get_formatted_cell_value(
                    address.sheet,
                    address.row,
                    address.column,
                )?),
            };
            if !candidate.is_empty() && pattern.expression.is_match(&candidate) {
                results.push(address);
            }
            Ok(())
        })?;
        if query.order == SearchOrder::Columns {
            results.sort_unstable_by_key(|&address| query.order.key(address));
        }
        Ok(results)
    }

    pub fn replace_cells(
        &mut self,
        scope: SearchScope,
        query: &SearchQuery,
        replacement: &str,
        only: Option<SearchAddress>,
    ) -> Result<SearchEdit> {
        let pattern = SearchPattern::new(query)?;
        let locale = get_locale(&self.get_locale())?;
        let language = get_language(&self.get_language())?;
        let mut changes = std::collections::BTreeMap::<u32, Vec<(i32, i32, String)>>::new();
        let scope = if let Some(target) = only {
            let position = (target.row, target.column);
            let area = GridRange::between(position, position);
            let allowed = match scope {
                SearchScope::Workbook => {
                    self.workbook.worksheet(target.sheet)?.state == SheetState::Visible
                }
                SearchScope::Sheet(sheet) => sheet == target.sheet,
                SearchScope::Selection(sheet, range) => {
                    sheet == target.sheet
                        && (range.top..=range.bottom).contains(&target.row)
                        && (range.left..=range.right).contains(&target.column)
                }
            };
            if !allowed {
                return Err("A célula está fora da área de busca.".into());
            }
            SearchScope::Selection(target.sheet, area)
        } else {
            scope
        };
        self.visit_search(scope, SearchIn::Formulas, |address, cell| {
            let original = match cell {
                Cell::SharedString { si, .. } => {
                    match self.workbook.shared_strings.get(*si as usize) {
                        Some(text) => Cow::Borrowed(text.as_str()),
                        None => return Ok(()),
                    }
                }
                Cell::CellFormula { .. } | Cell::ArrayFormula { .. } => Cow::Owned(
                    self.get_localized_cell_content(address.sheet, address.row, address.column)?,
                ),
                Cell::SpillCell { .. } => return Ok(()),
                _ => Cow::Owned(cell.get_localized_text(
                    &self.workbook.shared_strings,
                    locale,
                    language,
                )),
            };
            if let Some(updated) = pattern.replace(&original, replacement) {
                changes.entry(address.sheet).or_default().push((
                    address.row,
                    address.column,
                    updated,
                ));
            }
            Ok(())
        })?;

        let mut blocks = Vec::new();
        let mut cells = 0;
        for (sheet, changes) in changes {
            match self.write_replacements(sheet, changes) {
                Ok(edit) => {
                    cells += edit.len();
                    blocks.push(edit);
                }
                Err(error) => {
                    for block in blocks.iter_mut().rev() {
                        block.swap_states(self);
                    }
                    self.evaluate();
                    return Err(error);
                }
            }
        }
        if cells != 0 {
            self.evaluate();
        }
        Ok(SearchEdit {
            blocks,
            cells,
            applied: true,
        })
    }

    fn visit_search(
        &self,
        scope: SearchScope,
        look_in: SearchIn,
        mut visit: impl FnMut(SearchAddress, &Cell) -> Result<()>,
    ) -> Result<()> {
        let (one_sheet, area) = match scope {
            SearchScope::Sheet(sheet) => (Some(sheet), None),
            SearchScope::Selection(sheet, range) => (Some(sheet), Some(range)),
            SearchScope::Workbook => (None, None),
        };
        if let Some(sheet) = one_sheet {
            self.workbook.worksheet(sheet)?;
        }
        if area.is_some_and(|range| {
            !(1..=1_048_576).contains(&range.top)
                || !(range.top..=1_048_576).contains(&range.bottom)
                || !(1..=16_384).contains(&range.left)
                || !(range.left..=16_384).contains(&range.right)
        }) {
            return Err("A seleção de busca ultrapassa os limites da planilha.".into());
        }
        for (index, worksheet) in self.workbook.worksheets.iter().enumerate() {
            let sheet = index as u32;
            if one_sheet.is_some_and(|only| only != sheet)
                || (one_sheet.is_none() && worksheet.state != SheetState::Visible)
            {
                continue;
            }
            let filter_rows: Vec<_> = self
                .active_filters(sheet)
                .map(|(_, filter)| filter.top + 1..=filter.bottom)
                .collect();
            let hidden: HashSet<_> = worksheet
                .rows
                .iter()
                .filter(|row| {
                    row.hidden
                        && (look_in == SearchIn::Values
                            || filter_rows.iter().any(|body| body.contains(&row.r)))
                })
                .map(|row| row.r)
                .collect();
            let hidden_columns: Vec<_> = worksheet
                .cols
                .iter()
                .filter(|column| column.hidden)
                .map(|column| column.min..=column.max)
                .collect();
            let mut candidate = |row, column, cell: &Cell| {
                if hidden.contains(&row)
                    || (look_in == SearchIn::Values
                        && (worksheet.outline.rows.hides(row)
                            || worksheet.outline.columns.hides(column)
                            || hidden_columns
                                .iter()
                                .any(|columns| columns.contains(&column))))
                    || matches!(cell, Cell::EmptyCell { .. })
                {
                    return Ok(());
                }
                visit(SearchAddress { sheet, row, column }, cell)
            };
            if let Some(area) = area {
                for row in area.top..=area.bottom {
                    for (column, cell) in worksheet
                        .sheet_data
                        .cells_in_row_between(row, area.left, area.right)
                    {
                        candidate(row, column, cell.as_ref())?;
                    }
                }
            } else {
                for (row, column, cell) in worksheet.sheet_data.cells() {
                    candidate(row, column, cell.as_ref())?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_excel_wildcards_without_interpreting_replacement() {
        let match_text = |pattern: &str, input| {
            SearchPattern::new(&SearchQuery {
                text: pattern.into(),
                ..SearchQuery::default()
            })
            .unwrap()
            .replace(input, "$1")
        };
        assert_eq!(match_text("a*b", "axbayb abc").as_deref(), Some("$1$1 $1c"));
        assert_eq!(match_text("*", "Teste").as_deref(), Some("$1"));
        assert_eq!(match_text("*?", "abc").as_deref(), Some("$1$1$1"));
        assert_eq!(match_text("a*", "xaxa").as_deref(), Some("x$1"));
        assert_eq!(match_text("a?b", "a\nb").as_deref(), Some("$1"));
        assert_eq!(match_text("~*", "a*b").as_deref(), Some("a$1b"));
    }

    #[test]
    fn invalid_formula_rolls_back_changes_on_prior_sheets() {
        let mut book = super::super::blank();
        book.update_cell_with_text(0, 1, 1, "local1").unwrap();
        book.add_sheet("Outra").unwrap();
        book.update_cell_with_formula(1, 1, 1, "=1+2".into())
            .unwrap();
        book.evaluate();
        let query = SearchQuery {
            text: "1".into(),
            ..SearchQuery::default()
        };
        assert!(
            book.replace_cells(SearchScope::Workbook, &query, ")", None)
                .is_err()
        );
        assert_eq!(book.get_formatted_cell_value(0, 1, 1).unwrap(), "local1");
        assert_eq!(book.get_localized_cell_content(1, 1, 1).unwrap(), "=1+2");
        assert_eq!(book.get_formatted_cell_value(1, 1, 1).unwrap(), "3");
    }
}
