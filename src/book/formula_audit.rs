use super::{Book, GridRange, SearchAddress};
use ironcalc::base::{
    calc_result::Range,
    expressions::types::CellReferenceIndex,
    types::{Cell, FormulaValue, SpillValue},
};
use std::collections::BTreeSet;

const MAX_LEVEL_EDGES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditDirection {
    Precedents,
    Dependents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AuditArea {
    pub sheet: u32,
    pub range: GridRange,
}

impl From<SearchAddress> for AuditArea {
    fn from(value: SearchAddress) -> Self {
        let cell = (value.row, value.column);
        Self {
            sheet: value.sheet,
            range: GridRange::between(cell, cell),
        }
    }
}

impl From<Range> for AuditArea {
    fn from(value: Range) -> Self {
        Self {
            sheet: value.left.sheet,
            range: GridRange::between(
                (value.left.row, value.left.column),
                (value.right.row, value.right.column),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AuditEdge {
    pub precedent: AuditArea,
    pub dependent: SearchAddress,
    pub error: bool,
}

#[derive(Default)]
pub struct AuditStep {
    pub added: usize,
    pub incomplete: bool,
    pub capped: bool,
}

pub struct FormulaAudit {
    pub root: SearchAddress,
    pub direction: AuditDirection,
    levels: Vec<Vec<AuditEdge>>,
}

impl FormulaAudit {
    pub fn new(root: SearchAddress, direction: AuditDirection) -> Self {
        Self {
            root,
            direction,
            levels: Vec::new(),
        }
    }

    pub fn levels(&self) -> &[Vec<AuditEdge>] {
        &self.levels
    }

    pub fn remove_level(&mut self) {
        self.levels.pop();
    }

    pub fn advance(&mut self, book: &Book) -> AuditStep {
        let existing: BTreeSet<_> = self.levels.iter().flatten().copied().collect();
        let mut new = BTreeSet::new();
        let mut step = AuditStep::default();
        let mut include = |edge| {
            if !existing.contains(&edge) && !new.contains(&edge) {
                if new.len() >= MAX_LEVEL_EDGES {
                    return false;
                }
                new.insert(edge);
            }
            true
        };
        let mut references = Vec::new();
        match self.direction {
            AuditDirection::Precedents => {
                let frontier: BTreeSet<_> = self.levels.last().map_or_else(
                    || BTreeSet::from([self.root.into()]),
                    |level| level.iter().map(|edge| edge.precedent).collect(),
                );
                'search: for area in frontier {
                    let Ok(sheet) = book.workbook.worksheet(area.sheet) else {
                        continue;
                    };
                    let r = area.range;
                    for (row, column, cell) in sheet
                        .sheet_data
                        .cells_in_rectangle(r.top, r.left, r.bottom, r.right)
                    {
                        if !cell.has_formula() && !matches!(&*cell, Cell::SpillCell { .. }) {
                            continue;
                        }
                        let dependent = SearchAddress {
                            sheet: area.sheet,
                            row,
                            column,
                        };
                        step.incomplete |= !book.formula_audit_references(
                            engine_address(dependent),
                            &cell,
                            &mut references,
                        );
                        let error = has_error(&cell);
                        for range in references.drain(..) {
                            if !include(AuditEdge {
                                precedent: range.into(),
                                dependent,
                                error,
                            }) {
                                step.capped = true;
                                break 'search;
                            }
                        }
                    }
                }
            }
            AuditDirection::Dependents => {
                let frontier: BTreeSet<_> = self.levels.last().map_or_else(
                    || BTreeSet::from([self.root]),
                    |level| level.iter().map(|edge| edge.dependent).collect(),
                );
                'search: for (sheet, worksheet) in book.workbook.worksheets.iter().enumerate() {
                    let sheet = sheet as u32;
                    for (row, column, cell) in worksheet.sheet_data.calculation_cells() {
                        // Spill followers have no formula of their own. Their addresses
                        // can still serve as the source of a direct reference.
                        if !cell.has_formula() {
                            continue;
                        }
                        let dependent = SearchAddress { sheet, row, column };
                        step.incomplete |= !book.formula_audit_references(
                            engine_address(dependent),
                            cell,
                            &mut references,
                        );
                        let error = has_error(cell);
                        for range in references.drain(..).map(AuditArea::from) {
                            let r = range.range;
                            let first = SearchAddress {
                                sheet: range.sheet,
                                row: r.top,
                                column: r.left,
                            };
                            let last = SearchAddress {
                                sheet: range.sheet,
                                row: r.bottom,
                                column: r.right,
                            };
                            for &source in frontier.range(first..=last) {
                                if r.contains(source.row, source.column)
                                    && !include(AuditEdge {
                                        precedent: source.into(),
                                        dependent,
                                        error,
                                    })
                                {
                                    step.capped = true;
                                    break 'search;
                                }
                            }
                        }
                    }
                }
            }
        }
        step.added = new.len();
        if !new.is_empty() {
            self.levels.push(new.into_iter().collect());
        }
        step
    }
}

fn engine_address(address: SearchAddress) -> CellReferenceIndex {
    CellReferenceIndex {
        sheet: address.sheet,
        row: address.row,
        column: address.column,
    }
}

fn has_error(cell: &Cell) -> bool {
    matches!(
        cell,
        Cell::CellFormula {
            v: FormulaValue::Error { .. },
            ..
        } | Cell::ArrayFormula {
            v: FormulaValue::Error { .. },
            ..
        } | Cell::SpillCell {
            v: SpillValue::Error(_),
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{NameChange, blank};

    fn address(sheet: u32, row: i32, column: i32) -> SearchAddress {
        SearchAddress { sheet, row, column }
    }

    #[test]
    fn tracks_ranges_relative_coordinates_and_levels_across_sheets() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "2\t=A1*2\t=SUM($A1:B1)\n3\t=A2*2\t=SUM($A2:B2)")
            .unwrap();
        book.add_sheet("Outra aba").unwrap();
        let title = book.workbook.worksheets[0].name.clone();
        book.paste_text(1, (1, 1), &format!("='{title}'!C2*3"))
            .unwrap();
        let mut upstream = FormulaAudit::new(address(1, 1, 1), AuditDirection::Precedents);
        assert_eq!(upstream.advance(&book).added, 1);
        assert_eq!(upstream.levels()[0][0].precedent, address(0, 2, 3).into());
        assert_eq!(upstream.advance(&book).added, 1);
        let range = upstream.levels()[1][0].precedent;
        assert_eq!(
            range,
            AuditArea {
                sheet: 0,
                range: GridRange::between((2, 1), (2, 2))
            }
        );
        assert_eq!(upstream.advance(&book).added, 1);
        assert_eq!(upstream.levels()[2][0].dependent, address(0, 2, 2));
        assert_eq!(upstream.advance(&book).added, 0);

        let mut downstream = FormulaAudit::new(address(0, 2, 1), AuditDirection::Dependents);
        assert_eq!(downstream.advance(&book).added, 2);
        assert_eq!(downstream.advance(&book).added, 2);
        assert!(
            downstream.levels()[1]
                .iter()
                .any(|edge| edge.dependent == address(1, 1, 1))
        );
        assert_eq!(downstream.advance(&book).added, 0);
        downstream.remove_level();
        assert_eq!(downstream.advance(&book).added, 2);
    }

    #[test]
    fn stops_at_cycles_and_reports_runtime_addresses_without_losing_static_ones() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.paste_text(0, (1, 1), "=B1\t=A1\t\t1").unwrap();
        book.edit_value(0, 1, 3, "=A1+INDIRECT(\"D1\")".into())
            .unwrap();
        let mut circular = FormulaAudit::new(address(0, 1, 1), AuditDirection::Precedents);
        assert_eq!(circular.advance(&book).added, 1);
        assert!(circular.levels()[0][0].error);
        assert_eq!(circular.advance(&book).added, 1);
        assert_eq!(circular.advance(&book).added, 0);
        let mut dynamic = FormulaAudit::new(address(0, 1, 3), AuditDirection::Precedents);
        let step = dynamic.advance(&book);
        assert_eq!(step.added, 1);
        assert!(step.incomplete);
    }

    #[test]
    fn tracks_named_ranges_whole_columns_and_spilled_results_without_expanding_ranges() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.paste_text(0, (1, 1), "2\n3").unwrap();
        let named = GridRange::between((1, 1), (2, 1));
        book.edit_defined_name(
            NameChange::Create {
                name: "Entradas".into(),
                scope: None,
            },
            Some((0, named)),
        )
        .unwrap();
        book.paste_text(0, (1, 2), "=SUM(Entradas)\t=SUM(A:A)")
            .unwrap();
        book.edit_value(0, 1, 4, "=SEQUENCE(3)".into()).unwrap();
        book.edit_value(0, 1, 5, "=SUM(D1#)".into()).unwrap();
        book.evaluate();
        assert_eq!(book.get_formatted_cell_value(0, 1, 5).unwrap(), "6");
        for (column, expected) in [
            (2, named),
            (3, GridRange::between((1, 1), (1_048_576, 1))),
            (5, GridRange::between((1, 4), (3, 4))),
        ] {
            let mut upstream = FormulaAudit::new(address(0, 1, column), AuditDirection::Precedents);
            assert_eq!(upstream.advance(&book).added, 1, "column {column}");
            assert_eq!(upstream.levels()[0][0].precedent.range, expected);
        }
        let mut cell_in_spill = FormulaAudit::new(address(0, 3, 4), AuditDirection::Dependents);
        assert_eq!(cell_in_spill.advance(&book).added, 1);
        assert_eq!(cell_in_spill.levels()[0][0].dependent, address(0, 1, 5));
    }

    #[test]
    fn tracks_structured_table_references_after_reopening_xlsx() {
        let mut book = blank();
        book.set_language("en").unwrap();
        book.paste_text(0, (1, 1), "ID\tValor\n1\t10\n2\t20")
            .unwrap();
        let table = GridRange::between((1, 1), (3, 2));
        book.create_table(0, table, "Registros", true).unwrap();
        book.edit_value(0, 1, 4, "=SUM(Registros[Valor])".into())
            .unwrap();
        book.evaluate();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Auditoria.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (reopened, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty());
        let mut upstream = FormulaAudit::new(address(0, 1, 4), AuditDirection::Precedents);
        assert_eq!(upstream.advance(&reopened).added, 1);
        assert_eq!(
            upstream.levels()[0][0].precedent.range,
            GridRange::between((2, 2), (3, 2))
        );
        let mut downstream = FormulaAudit::new(address(0, 3, 2), AuditDirection::Dependents);
        assert_eq!(downstream.advance(&reopened).added, 1);
        assert_eq!(downstream.levels()[0][0].dependent, address(0, 1, 4));
    }
}
