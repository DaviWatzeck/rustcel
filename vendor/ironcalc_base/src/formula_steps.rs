//! A read-only trace of the evaluation of one worksheet formula.

use std::{collections::HashSet, mem, sync::Arc};

use crate::{
    calc_result::CalcResult,
    expressions::{
        parser::{stringify::to_localized_string, Node},
        types::{CellReferenceIndex, CellReferenceRC},
        utils::number_to_column,
    },
    model::Model,
    DataTableDefinition,
};

const MAX_STEPS: usize = 256;
const MAX_TEXT_BYTES: usize = 4096;

/// An evaluated subexpression and the value it returned.
pub struct FormulaStep {
    /// Text of the subexpression in the workbook's locale.
    pub expression: String,
    /// Value produced by this evaluation.
    pub value: String,
    /// Formula that can be inspected at this reference, on its first occurrence.
    pub reference: Option<CellReferenceIndex>,
}

/// A trace in the order expressions completed, followed by the final value.
pub struct FormulaSteps {
    /// Original formula text in the workbook's locale.
    pub formula: String,
    /// The subexpressions the engine actually evaluated.
    pub steps: Vec<FormulaStep>,
    /// Final evaluation result, with the real cell value for an array anchor.
    pub result: String,
    /// Whether additional intermediate results were omitted.
    pub truncated: bool,
}

#[derive(Default)]
pub(crate) struct Trace {
    steps: Vec<FormulaStep>,
    references: HashSet<CellReferenceIndex>,
    truncated: bool,
}

fn compact(mut text: String) -> String {
    if text.len() > MAX_TEXT_BYTES {
        text.truncate(text.floor_char_boundary(MAX_TEXT_BYTES));
        text.push('…');
    }
    text
}

impl Model<'_> {
    /// Inspect the active cell's formula without recalculating the workbook.
    /// References read the values on the sheet. An inspector can request its
    /// own trace for a referenced formula, without substituting a new value.
    pub fn evaluate_formula_steps(
        &mut self,
        cell: CellReferenceIndex,
    ) -> Result<FormulaSteps, String> {
        let sheet = self.workbook.worksheet(cell.sheet)?;
        let formula_id = sheet
            .cell(cell.row, cell.column)
            .and_then(|value| value.get_formula())
            .ok_or("Selecione uma célula que contém uma fórmula.")?;
        let node = Arc::clone(&self.parsed_formulas[cell.sheet as usize][formula_id as usize].0);
        if DataTableDefinition::from_formula(&node).is_some() {
            return Err("Selecione uma fórmula fora dos resultados da tabela de dados.".into());
        }
        let formula = self.get_localized_cell_content(cell.sheet, cell.row, cell.column)?;
        let cached = self.stored_value(cell);
        if matches!(
            &cached,
            CalcResult::Error {
                error: crate::expressions::token::Error::CIRC,
                ..
            }
        ) {
            return Ok(FormulaSteps {
                formula,
                steps: Vec::new(),
                result: self.formula_step_value(&cached),
                truncated: false,
            });
        }

        let evaluation = mem::take(&mut self.evaluation);
        let links = mem::take(&mut self.links);
        let variables = mem::take(&mut self.variable_stack);
        let variable_id = mem::take(&mut self.last_variable_id);
        let lambdas = mem::take(&mut self.lambdas);
        let lambda_id = mem::take(&mut self.last_lambda_id);
        self.formula_steps = Some(Trace::default());
        let value = self.evaluate_node_in_context(&node, cell);
        let trace = self.formula_steps.take().unwrap_or_default();
        self.evaluation = evaluation;
        self.links = links;
        self.variable_stack = variables;
        self.last_variable_id = variable_id;
        self.lambdas = lambdas;
        self.last_lambda_id = lambda_id;

        let result = match value {
            CalcResult::Range { left, right } if left == right => {
                self.formula_step_value(&self.stored_value(left))
            }
            CalcResult::Range { .. } | CalcResult::Array(_) | CalcResult::Lambda(_) => {
                self.formula_step_value(&cached)
            }
            _ => self.formula_step_value(&value),
        };
        Ok(FormulaSteps {
            formula,
            steps: trace.steps,
            result,
            truncated: trace.truncated,
        })
    }

    pub(crate) fn record_formula_step(
        &mut self,
        node: &Node,
        cell: CellReferenceIndex,
        value: &CalcResult,
    ) {
        let Some(trace) = &mut self.formula_steps else {
            return;
        };
        if matches!(
            node,
            Node::StringKind(_) | Node::NumberKind(_) | Node::BooleanKind(_) | Node::EmptyArgKind
        ) {
            return;
        }
        if trace.steps.len() == MAX_STEPS {
            trace.truncated = true;
            return;
        }
        let Ok(sheet) = self.workbook.worksheet(cell.sheet) else {
            return;
        };
        let context = CellReferenceRC {
            sheet: sheet.get_name(),
            row: cell.row,
            column: cell.column,
        };
        let expression = compact(to_localized_string(
            node,
            &context,
            self.locale,
            self.language,
        ));
        let reference = match node {
            Node::ReferenceKind {
                sheet_index,
                absolute_row,
                absolute_column,
                row,
                column,
                ..
            } => {
                let target = CellReferenceIndex {
                    sheet: *sheet_index,
                    row: if *absolute_row { *row } else { cell.row + *row },
                    column: if *absolute_column {
                        *column
                    } else {
                        cell.column + *column
                    },
                };
                self.workbook
                    .worksheet(target.sheet)
                    .ok()
                    .and_then(|sheet| sheet.cell(target.row, target.column))
                    .filter(|value| {
                        value.has_formula() && target != cell && trace.references.insert(target)
                    })
                    .map(|_| target)
            }
            _ => None,
        };
        let value = self.formula_step_value(value);
        if let Some(trace) = &mut self.formula_steps {
            trace.steps.push(FormulaStep {
                expression,
                value,
                reference,
            });
        }
    }

    fn formula_step_value(&self, value: &CalcResult) -> String {
        match value {
            CalcResult::Number(value) => to_localized_string(
                &Node::NumberKind(*value),
                &CellReferenceRC {
                    sheet: String::new(),
                    row: 1,
                    column: 1,
                },
                self.locale,
                self.language,
            ),
            CalcResult::String(value) => compact(format!("\"{}\"", value.replace('"', "\"\""))),
            CalcResult::Boolean(value) => {
                if *value {
                    self.language.booleans.r#true.clone()
                } else {
                    self.language.booleans.r#false.clone()
                }
            }
            CalcResult::Error { error, .. } => error.to_localized_error_string(self.language),
            CalcResult::Range { left, right } => {
                let address = |cell: &CellReferenceIndex| {
                    format!(
                        "{}{}",
                        number_to_column(cell.column).unwrap_or_default(),
                        cell.row
                    )
                };
                let sheet = self
                    .workbook
                    .worksheet(left.sheet)
                    .map_or("", |sheet| sheet.name.as_str());
                format!("{sheet}!{}:{}", address(left), address(right))
            }
            CalcResult::Array(rows) => format!(
                "Matriz {} × {}",
                rows.len(),
                rows.first().map_or(0, Vec::len)
            ),
            CalcResult::EmptyCell => "0 (célula vazia)".into(),
            CalcResult::EmptyArg => "Argumento omitido".into(),
            CalcResult::Lambda(_) => "LAMBDA".into(),
        }
    }
}
