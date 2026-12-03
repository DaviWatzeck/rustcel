use super::{Book, IgnoredErrors, Result, SearchAddress};
use ironcalc::base::{
    expressions::token::Error,
    types::{Cell, FormulaValue},
};
use std::collections::HashMap;

pub struct FormulaErrorEdit(HashMap<u32, IgnoredErrors>);

impl FormulaErrorEdit {
    pub fn swap(&mut self, book: &mut Book) {
        for (&sheet, rules) in &mut self.0 {
            book.swap_ignored_errors(sheet, rules);
        }
    }
}

pub fn evaluated_formula_error(cell: &Cell) -> Option<&Error> {
    match cell {
        Cell::CellFormula {
            v: FormulaValue::Error { ei, .. },
            ..
        }
        | Cell::ArrayFormula {
            v: FormulaValue::Error { ei, .. },
            ..
        } => Some(ei),
        _ => None,
    }
}

impl Book {
    pub fn formula_error_at(&self, sheet: u32, row: i32, column: i32) -> Option<Error> {
        let cell = self.workbook.worksheet(sheet).ok()?.cell(row, column)?;
        evaluated_formula_error(&cell).cloned()
    }

    pub fn formula_error_is_ignored(&self, sheet: u32, row: i32, column: i32) -> bool {
        self.ignored_errors
            .get(&sheet)
            .is_some_and(|rules| rules.ignores_evaluation(row, column))
    }

    pub fn scan_formula_errors(&self, sheet: u32) -> Result<Vec<SearchAddress>> {
        let tab = self.workbook.worksheet(sheet)?;
        let ignored = self.ignored_errors.get(&sheet);
        Ok(tab
            .sheet_data
            .calculation_cells()
            .filter_map(|(row, column, cell)| {
                (evaluated_formula_error(cell).is_some()
                    && !ignored.is_some_and(|rules| rules.ignores_evaluation(row, column)))
                .then_some(SearchAddress { sheet, row, column })
            })
            .collect())
    }

    pub fn ignore_formula_error(&mut self, at: SearchAddress) -> Result<Option<FormulaErrorEdit>> {
        self.workbook.worksheet(at.sheet)?;
        if self.formula_error_at(at.sheet, at.row, at.column).is_none()
            || self.formula_error_is_ignored(at.sheet, at.row, at.column)
        {
            return Ok(None);
        }
        let mut rules = self
            .ignored_errors
            .get(&at.sheet)
            .cloned()
            .unwrap_or_default();
        rules.ignore_evaluation(at.row, at.column);
        let mut edit = FormulaErrorEdit(HashMap::from([(at.sheet, rules)]));
        edit.swap(self);
        Ok(Some(edit))
    }

    pub fn reset_ignored_formula_errors(&mut self) -> Option<FormulaErrorEdit> {
        let mut edit = FormulaErrorEdit(
            self.ignored_errors
                .iter()
                .filter_map(|(&sheet, rules)| {
                    let mut updated = rules.clone();
                    updated.reset_evaluation();
                    (updated != *rules).then_some((sheet, updated))
                })
                .collect(),
        );
        if edit.0.is_empty() {
            return None;
        }
        edit.swap(self);
        Some(edit)
    }

    pub(super) fn swap_ignored_errors(&mut self, sheet: u32, rules: &mut IgnoredErrors) {
        let previous = self.ignored_errors.remove(&sheet).unwrap_or_default();
        if !rules.is_empty() {
            self.ignored_errors.insert(sheet, std::mem::take(rules));
        }
        *rules = previous;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, insertion, open, save};

    #[test]
    fn scans_only_evaluated_formulas_and_saves_ignored_cells_in_xlsx() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "0\t=1/A1\t=6+1\t=B1*2\n#DIV/0!")
            .unwrap();
        let scan = |book: &Book| {
            book.scan_formula_errors(0)
                .unwrap()
                .iter()
                .map(|at| (at.row, at.column))
                .collect::<Vec<_>>()
        };
        assert_eq!(scan(&book), [(1, 2), (1, 4)]);
        let at = SearchAddress {
            sheet: 0,
            row: 1,
            column: 2,
        };
        assert_eq!(book.formula_error_at(0, 1, 2), Some(Error::DIV));
        let mut ignore = book.ignore_formula_error(at).unwrap().unwrap();
        assert_eq!(scan(&book), [(1, 4)]);
        assert_eq!(book.formula_error_at(0, 1, 2), Some(Error::DIV));
        ignore.swap(&mut book);
        assert_eq!(scan(&book), [(1, 2), (1, 4)]);
        ignore.swap(&mut book);
        let mut rows = insertion(&book, 0, 1, 1).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(scan(&book), [(2, 4)]);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Erros.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert!(reopened.formula_error_is_ignored(0, 2, 2));
        assert_eq!(scan(&reopened), [(2, 4)]);
        reopened.reset_ignored_formula_errors().unwrap();
        assert_eq!(scan(&reopened), [(2, 2), (2, 4)]);
        reopened.paste_text(0, (2, 1), "3").unwrap();
        assert!(scan(&reopened).is_empty());
    }
}
