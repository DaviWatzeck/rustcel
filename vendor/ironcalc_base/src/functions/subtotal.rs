use std::sync::Arc;

use crate::{
    calc_result::CalcResult,
    constants::{LAST_COLUMN, LAST_ROW},
    expressions::{
        parser::{parse_range, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    functions::Function,
    model::Model,
    sheet_data::ProjectedNumber,
    types::Cell,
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

/// A normal, bounded one-column reference. The general evaluator handles
/// whole-column references, names, operators and dynamic ranges.
fn bounded_column(node: &Node, origin: CellReferenceIndex) -> Option<(CellReferenceIndex, i32)> {
    let Node::RangeKind {
        sheet_index,
        row1,
        row2,
        column1,
        column2,
        absolute_row1,
        absolute_row2,
        absolute_column1,
        absolute_column2,
        ..
    } = node
    else {
        return None;
    };
    let resolve = |index: i32, absolute: bool, anchor: i32| {
        if absolute {
            Some(index)
        } else {
            anchor.checked_add(index)
        }
    };
    let row = resolve(*row1, *absolute_row1, origin.row)?;
    let last_row = resolve(*row2, *absolute_row2, origin.row)?;
    let column = resolve(*column1, *absolute_column1, origin.column)?;
    let right_column = resolve(*column2, *absolute_column2, origin.column)?;
    if !(1..=LAST_COLUMN).contains(&column)
        || column != right_column
        || !(1..=LAST_ROW).contains(&row)
        || !(row..=LAST_ROW).contains(&last_row)
        || (row == 1 && last_row == LAST_ROW)
    {
        return None;
    }
    Some((
        CellReferenceIndex {
            sheet: *sheet_index,
            row,
            column,
        },
        last_row,
    ))
}

impl<'a> Model<'a> {
    /// Warm only bounded columns used by large static SUBTOTAL formulas.
    /// The worksheet chunks own the projections, so structural and cell
    /// edits automatically discard projections that they invalidate.
    pub(crate) fn prepare_subtotal_numeric_columns(&self) {
        const BUDGET: usize = 128 * 1024 * 1024;
        const MAX_COLUMNS: usize = 16;
        let worksheets = &self.workbook.worksheets;
        let mut requested = vec![Vec::new(); worksheets.len()];
        for (index, (sheet, templates)) in worksheets.iter().zip(&self.parsed_formulas).enumerate()
        {
            let eligible: Vec<_> = templates
                .iter()
                .map(|(node, _)| {
                    let Node::FunctionKind {
                        kind: Function::Subtotal,
                        args,
                    } = node.as_ref()
                    else {
                        return None;
                    };
                    let [Node::NumberKind(9.0 | 109.0), range] = args.as_slice() else {
                        return None;
                    };
                    Some(range)
                })
                .collect();
            if !eligible.iter().any(Option::is_some) {
                continue;
            }
            for (base, spans) in sheet.sheet_data.scalar_formula_spans() {
                let Some(spans) = spans else { continue };
                for &span in spans {
                    let Some(Some(range)) = eligible.get(span.template) else {
                        continue;
                    };
                    let (row, _) = span.rows(base);
                    let origin = CellReferenceIndex {
                        sheet: index as u32,
                        row,
                        column: span.column,
                    };
                    if let Some((left, bottom)) = bounded_column(range, origin) {
                        if bottom - left.row >= 4096 {
                            if let Some(columns) = requested.get_mut(left.sheet as usize) {
                                if columns.len() < MAX_COLUMNS && !columns.contains(&left.column) {
                                    columns.push(left.column);
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut remaining = BUDGET;
        let mut tasks = Vec::new();
        for ((sheet, columns), templates) in
            worksheets.iter().zip(requested).zip(&self.parsed_formulas)
        {
            if columns.is_empty() {
                continue;
            }
            let cost = sheet.sheet_data.numeric_projection_bytes(columns.len());
            if cost > remaining {
                continue;
            }
            remaining -= cost;
            let nested = templates
                .iter()
                .map(|(node, _)| {
                    matches!(
                        node.as_ref(),
                        Node::FunctionKind {
                            kind: Function::Subtotal,
                            ..
                        }
                    )
                })
                .collect::<Vec<_>>();
            tasks.push((&sheet.sheet_data, columns, nested));
        }
        let prepare = |tasks: &[(&crate::types::SheetData, Vec<i32>, Vec<bool>)]| {
            for (data, columns, nested) in tasks {
                data.prepare_numeric_columns(columns, nested);
            }
        };
        if tasks.len() > 1 && std::thread::available_parallelism().map_or(1, |n| n.get()) > 1 {
            std::thread::scope(|scope| {
                let (first, second) = tasks.split_at(tasks.len().div_ceil(2));
                scope.spawn(|| prepare(first));
                prepare(second);
            });
        } else {
            prepare(&tasks);
        }
    }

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

    /// Adjacent SUBTOTAL formulas often sum the same visible rows in
    /// different columns. Visit those rows once, preserving the summation
    /// order and first error in each column.
    fn cached_subtotal_sum(
        &mut self,
        left: CellReferenceIndex,
        last_row: i32,
        mode: &SubTotalMode,
    ) -> Option<CalcResult> {
        if self.evaluation.restart.is_some() || self.evaluation.unwinding {
            return None;
        }
        if last_row - left.row < 4096 {
            return None;
        }
        let skip_hidden = *mode == SubTotalMode::SkipHidden;
        let key = |column| (left.sheet, left.row, last_row, column, skip_hidden);
        if let Some(value) = self.evaluation.subtotal_sums.get(&key(left.column)) {
            return Some(value.clone());
        }
        let subset = self.evaluation.subset.as_ref()?;
        let target = self.workbook.worksheet(left.sheet).ok()?;
        // Filtered Excel tables can give different columns different
        // visibility for the same range. They keep the general path.
        if !skip_hidden
            && self
                .workbook
                .tables
                .values()
                .any(|table| table.has_filters && table.sheet_name == target.name)
        {
            return None;
        }
        let mut columns = vec![left.column];
        for &(sheet, row, column) in subset {
            let origin = CellReferenceIndex { sheet, row, column };
            let Some(formula) = self.fetch_cell(origin).and_then(|cell| cell.get_formula()) else {
                continue;
            };
            let Some((node, _)) = self
                .parsed_formulas
                .get(sheet as usize)
                .and_then(|formulas| formulas.get(formula as usize))
            else {
                continue;
            };
            let Node::FunctionKind {
                kind: Function::Subtotal,
                args,
            } = node.as_ref()
            else {
                continue;
            };
            let [Node::NumberKind(code), input] = args.as_slice() else {
                continue;
            };
            if *code != if skip_hidden { 109. } else { 9. } {
                continue;
            }
            if let Some((candidate, bottom)) = bounded_column(input, origin) {
                if candidate.sheet == left.sheet && candidate.row == left.row && bottom == last_row
                {
                    columns.push(candidate.column);
                }
            }
        }
        columns.sort_unstable();
        columns.dedup();
        columns.retain(|column| {
            !subset.iter().any(|&(sheet, row, col)| {
                sheet == left.sheet && col == *column && (left.row..=last_row).contains(&row)
            })
        });
        if !columns.contains(&left.column) {
            return None;
        }
        if (*columns.last()? - columns[0] + 1) as usize > columns.len() * 4 {
            columns.retain(|&column| column == left.column);
        }
        let hidden = self.subtotal_hidden_rows(left, last_row, mode).ok()?;
        // Use contiguous values for imported columns when available. A cell
        // outside a projected block or with an error uses the normal read.
        let worksheet = self.workbook.worksheet(left.sheet).ok()?;
        let packed = columns
            .iter()
            .map(|&column| worksheet.sheet_data.numeric_column(column))
            .collect::<Option<Vec<_>>>();
        if let Some(packed) = packed {
            let mut complete = Vec::with_capacity(columns.len());
            for (&column, packed) in columns.iter().zip(&packed) {
                let mut total = Ok(0.0);
                for row in left.row..=last_row {
                    if hidden
                        .as_ref()
                        .is_some_and(|mask| mask[(row - left.row) as usize])
                    {
                        continue;
                    }
                    match packed.get(row) {
                        ProjectedNumber::Value(v) => {
                            if let Ok(sum) = &mut total {
                                *sum += v;
                            }
                        }
                        ProjectedNumber::NestedSubtotal(_) | ProjectedNumber::Ignored => {}
                        ProjectedNumber::Lookup => {
                            let position = CellReferenceIndex {
                                sheet: left.sheet,
                                row,
                                column,
                            };
                            if let Some(value) = worksheet.sheet_data.cell(row, column) {
                                if matches!(
                                    *value,
                                    Cell::ArrayFormula { .. } | Cell::SpillCell { .. }
                                ) {
                                    return None;
                                }
                                if let Some(f) = value.get_formula() {
                                    let (node, _) = self
                                        .parsed_formulas
                                        .get(left.sheet as usize)?
                                        .get(f as usize)?;
                                    if matches!(
                                        node.as_ref(),
                                        Node::FunctionKind {
                                            kind: Function::Subtotal,
                                            ..
                                        }
                                    ) {
                                        continue;
                                    }
                                }
                                match self.stored_aggregate_number(&value, position) {
                                    Ok(Some(v)) => {
                                        if let Ok(sum) = &mut total {
                                            *sum += v;
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(err) => {
                                        total = Err(err);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                complete.push((
                    key(column),
                    total.map_or_else(|error| error, CalcResult::Number),
                ));
            }
            self.evaluation.subtotal_sums.extend(complete);
            return self
                .evaluation
                .subtotal_sums
                .get(&key(left.column))
                .cloned();
        }

        let left_column = columns[0];
        let right_column = *columns.last()?;
        let mut sums = vec![None; (right_column - left_column + 1) as usize];
        for column in columns {
            sums[(column - left_column) as usize] = Some(Ok(0.0));
        }
        let templates = self.parsed_formulas.get(left.sheet as usize)?;
        let nested: Vec<_> = templates
            .iter()
            .map(|(node, _)| {
                matches!(
                    node.as_ref(),
                    Node::FunctionKind {
                        kind: Function::Subtotal,
                        ..
                    }
                )
            })
            .collect();
        for (row, column, cell) in worksheet.sheet_data.cells_in_rectangle_where(
            left.row,
            left_column,
            last_row,
            right_column,
            |row| {
                !hidden
                    .as_ref()
                    .is_some_and(|mask| mask[(row - left.row) as usize])
            },
        ) {
            let Some(sum @ Ok(_)) = &mut sums[(column - left_column) as usize] else {
                continue;
            };
            if matches!(
                cell.as_ref(),
                Cell::ArrayFormula { .. } | Cell::SpillCell { .. }
            ) {
                return None;
            }
            if let Some(template) = cell.get_formula() {
                if *nested.get(template as usize)? {
                    continue;
                }
            }
            let position = CellReferenceIndex {
                sheet: left.sheet,
                row,
                column,
            };
            match self.stored_aggregate_number(&cell, position) {
                Ok(Some(v)) => {
                    if let Ok(total) = sum {
                        *total += v;
                    }
                }
                Ok(None) => {}
                Err(error) => *sum = Err(error),
            }
        }
        for (offset, sum) in sums.into_iter().enumerate() {
            if let Some(result) = sum {
                self.evaluation.subtotal_sums.insert(
                    key(left_column + offset as i32),
                    result.map_or_else(|error| error, CalcResult::Number),
                );
            }
        }
        self.evaluation
            .subtotal_sums
            .get(&key(left.column))
            .cloned()
    }

    fn subtotal_sum(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        mode: SubTotalMode,
    ) -> CalcResult {
        if let [range] = args {
            if let Some((left, last_row)) = bounded_column(range, cell) {
                if let Some(result) = self.cached_subtotal_sum(left, last_row, &mode) {
                    return result;
                }
            }
        }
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
