use crate::{
    calc_result::CalcResult,
    constants::{LAST_COLUMN, LAST_ROW},
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
        utils::number_to_column,
    },
    model::Model,
    types::Cell,
};

const MARKER: &str = "_RUSTCEL_DATATABLE";

/// The input mapped to an axis of an Excel what-if data table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataTableInput {
    /// This axis contains formulas rather than trial inputs.
    Unused,
    /// Worksheet row and column of the input cell.
    Cell(i32, i32),
    /// The formerly referenced input cell has been deleted.
    Deleted,
}

/// The input cells for a one- or two-variable Excel what-if data table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataTableDefinition {
    /// The input replaced by values from the top row of the table.
    pub row: DataTableInput,
    /// The input replaced by values from the left column of the table.
    pub column: DataTableInput,
}

impl DataTableInput {
    fn write(self) -> String {
        match self {
            Self::Unused => "0".into(),
            Self::Deleted => "#REF!".into(),
            Self::Cell(row, column) => format!(
                "${}${row}",
                number_to_column(column).expect("valid input column")
            ),
        }
    }

    fn parse(node: &Node) -> Option<Self> {
        match node {
            Node::NumberKind(value) if *value == 0. => Some(Self::Unused),
            Node::ErrorKind(Error::REF) | Node::WrongReferenceKind { .. } => Some(Self::Deleted),
            Node::ReferenceKind {
                sheet_name: None,
                row,
                column,
                absolute_row: true,
                absolute_column: true,
                ..
            } if (1..=LAST_ROW).contains(row) && (1..=LAST_COLUMN).contains(column) => {
                Some(Self::Cell(*row, *column))
            }
            _ => None,
        }
    }
}

impl DataTableDefinition {
    /// Builds the internal array formula. The XLSX exporter converts it to a native table formula.
    pub fn formula(self, separator: char) -> String {
        format!(
            "={MARKER}({}{separator}{})",
            self.row.write(),
            self.column.write()
        )
    }

    /// Reads the data table inputs from a parsed internal array formula.
    pub fn from_formula(node: &Node) -> Option<Self> {
        let Node::NamedFunctionKind { name, args, .. } = node else {
            return None;
        };
        if !name.eq_ignore_ascii_case(MARKER) {
            return None;
        }
        let [row, column] = args.as_slice() else {
            return None;
        };
        let definition = Self {
            row: DataTableInput::parse(row)?,
            column: DataTableInput::parse(column)?,
        };
        (definition.row != DataTableInput::Unused || definition.column != DataTableInput::Unused)
            .then_some(definition)
    }
}

fn scalar(node: CalcResult) -> ArrayNode {
    match node {
        CalcResult::Number(value) => ArrayNode::Number(value),
        CalcResult::String(value) => ArrayNode::String(value),
        CalcResult::Boolean(value) => ArrayNode::Boolean(value),
        CalcResult::Error { error, .. } => ArrayNode::Error(error),
        CalcResult::EmptyCell | CalcResult::EmptyArg => ArrayNode::Empty,
        _ => ArrayNode::Error(Error::VALUE),
    }
}

fn override_input(
    model: &mut Model<'_>,
    sheet: u32,
    input: DataTableInput,
    value: &ArrayNode,
) -> Result<(), String> {
    let DataTableInput::Cell(row, column) = input else {
        return Ok(());
    };
    match value {
        ArrayNode::Number(value) => model.update_cell_with_number(sheet, row, column, *value),
        ArrayNode::String(value) => model.update_cell_with_text(sheet, row, column, value),
        ArrayNode::Boolean(value) => model.update_cell_with_bool(sheet, row, column, *value),
        ArrayNode::Empty | ArrayNode::Error(_) => {
            let s = model.get_cell_style_index(sheet, row, column)?;
            let cell = if let ArrayNode::Error(error) = value {
                Cell::ErrorCell {
                    ei: error.clone(),
                    s,
                }
            } else {
                Cell::EmptyCell { s }
            };
            model
                .workbook
                .worksheet_mut(sheet)?
                .update_cell(row, column, cell)
        }
    }
}

