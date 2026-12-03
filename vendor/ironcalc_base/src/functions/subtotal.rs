use std::sync::Arc;

use crate::{
    calc_result::CalcResult,
    expressions::{
        parser::{parse_range, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    functions::Function,
    model::Model,
};

/// Both modes skip filtered rows. The 101–111 variants also skip manually
/// hidden rows. While worksheet row records share one hidden flag, active
/// filter spans identify the rows treated as filtered.
///
#[derive(PartialEq)]
enum SubTotalMode {
    Full,
    SkipHidden,
}

impl<'a> Model<'a> {
    fn subtotal_hidden_rows(
        &mut self,
        left: CellReferenceIndex,
        last_row: i32,
        mode: &SubTotalMode,
    ) -> Result<Option<Arc<Vec<bool>>>, String> {
        let worksheet = self.workbook.worksheet(left.sheet)?;
        if worksheet.rows.is_empty()
            && (*mode == SubTotalMode::Full || worksheet.outline.rows.hidden_spans().is_empty())
        {
            return Ok(None);
        }
        let filtered_spans: Vec<_> = if *mode == SubTotalMode::Full {
            self.workbook
                .tables
                .values()
                .filter(|table| table.has_filters && table.sheet_name == worksheet.name)
                .filter_map(|table| parse_range(&table.reference).ok())
                .filter_map(|(first, top, last, bottom)| {
                    (first..=last)
                        .contains(&left.column)
                        .then_some(top..=bottom)
                })
                .collect()
        } else {
            Vec::new()
        };
        let sheet_filter = self.worksheet_filters.get(&left.sheet);
        if *mode == SubTotalMode::Full && sheet_filter.is_none() && filtered_spans.is_empty() {
            return Ok(None);
        }
        // Ranges whose visibility depends on a filtered table's columns do
        // not share a mask with the same row interval in other columns.
        const MAX_CACHED_RANGES: usize = 16;
        let key = (
            left.sheet,
            left.row,
            last_row,
            *mode == SubTotalMode::SkipHidden,
        );
        let reusable = self.is_cached_scalar_pass() && filtered_spans.is_empty();
        if reusable {
            if let Some(hidden) = self.evaluation.subtotal_visibility.get(&key) {
                return Ok(Some(Arc::clone(hidden)));
            }
        }
        let mut hidden = vec![false; (last_row - left.row + 1).max(0) as usize];
        for row in &worksheet.rows {
            if row.hidden
                && (left.row..=last_row).contains(&row.r)
                && (*mode == SubTotalMode::SkipHidden
                    || sheet_filter.is_some_and(|&(top, bottom)| (top..=bottom).contains(&row.r))
                    || filtered_spans.iter().any(|span| span.contains(&row.r)))
            {
                hidden[(row.r - left.row) as usize] = true;
            }
        }
        if *mode == SubTotalMode::SkipHidden {
            worksheet.outline.rows.mark_hidden(left.row, &mut hidden);
        }
        let hidden = Arc::new(hidden);
        if reusable && self.evaluation.subtotal_visibility.len() < MAX_CACHED_RANGES {
            self.evaluation
                .subtotal_visibility
                .insert(key, Arc::clone(&hidden));
        }
        Ok(Some(hidden))
    }

    fn visit_subtotal_range(
        &mut self,
        left: CellReferenceIndex,
        right: CellReferenceIndex,
        cell: CellReferenceIndex,
        mode: &SubTotalMode,
        mut visit: impl FnMut(CalcResult) -> Result<(), CalcResult>,
    ) -> Result<(), CalcResult> {
        if left.sheet != right.sheet {
            return Err(CalcResult::new_error(
                Error::VALUE,
                cell,
                "Ranges are in different sheets".to_string(),
            ));
        }
        let (last_row, last_column) = self
            .clip_to_used_area(left.sheet, left.row, left.column, right.row, right.column)
            .map_err(|message| CalcResult::new_error(Error::ERROR, cell, message))?;
        let hidden = self
            .subtotal_hidden_rows(left, last_row, mode)
            .map_err(|message| CalcResult::new_error(Error::ERROR, cell, message))?;
        for row in left.row..=last_row {
            if hidden
                .as_ref()
                .is_some_and(|hidden| hidden[(row - left.row) as usize])
            {
                continue;
            }
            for column in left.column..=last_column {
                if let Some(value) = self.read_subtotal_cell(CellReferenceIndex {
                    sheet: left.sheet,
                    row,
                    column,
                }) {
                    visit(value)?;
                }
            }
        }
        Ok(())
    }

    fn visit_subtotal_numbers(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
        mut visit: impl FnMut(f64),
    ) -> Result<(), CalcResult> {
        for arg in args {
            match arg {
                Node::FunctionKind {
                    kind: Function::Subtotal,
                    args: _,
                } => {
                    // skip
                }
                _ => {
                    match self.evaluate_node_with_reference(arg, cell) {
                        CalcResult::String(_) | CalcResult::Boolean(_) => {
                            // Skip
                        }
                        CalcResult::Number(f) => visit(f),
                        error @ CalcResult::Error { .. } => {
                            return Err(error);
                        }
                        CalcResult::Range { left, right } => {
                            self.visit_subtotal_range(left, right, cell, &mode, |value| {
                                match value {
                                    CalcResult::Number(value) => visit(value),
                                    error @ CalcResult::Error { .. } => return Err(error),
                                    _ => {}
                                }
                                Ok(())
                            })?;
                        }
                        CalcResult::EmptyCell | CalcResult::EmptyArg => visit(0.0),
                        CalcResult::Array(_) | CalcResult::Lambda(_) => {
                            return Err(CalcResult::Error {
                                error: Error::NIMPL,
                                origin: cell,
                                message: "Arrays not supported yet".to_string(),
                            })
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn subtotal_get_values(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> Result<Vec<f64>, CalcResult> {
        let mut values = Vec::new();
        self.visit_subtotal_numbers(args, cell, mode, |value| values.push(value))?;
        Ok(values)
    }

    pub(crate) fn fn_subtotal(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() < 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let value = match self.get_number(&args[0], cell) {
            Ok(f) => f.trunc() as i32,
            Err(s) => return s,
        };
        match value {
            1 => self.subtotal_average(&args[1..], cell, SubTotalMode::Full),
            2 => self.subtotal_count(&args[1..], cell, SubTotalMode::Full),
            3 => self.subtotal_counta(&args[1..], cell, SubTotalMode::Full),
            4 => self.subtotal_max(&args[1..], cell, SubTotalMode::Full),
            5 => self.subtotal_min(&args[1..], cell, SubTotalMode::Full),
            6 => self.subtotal_product(&args[1..], cell, SubTotalMode::Full),
            7 => self.subtotal_stdevs(&args[1..], cell, SubTotalMode::Full),
            8 => self.subtotal_stdevp(&args[1..], cell, SubTotalMode::Full),
            9 => self.subtotal_sum(&args[1..], cell, SubTotalMode::Full),
            10 => self.subtotal_vars(&args[1..], cell, SubTotalMode::Full),
            11 => self.subtotal_varp(&args[1..], cell, SubTotalMode::Full),
            101 => self.subtotal_average(&args[1..], cell, SubTotalMode::SkipHidden),
            102 => self.subtotal_count(&args[1..], cell, SubTotalMode::SkipHidden),
            103 => self.subtotal_counta(&args[1..], cell, SubTotalMode::SkipHidden),
            104 => self.subtotal_max(&args[1..], cell, SubTotalMode::SkipHidden),
            105 => self.subtotal_min(&args[1..], cell, SubTotalMode::SkipHidden),
            106 => self.subtotal_product(&args[1..], cell, SubTotalMode::SkipHidden),
            107 => self.subtotal_stdevs(&args[1..], cell, SubTotalMode::SkipHidden),
            108 => self.subtotal_stdevp(&args[1..], cell, SubTotalMode::SkipHidden),
            109 => self.subtotal_sum(&args[1..], cell, SubTotalMode::SkipHidden),
            110 => self.subtotal_vars(&args[1..], cell, SubTotalMode::SkipHidden),
            111 => self.subtotal_varp(&args[1..], cell, SubTotalMode::SkipHidden),
            _ => CalcResult::new_error(
                Error::VALUE,
                cell,
                format!("Invalid value for SUBTOTAL: {value}"),
            ),
        }
    }

    fn subtotal_vars(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 0.0;
        let l = values.len();
        for value in &values {
            result += value;
        }
        if l < 2 {
            return CalcResult::Error {
                error: Error::DIV,
                origin: cell,
                message: "Division by 0!".to_string(),
            };
        }
        // average
        let average = result / (l as f64);
        let mut result = 0.0;
        for value in &values {
            result += (value - average).powi(2) / (l as f64 - 1.0)
        }

        CalcResult::Number(result)
    }

    fn subtotal_varp(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 0.0;
        let l = values.len();
        for value in &values {
            result += value;
        }
        if l == 0 {
            return CalcResult::Error {
                error: Error::DIV,
                origin: cell,
                message: "Division by 0!".to_string(),
            };
        }
        // average
        let average = result / (l as f64);
        let mut result = 0.0;
        for value in &values {
            result += (value - average).powi(2) / (l as f64)
        }
        CalcResult::Number(result)
    }

    fn subtotal_stdevs(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 0.0;
        let l = values.len();
        for value in &values {
            result += value;
        }
        if l < 2 {
            return CalcResult::Error {
                error: Error::DIV,
                origin: cell,
                message: "Division by 0!".to_string(),
            };
        }
        // average
        let average = result / (l as f64);
        let mut result = 0.0;
        for value in &values {
            result += (value - average).powi(2) / (l as f64 - 1.0)
        }

        CalcResult::Number(result.sqrt())
    }

    fn subtotal_stdevp(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 0.0;
        let l = values.len();
        for value in &values {
            result += value;
        }
        if l == 0 {
            return CalcResult::Error {
                error: Error::DIV,
                origin: cell,
                message: "Division by 0!".to_string(),
            };
        }
        // average
        let average = result / (l as f64);
        let mut result = 0.0;
        for value in &values {
            result += (value - average).powi(2) / (l as f64)
        }
        CalcResult::Number(result.sqrt())
    }

    fn subtotal_counta(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let mut counta = 0;
        for arg in args {
            match arg {
                Node::FunctionKind {
                    kind: Function::Subtotal,
                    args: _,
                } => {
                    // skip
                }
                _ => {
                    match self.evaluate_node_with_reference(arg, cell) {
                        CalcResult::EmptyCell | CalcResult::EmptyArg => {
                            // skip
                        }
                        CalcResult::Range { left, right } => {
                            let result =
                                self.visit_subtotal_range(left, right, cell, &mode, |value| {
                                    if !matches!(
                                        value,
                                        CalcResult::EmptyCell | CalcResult::EmptyArg
                                    ) {
                                        counta += 1;
                                    }
                                    Ok(())
                                });
                            if let Err(error) = result {
                                return error;
                            }
                        }
                        CalcResult::String(_)
                        | CalcResult::Number(_)
                        | CalcResult::Boolean(_)
                        | CalcResult::Error { .. } => counta += 1,
                        CalcResult::Array(_) | CalcResult::Lambda(_) => {
                            return CalcResult::Error {
                                error: Error::NIMPL,
                                origin: cell,
                                message: "Arrays not supported yet".to_string(),
                            }
                        }
                    }
                }
            }
        }
        CalcResult::Number(counta as f64)
    }

    fn subtotal_count(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let mut count = 0;
        for arg in args {
            match arg {
                Node::FunctionKind {
                    kind: Function::Subtotal,
                    args: _,
                } => {
                    // skip
                }
                _ => {
                    match self.evaluate_node_with_reference(arg, cell) {
                        CalcResult::Range { left, right } => {
                            let result =
                                self.visit_subtotal_range(left, right, cell, &mode, |value| {
                                    if matches!(value, CalcResult::Number(_)) {
                                        count += 1;
                                    }
                                    Ok(())
                                });
                            if let Err(error) = result {
                                return error;
                            }
                        }
                        // This hasn't been tested
                        CalcResult::Number(_) => count += 1,
                        _ => {}
                    }
                }
            }
        }
        CalcResult::Number(count as f64)
    }

    fn subtotal_average(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 0.0;
        let l = values.len();
        for value in values {
            result += value;
        }
        if l == 0 {
            return CalcResult::Error {
                error: Error::DIV,
                origin: cell,
                message: "Division by 0!".to_string(),
            };
        }
        CalcResult::Number(result / (l as f64))
    }

    fn subtotal_sum(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let mut result = 0.0;
        match self.visit_subtotal_numbers(args, cell, mode, |value| result += value) {
            Ok(()) => CalcResult::Number(result),
            Err(error) => error,
        }
    }

    fn subtotal_product(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = 1.0;
        for value in values {
            result *= value;
        }
        CalcResult::Number(result)
    }

    fn subtotal_max(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = f64::NAN;
        for value in values {
            result = value.max(result);
        }
        if result.is_nan() {
            return CalcResult::Number(0.0);
        }
        CalcResult::Number(result)
    }

    fn subtotal_min(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        let values = match self.subtotal_get_values(args, cell, mode) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let mut result = f64::NAN;
        for value in values {
            result = value.min(result);
        }
        if result.is_nan() {
            return CalcResult::Number(0.0);
        }
        CalcResult::Number(result)
    }
}
