use super::{BlockEdit, Book, Cell, FormulaValue, GridRange, Result, WriteValue};
use ironcalc::base::{Model, cell::CellValue, expressions::types::CellReferenceIndex};

const MAX_TRIALS: usize = 128;
const GOAL_TOLERANCE: f64 = 1e-9;

#[derive(Clone, Copy, Debug)]
pub struct GoalSeekRequest {
    pub sheet: u32,
    pub formula: (i32, i32),
    pub input: (i32, i32),
    pub target: f64,
}

impl GoalSeekRequest {
    pub fn parse_target(text: &str) -> Result<f64> {
        let text = text.trim();
        if let Some(percent) = text.strip_suffix('%') {
            return crate::filter::number(percent).map(|value| value / 100.);
        }
        crate::filter::number(text)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GoalEstimate {
    pub input: f64,
    pub output: f64,
    pub reached: bool,
}

#[derive(Debug)]
pub struct GoalSeekPlan {
    request: GoalSeekRequest,
    initial_input: Option<f64>,
    pub initial_result: Option<f64>,
    pub already_reached: bool,
    pub estimate: Option<GoalEstimate>,
}

impl GoalSeekPlan {
    pub fn request(&self) -> GoalSeekRequest {
        self.request
    }
}

fn residual(observed: f64, target: f64) -> f64 {
    (observed - target) / if target == 0. { 1. } else { target.abs() }
}

fn meets_goal(observed: f64, target: f64) -> bool {
    residual(observed, target).abs() <= GOAL_TOLERANCE
}

#[derive(Clone, Copy)]
struct Trial {
    input: f64,
    output: f64,
    error: f64,
}

struct Search<'a> {
    probe: &'a mut dyn FnMut(f64) -> Option<f64>,
    target: f64,
    tried: Vec<f64>,
    results: Vec<Trial>,
    best: Option<Trial>,
}

impl Search<'_> {
    fn measure(&mut self, input: f64) -> Option<Trial> {
        if !input.is_finite() || self.tried.len() >= MAX_TRIALS || self.tried.contains(&input) {
            return None;
        }
        self.tried.push(input);
        let output = (self.probe)(input)?;
        let trial = Trial {
            input,
            output,
            error: residual(output, self.target),
        };
        let index = self
            .results
            .partition_point(|previous| previous.input < input);
        self.results.insert(index, trial);
        if self
            .best
            .is_none_or(|best| trial.error.abs() < best.error.abs())
        {
            self.best = Some(trial);
        }
        Some(trial)
    }

    fn converged(&self) -> bool {
        self.best
            .is_some_and(|trial| trial.error.abs() <= GOAL_TOLERANCE)
    }

    fn refine_bracket(&mut self, mut left: Trial, mut right: Trial) {
        for _ in 0..52 {
            let midpoint = left.input.midpoint(right.input);
            let guess = secant(left, right).filter(|guess| {
                (left.input.midpoint(midpoint)..=right.input.midpoint(midpoint)).contains(guess)
            });
            let measured = guess
                .and_then(|guess| self.measure(guess))
                .or_else(|| self.measure(midpoint));
            let Some(trial) = measured else { break };
            if self.converged() {
                break;
            }
            if left.error.is_sign_positive() == trial.error.is_sign_positive() {
                left = trial;
            } else {
                right = trial;
            }
        }
    }

    fn advance(&mut self) {
        let pair = self.results.windows(2).find_map(|pair| {
            let (left, right) = (pair[0], pair[1]);
            let middle = left.input.midpoint(right.input);
            (left.error.is_sign_positive() != right.error.is_sign_positive()
                && middle > left.input
                && middle < right.input
                && !self.tried.contains(&middle))
            .then_some((left, right))
        });
        if let Some((left, right)) = pair {
            self.refine_bracket(left, right);
        } else if let Some(best) = self.best {
            let neighbor = self
                .results
                .iter()
                .copied()
                .filter(|trial| trial.error != best.error && trial.error.is_finite())
                .min_by(|a, b| {
                    (a.input - best.input)
                        .abs()
                        .total_cmp(&(b.input - best.input).abs())
                });
            if let Some(value) = neighbor.and_then(|other| secant(other, best)) {
                self.measure(value);
            }
        }
    }
}

fn secant(left: Trial, right: Trial) -> Option<f64> {
    let difference = right.error - left.error;
    if difference == 0. || !difference.is_finite() {
        return None;
    }
    let guess = right.input - (right.error / difference) * (right.input - left.input);
    guess.is_finite().then_some(guess)
}

fn seek(target: f64, start: f64, probe: &mut dyn FnMut(f64) -> Option<f64>) -> Option<Trial> {
    let mut search = Search {
        probe,
        target,
        tried: Vec::new(),
        results: Vec::new(),
        best: None,
    };
    search.measure(start);
    let mut radius = (start.abs() * 0.01).max(0.01);
    for _ in 0..36 {
        if search.converged() || search.tried.len() >= MAX_TRIALS {
            break;
        }
        search.measure(start + radius);
        if !search.converged() {
            search.measure(start - radius);
        }
        if !search.converged() {
            search.advance();
        }
        radius *= 4.;
    }
    search.best
}

