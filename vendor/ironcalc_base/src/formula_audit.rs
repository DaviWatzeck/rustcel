use crate::{
    calc_result::{CalcResult, Range},
    constants::{LAST_COLUMN, LAST_ROW},
    expressions::{parser::Node, types::CellReferenceIndex},
    model::{Model, ParsedDefinedName},
    types::Cell,
    DataTableDefinition, DataTableInput, Function,
};

impl Model<'_> {
    /// Reads the reference areas of a stored formula or spill cell without evaluating it.
    /// Returns false when a reference depends on calculation or unsupported syntax.
    pub fn formula_audit_references(
        &self,
        position: CellReferenceIndex,
        cell: &Cell,
        output: &mut Vec<Range>,
    ) -> bool {
        output.clear();
        if let Cell::SpillCell {
            a: (row, column), ..
        } = cell
        {
            let anchor = CellReferenceIndex {
                row: *row,
                column: *column,
                ..position
            };
            output.push(Range {
                left: anchor,
                right: anchor,
            });
            return true;
        }
        let Some(index) = cell.get_formula() else {
            return true;
        };
        let Some((node, _)) = self
            .parsed_formulas
            .get(position.sheet as usize)
            .and_then(|formulas| formulas.get(index as usize))
        else {
            return false;
        };
        if let Cell::ArrayFormula {
            r: (width, height), ..
        } = cell
        {
            if let Some(table) = DataTableDefinition::from_formula(node) {
                let CellReferenceIndex { row, column, sheet } = position;
                if row <= 1
                    || column <= 1
                    || *width < 1
                    || *height < 1
                    || *width > LAST_COLUMN - column + 1
                    || *height > LAST_ROW - row + 1
                {
                    return false;
                }
                // The upper and left edges supply both scenarios and the formulas to evaluate.
                output.push(area(
                    sheet,
                    row - 1,
                    column - 1,
                    row - 1,
                    column + width - 1,
                ));
                output.push(area(sheet, row, column - 1, row + height - 1, column - 1));
                return !matches!(table.row, DataTableInput::Deleted)
                    && !matches!(table.column, DataTableInput::Deleted);
            }
        }
        self.audit_node(node, position, output)
    }

    fn audit_node(
        &self,
        node: &Node,
        position: CellReferenceIndex,
        output: &mut Vec<Range>,
    ) -> bool {
        match node {
            Node::ReferenceKind { .. }
            | Node::RangeKind { .. }
            | Node::DefinedNameKind(_)
            | Node::StructuredReferenceKind { .. }
            | Node::TableNameKind(_) => {
                if let Some(range) = self.audit_range(node, position) {
                    output.push(range);
                }
                true
            }
            Node::SpillRangeOperator { .. } | Node::OpRangeKind { .. } => {
                if let Some(range) = self.audit_range(node, position) {
                    output.push(range);
                    return true;
                }
                // Preserve dependencies of the arguments even if the resulting address is unknown.
                match node {
                    Node::SpillRangeOperator { child } => {
                        self.audit_node(child, position, output);
                    }
                    Node::OpRangeKind { left, right } => {
                        self.audit_node(left, position, output);
                        self.audit_node(right, position, output);
                    }
                    _ => unreachable!(),
                }
                false
            }
            Node::OpConcatenateKind { left, right }
            | Node::OpSumKind { left, right, .. }
            | Node::OpProductKind { left, right, .. }
            | Node::OpPowerKind { left, right }
            | Node::CompareKind { left, right, .. } => {
                let left_complete = self.audit_node(left, position, output);
                self.audit_node(right, position, output) && left_complete
            }
            Node::UnaryKind { right, .. }
            | Node::ImplicitIntersection { child: right, .. }
            | Node::LambdaDefKind { body: right, .. } => self.audit_node(right, position, output),
            Node::FunctionKind { kind, args } => {
                let complete = self.audit_args(args, position, output);
                complete && !matches!(kind, Function::Offset | Function::Indirect)
            }
            Node::NamedFunctionKind { id, args, .. } => {
                // Arguments can be inspected, but resolving a named call needs bindings.
                let complete = self.audit_args(args, position, output);
                complete && id.is_some()
            }
            Node::LambdaCallKind { lambda, args } => {
                let args_complete = self.audit_args(args, position, output);
                self.audit_node(lambda, position, output) && args_complete
            }
            Node::ParseErrorKind { .. } => false,
            Node::NamedVariableKind { .. }
            | Node::ArrayKind(_)
            | Node::BooleanKind(_)
            | Node::NumberKind(_)
            | Node::StringKind(_)
            | Node::ErrorKind(_)
            | Node::WrongReferenceKind { .. }
            | Node::WrongRangeKind { .. }
            | Node::EmptyArgKind => true,
        }
    }

    fn audit_args(
        &self,
        args: &[Node],
        position: CellReferenceIndex,
        output: &mut Vec<Range>,
    ) -> bool {
        let mut complete = true;
        for arg in args {
            complete &= self.audit_node(arg, position, output);
        }
        complete
    }

    fn audit_range(&self, node: &Node, position: CellReferenceIndex) -> Option<Range> {
        let absolute = |offset: i32, fixed, base| if fixed { offset } else { offset + base };
        let range = match node {
            Node::ReferenceKind {
                sheet_index,
                absolute_row,
                absolute_column,
                row,
                column,
                ..
            } => {
                let row = absolute(*row, *absolute_row, position.row);
                let column = absolute(*column, *absolute_column, position.column);
                area(*sheet_index, row, column, row, column)
            }
            Node::RangeKind {
                sheet_index,
                absolute_row1,
                absolute_column1,
                row1,
                column1,
                absolute_row2,
                absolute_column2,
                row2,
                column2,
                ..
            } => area(
                *sheet_index,
                absolute(*row1, *absolute_row1, position.row),
                absolute(*column1, *absolute_column1, position.column),
                absolute(*row2, *absolute_row2, position.row),
                absolute(*column2, *absolute_column2, position.column),
            ),
            Node::DefinedNameKind((name, scope, _)) => {
                match self
                    .parsed_defined_names
                    .get(&(*scope, name.to_lowercase()))?
                {
                    ParsedDefinedName::CellReference(cell) => Range {
                        left: *cell,
                        right: *cell,
                    },
                    ParsedDefinedName::RangeReference(range) => range.clone(),
                    _ => return None,
                }
            }
            Node::TableNameKind(name) => {
                let CalcResult::Range { left, right } =
                    self.structured_range(name, None, None, position)
                else {
                    return None;
                };
                Range { left, right }
            }
            Node::StructuredReferenceKind {
                table_name,
                specifier,
                table_reference,
                ..
            } => {
                let CalcResult::Range { left, right } = self.structured_range(
                    table_name,
                    specifier.as_ref(),
                    table_reference.as_ref(),
                    position,
                ) else {
                    return None;
                };
                Range { left, right }
            }
            Node::OpRangeKind { left, right } => {
                let a = self.audit_range(left, position)?;
                let b = self.audit_range(right, position)?;
                if a.left != a.right || b.left != b.right || a.left.sheet != b.left.sheet {
                    return None;
                }
                Range {
                    left: a.left,
                    right: b.right,
                }
            }
            Node::SpillRangeOperator { child } => {
                let anchor = self.audit_range(child, position)?;
                if anchor.left != anchor.right {
                    return None;
                }
                let CellReferenceIndex { sheet, row, column } = anchor.left;
                let (width, height) = self
                    .workbook
                    .worksheet(sheet)
                    .ok()?
                    .get_cell_spill(row, column)
                    .ok()?;
                area(sheet, row, column, row + height - 1, column + width - 1)
            }
            _ => return None,
        };
        let valid = |cell: CellReferenceIndex| {
            (1..=LAST_ROW).contains(&cell.row)
                && (1..=LAST_COLUMN).contains(&cell.column)
                && (cell.sheet as usize) < self.workbook.worksheets.len()
        };
        (range.left.sheet == range.right.sheet && valid(range.left) && valid(range.right))
            .then_some(range)
    }
}

fn area(sheet: u32, top: i32, left: i32, bottom: i32, right: i32) -> Range {
    Range {
        left: CellReferenceIndex {
            sheet,
            row: top,
            column: left,
        },
        right: CellReferenceIndex {
            sheet,
            row: bottom,
            column: right,
        },
    }
}