impl Model<'_> {
    pub(crate) fn compute_data_table(
        &mut self,
        anchor: CellReferenceIndex,
        (width, height): (i32, i32),
        definition: DataTableDefinition,
    ) -> CalcResult {
        let result = self.data_table_values(anchor, (width, height), definition);
        match result {
            Ok(values) => CalcResult::Array(values),
            Err(error) => CalcResult::new_error(error, anchor, "Invalid what-if data table".into()),
        }
    }

    fn data_table_values(
        &self,
        anchor: CellReferenceIndex,
        (width, height): (i32, i32),
        definition: DataTableDefinition,
    ) -> Result<Vec<Vec<ArrayNode>>, Error> {
        let CellReferenceIndex { sheet, row, column } = anchor;
        if self.evaluation.data_table_ancestors.contains(&anchor) {
            return Err(Error::CIRC);
        }
        if self.evaluation.data_table_ancestors.len() >= self.evaluation.max_depth {
            return Err(Error::NUM);
        }
        if row <= 1
            || column <= 1
            || width <= 0
            || height <= 0
            || row + height - 1 > LAST_ROW
            || column + width - 1 > LAST_COLUMN
        {
            return Err(Error::REF);
        }
        let varies_rows = definition.row != DataTableInput::Unused;
        let varies_columns = definition.column != DataTableInput::Unused;
        let at = |row, column| CellReferenceIndex { sheet, row, column };
        let roots: Vec<_> = match (varies_rows, varies_columns) {
            (true, true) => vec![at(row - 1, column - 1)],
            (true, false) => (row..row + height).map(|r| at(r, column - 1)).collect(),
            (false, true) => (column..column + width).map(|c| at(row - 1, c)).collect(),
            (false, false) => return Err(Error::REF),
        };
        for input in [definition.row, definition.column] {
            match input {
                DataTableInput::Deleted => return Err(Error::REF),
                DataTableInput::Unused => {}
                DataTableInput::Cell(r, c) => {
                    if ((row..row + height).contains(&r) && (column..column + width).contains(&c))
                        || roots.contains(&at(r, c))
                    {
                        return Err(Error::REF);
                    }
                }
            }
        }
        if varies_rows && definition.row == definition.column {
            return Err(Error::REF);
        }
        let row_headers: Vec<_> = if varies_rows {
            (column..column + width).map(|c| at(row - 1, c)).collect()
        } else {
            Vec::new()
        };
        let column_headers: Vec<_> = if varies_columns {
            (row..row + height).map(|r| at(r, column - 1)).collect()
        } else {
            Vec::new()
        };
        let language = self.get_language();
        let mut working = Model::from_workbook_impl(self.workbook.clone(), &language, false)
            .map_err(|_| Error::VALUE)?;
        working
            .worksheet_filters
            .clone_from(&self.worksheet_filters);
        working
            .evaluation
            .data_table_ancestors
            .clone_from(&self.evaluation.data_table_ancestors);
        working.evaluation.data_table_ancestors.push(anchor);
        working.prepare_data_table_trials();
        let headers: Vec<_> = row_headers.iter().chain(&column_headers).copied().collect();
        working.evaluate_data_table_roots(&headers);
        let trials = |headers: &[CellReferenceIndex]| {
            if headers.is_empty() {
                vec![ArrayNode::Empty]
            } else {
                headers
                    .iter()
                    .map(|&position| scalar(working.stored_value(position)))
                    .collect()
            }
        };
        let horizontal = trials(&row_headers);
        let vertical = trials(&column_headers);
        let mut output = vec![vec![ArrayNode::Empty; width as usize]; height as usize];
        for (trial_row, down) in vertical.iter().enumerate() {
            override_input(&mut working, sheet, definition.column, down).map_err(|_| Error::REF)?;
            for (trial_column, across) in horizontal.iter().enumerate() {
                override_input(&mut working, sheet, definition.row, across)
                    .map_err(|_| Error::REF)?;
                working.evaluate_data_table_roots(&roots);
                for (index, &result) in roots.iter().enumerate() {
                    let r = if varies_columns { trial_row } else { index };
                    let c = if varies_rows { trial_column } else { index };
                    output[r][c] = scalar(working.stored_value(result));
                }
            }
        }
        Ok(output)
    }
}