fn current_input(book: &Book, request: GoalSeekRequest) -> Result<Option<f64>> {
    let (row, column) = request.input;
    let sheet = book.workbook.worksheet(request.sheet)?;
    if sheet.is_covered_cell(row, column) {
        return Err("Selecione a célula principal da mesclagem.".into());
    }
    match sheet.cell(row, column).as_deref() {
        None | Some(Cell::EmptyCell { .. }) => Ok(None),
        Some(Cell::NumberCell { v, .. }) if v.is_finite() => Ok(Some(*v)),
        _ => Err("A célula a alterar precisa estar vazia ou conter um número fixo.".into()),
    }
}

fn number_at(model: &Model<'_>, at: CellReferenceIndex) -> Result<Option<f64>> {
    Ok(
        match model.get_cell_value_by_index(at.sheet, at.row, at.column)? {
            CellValue::Number(value) if value.is_finite() => Some(value),
            _ => None,
        },
    )
}

impl Book {
    pub fn plan_goal_seek(&self, request: GoalSeekRequest) -> Result<GoalSeekPlan> {
        if !request.target.is_finite() {
            return Err("Informe uma meta numérica finita.".into());
        }
        for cell in [request.formula, request.input] {
            GridRange::between(cell, cell).validate()?;
        }
        if request.formula == request.input {
            return Err("Use células diferentes para a fórmula e o valor a alterar.".into());
        }
        let position = |(row, column)| CellReferenceIndex {
            sheet: request.sheet,
            row,
            column,
        };
        let formula = position(request.formula);
        let input = position(request.input);
        let worksheet = self.workbook.worksheet(request.sheet)?;
        if !worksheet
            .cell(formula.row, formula.column)
            .is_some_and(|cell| cell.has_formula())
        {
            return Err(
                "A célula definida precisa conter uma fórmula que retorne um número.".into(),
            );
        }
        let initial_input = current_input(self, request)?;

        let language = self.get_language();
        let mut working = Model::from_workbook(self.workbook.clone(), &language)?;
        working.set_worksheet_filter_intervals(crate::book::worksheet_filter_intervals(
            &self.saved_filters,
        ));
        working.evaluate();
        let initial_result = number_at(&working, formula)?;
        let already_reached = initial_result.is_some_and(|value| meets_goal(value, request.target));
        let estimate = if already_reached {
            None
        } else {
            let best = working.with_numeric_trials(input, formula, |probe| {
                let best = seek(request.target, initial_input.unwrap_or_default(), probe);
                best.map(|trial| (trial, probe(trial.input)))
            });
            let Some((trial, confirmation)) = best else {
                return Err(
                    "A fórmula precisa produzir um resultado numérico durante a busca.".into(),
                );
            };
            if !confirmation.is_some_and(|actual| meets_goal(actual, trial.output)) {
                return Err(
                    "A fórmula produziu resultados diferentes para o mesmo valor de entrada."
                        .into(),
                );
            }
            let improved = initial_result
                .is_none_or(|old| trial.error.abs() < residual(old, request.target).abs());
            (improved && initial_input != Some(trial.input)).then_some(GoalEstimate {
                input: trial.input,
                output: trial.output,
                reached: meets_goal(trial.output, request.target),
            })
        };
        Ok(GoalSeekPlan {
            request,
            initial_input,
            initial_result,
            already_reached,
            estimate,
        })
    }

    pub fn apply_goal_seek(&mut self, plan: GoalSeekPlan) -> Result<(BlockEdit, GridRange)> {
        let request = plan.request;
        let estimate = plan
            .estimate
            .ok_or("A busca não tem um valor para aplicar.")?;
        if current_input(self, request)? != plan.initial_input {
            return Err("O valor de entrada mudou. Calcule a meta novamente.".into());
        }
        let (row, column) = request.input;
        let mut edit = self.write_block(
            request.sheet,
            std::iter::once((
                row,
                column,
                WriteValue::Calculated(FormulaValue::Number(estimate.input)),
            )),
            &[],
            &[],
        )?;
        let current = number_at(
            self,
            CellReferenceIndex {
                sheet: request.sheet,
                row: request.formula.0,
                column: request.formula.1,
            },
        )
        .ok()
        .flatten();
        if !current.is_some_and(|value| meets_goal(value, estimate.output)) {
            edit.swap(self);
            return Err("A fórmula mudou desde a prévia. Calcule a meta novamente.".into());
        }
        Ok((edit, GridRange::between(request.input, request.input)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};
    use ironcalc::base::{Function, language::get_language, locale::get_locale};

    fn formula(book: &Book, function: Function, args: &[&str]) -> String {
        let language = get_language(&book.get_language()).unwrap();
        let locale = get_locale(&book.get_locale()).unwrap();
        let separator = if locale.numbers.symbols.decimal == "." {
            ","
        } else {
            ";"
        };
        format!(
            "={}({})",
            function.to_localized_name(language),
            args.join(separator)
        )
    }

    fn request(target: f64) -> GoalSeekRequest {
        GoalSeekRequest {
            sheet: 0,
            formula: (1, 3),
            input: (1, 1),
            target,
        }
    }

    #[test]
    fn preview_leaves_the_workbook_untouched_and_apply_is_undoable_and_persisted() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "25%\t=A1*2\t=B1+1").unwrap();
        let format = book.get_style_for_cell(0, 1, 1).unwrap().num_fmt;
        let plan = book.plan_goal_seek(request(3.)).unwrap();
        assert_eq!(plan.initial_result, Some(1.5));
        let estimate = plan.estimate.unwrap();
        assert!(estimate.reached);
        assert!((estimate.input - 1.).abs() < 1e-9);
        assert_eq!(
            book.get_cell_value_by_index(0, 1, 1).unwrap(),
            CellValue::Number(0.25)
        );
        let (mut edit, area) = book.apply_goal_seek(plan).unwrap();
        assert_eq!(area, GridRange::between((1, 1), (1, 1)));
        assert_eq!(book.get_style_for_cell(0, 1, 1).unwrap().num_fmt, format);
        let value = |book: &Book| {
            number_at(
                book,
                CellReferenceIndex {
                    sheet: 0,
                    row: 1,
                    column: 3,
                },
            )
            .unwrap()
            .unwrap()
        };
        assert!(meets_goal(value(&book), 3.));
        edit.swap(&mut book);
        assert_eq!(value(&book), 1.5);
        edit.swap(&mut book);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("meta.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert!(meets_goal(value(&reopened), 3.));
        assert_eq!(
            reopened.get_localized_cell_content(0, 1, 3).unwrap(),
            "=B1+1"
        );
    }

    #[test]
    fn finds_a_nonlinear_solution_from_zero_and_recovers_from_an_invalid_start() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "0\t\t=A1*A1").unwrap();
        let estimate = book.plan_goal_seek(request(81.)).unwrap().estimate.unwrap();
        assert!(estimate.reached);
        assert!((estimate.input.abs() - 9.).abs() < 1e-7);
        book.paste_text(0, (1, 1), "-6\t\t=LN(A1)").unwrap();
        let plan = book.plan_goal_seek(request(2.)).unwrap();
        assert_eq!(plan.initial_result, None);
        let estimate = plan.estimate.unwrap();
        assert!(estimate.reached);
        assert!((estimate.input - 2f64.exp()).abs() < 1e-7);
    }

    #[test]
    fn computes_a_payment_from_an_empty_input_and_accepts_localized_targets() {
        assert_eq!(GoalSeekRequest::parse_target("1,5%").unwrap(), 0.015);
        assert!(GoalSeekRequest::parse_target("1e500").is_err());
        let mut book = blank();
        book.paste_text(0, (1, 2), "100000\n180").unwrap();
        let payment = formula(&book, Function::Pmt, &["B3/12", "B2", "B1"]);
        book.update_cell_with_formula(0, 4, 2, payment).unwrap();
        let request = GoalSeekRequest {
            sheet: 0,
            formula: (4, 2),
            input: (3, 2),
            target: -900.,
        };
        let plan = book.plan_goal_seek(request).unwrap();
        let estimate = plan.estimate.unwrap();
        assert!(estimate.reached, "{estimate:?}");
        assert!((0.06..0.08).contains(&estimate.input), "{estimate:?}");
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 2).unwrap(),
            CellValue::None
        );
        book.apply_goal_seek(plan).unwrap();
        assert!(meets_goal(
            number_at(
                &book,
                CellReferenceIndex {
                    sheet: 0,
                    row: 4,
                    column: 2
                }
            )
            .unwrap()
            .unwrap(),
            -900.,
        ));
    }

    #[test]
    fn distinguishes_an_approximation_no_change_and_invalid_input_cells() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "1").unwrap();
        let minimum = formula(&book, Function::Min, &["A1", "10"]);
        book.update_cell_with_formula(0, 1, 3, minimum).unwrap();
        let estimate = book.plan_goal_seek(request(20.)).unwrap().estimate.unwrap();
        assert_eq!(estimate.output, 10.);
        assert!(!estimate.reached);
        let already = book.plan_goal_seek(request(1.)).unwrap();
        assert!(already.already_reached && already.estimate.is_none());
        book.paste_text(0, (1, 3), "=6*7").unwrap();
        let independent = book.plan_goal_seek(request(100.)).unwrap();
        assert!(!independent.already_reached && independent.estimate.is_none());
        book.paste_text(0, (1, 1), "=8/2").unwrap();
        assert!(book.plan_goal_seek(request(100.)).is_err());
    }

    #[test]
    fn rolls_back_if_other_formula_inputs_change_after_the_preview() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "4\t2\t=A1*B1").unwrap();
        let plan = book.plan_goal_seek(request(20.)).unwrap();
        book.paste_text(0, (1, 2), "3").unwrap();
        assert!(book.apply_goal_seek(plan).is_err());
        assert_eq!(
            book.get_cell_value_by_index(0, 1, 1).unwrap(),
            CellValue::Number(4.)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 1, 3).unwrap(),
            CellValue::Number(12.)
        );
    }
}
