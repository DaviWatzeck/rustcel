use super::{Book, DeletedRows, GridTransform, LAST_ROW, Result, rewrite};
use crate::{book::GridRange, xlsx_filter::coordinate};
use ironcalc::base::{
    cf_types::{CfRule, Cfvo, ConditionalFormatting},
    expressions::{
        parser::{
            Node, new_parser_english,
            stringify::{to_excel_string, to_rc_format},
        },
        types::CellReferenceRC,
        utils::number_to_column,
    },
};
use std::collections::HashMap;

pub(super) struct ConditionalEdit {
    pub sheet: u32,
    pub original: Vec<ConditionalFormatting>,
    pub updated: Vec<ConditionalFormatting>,
}

#[derive(Clone, Copy)]
struct Reference {
    sheet: u32,
    column: i32,
    absolute_column: bool,
    row_offset: Option<i32>,
}

fn references(node: &Node, list: &mut Vec<Reference>) {
    match node {
        Node::ReferenceKind {
            sheet_index,
            row,
            column,
            absolute_row,
            absolute_column,
            ..
        } => {
            list.push(Reference {
                sheet: *sheet_index,
                column: *column,
                absolute_column: *absolute_column,
                row_offset: (!absolute_row).then_some(*row),
            });
        }
        Node::RangeKind {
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
        } => {
            for (row, column, absolute_row, absolute_column) in [
                (*row1, *column1, *absolute_row1, *absolute_column1),
                (*row2, *column2, *absolute_row2, *absolute_column2),
            ] {
                list.push(Reference {
                    sheet: *sheet_index,
                    column,
                    absolute_column,
                    row_offset: (!absolute_row).then_some(row),
                });
            }
        }
        Node::OpRangeKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            references(left, list);
            references(right, list);
        }
        Node::FunctionKind { args, .. } | Node::NamedFunctionKind { args, .. } => {
            args.iter().for_each(|arg| references(arg, list));
        }
        Node::UnaryKind { right, .. }
        | Node::ImplicitIntersection { child: right, .. }
        | Node::SpillRangeOperator { child: right }
        | Node::LambdaDefKind { body: right, .. } => {
            references(right, list);
        }
        Node::LambdaCallKind { lambda, args } => {
            references(lambda, list);
            args.iter().for_each(|arg| references(arg, list));
        }
        _ => {}
    }
}

fn visit_formulas(
    rule: &mut CfRule,
    mut visit: impl FnMut(&mut String) -> Result<()>,
) -> Result<()> {
    let mut threshold = |value: &mut Cfvo| -> Result<()> {
        if let Cfvo::Formula(formula) = value {
            visit(formula)?;
        }
        Ok(())
    };
    match rule {
        CfRule::Formula { formula, .. } => visit(formula)?,
        CfRule::CellIs {
            formula, formula2, ..
        } => {
            visit(formula)?;
            if let Some(formula) = formula2 {
                visit(formula)?;
            }
        }
        CfRule::TimePeriod { date1, date2, .. } => {
            for formula in date1.iter_mut().chain(date2) {
                visit(formula)?;
            }
        }
        CfRule::ColorScale { thresholds } => {
            for item in thresholds {
                threshold(&mut item.cfvo)?;
            }
        }
        CfRule::DataBar { min, max, .. } => {
            for item in min.iter_mut().chain(max) {
                threshold(item)?;
            }
        }
        CfRule::IconSet { thresholds, .. } => {
            for item in thresholds {
                threshold(&mut item.cfvo)?;
            }
        }
        CfRule::IconRating { thresholds, .. } => {
            for (item, _) in thresholds {
                threshold(item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_area(text: &str) -> Result<GridRange> {
    let invalid = "A formatação condicional contém um intervalo incompatível.";
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    Ok(GridRange::between(
        coordinate(first).ok_or(invalid)?,
        coordinate(last).ok_or(invalid)?,
    ))
}

fn anchor(areas: &[GridRange]) -> Result<(i32, i32)> {
    areas
        .iter()
        .map(|area| (area.top, area.left))
        .reduce(|(r1, c1), (r2, c2)| (r1.min(r2), c1.min(c2)))
        .ok_or_else(|| "Regra de formatação condicional sem intervalo.".into())
}

fn record_cuts(deleted: &DeletedRows<'_>, top: i32, bottom: i32, offset: i32, cuts: &mut Vec<i32>) {
    let limit = deleted.bottom + 1 - offset;
    if top < limit && limit <= bottom {
        cuts.push(limit);
    }
    let start = deleted
        .blocks
        .partition_point(|&(_, end)| end < top + offset);
    for &(first, last) in &deleted.blocks[start..] {
        if first > bottom + offset {
            break;
        }
        for cut in [first - offset, last + 1 - offset] {
            if top < cut && cut <= bottom {
                cuts.push(cut);
            }
        }
    }
}

struct RuleGeometry<'a, 'b> {
    transform: &'a GridTransform<'b>,
    deleted: &'a DeletedRows<'b>,
    band: Option<(i32, i32)>,
    owner: u32,
    refs: Vec<Reference>,
}

impl RuleGeometry<'_, '_> {
    fn moves(&self, sheet: u32, column: i32) -> bool {
        sheet == self.deleted.sheet
            && self
                .band
                .is_none_or(|(left, right)| (left..=right).contains(&column))
    }

    fn add_pieces(
        &self,
        area: GridRange,
        mut visit: impl FnMut(i32, i32, i32, GridRange) -> Result<()>,
    ) -> Result<()> {
        let mut columns = vec![area.left, area.right + 1];
        if let Some((left, right)) = self.band {
            if self.owner == self.deleted.sheet {
                columns.extend([left, right + 1]);
            }
            for reference in &self.refs {
                if reference.sheet == self.deleted.sheet && !reference.absolute_column {
                    columns.extend([left - reference.column, right + 1 - reference.column]);
                }
            }
        }
        columns.retain(|&col| (area.left..=area.right + 1).contains(&col));
        columns.sort_unstable();
        columns.dedup();
        for stripe in columns.windows(2) {
            let (left, right) = (stripe[0], stripe[1] - 1);
            let target_moves = self.moves(self.owner, left);
            let changing = self.refs.iter().any(|reference| {
                reference.row_offset.is_some_and(|offset| {
                    let col = reference.column + if reference.absolute_column { 0 } else { left };
                    let ref_moves = self.moves(reference.sheet, col);
                    target_moves != ref_moves || (ref_moves && offset != 0)
                })
            });
            let mut rows = vec![area.top, area.bottom + 1];
            if target_moves && area.top <= self.deleted.bottom && self.deleted.bottom < area.bottom
            {
                rows.push(self.deleted.bottom + 1);
            }
            if changing {
                if target_moves {
                    record_cuts(self.deleted, area.top, area.bottom, 0, &mut rows);
                }
                for reference in &self.refs {
                    let col = reference.column + if reference.absolute_column { 0 } else { left };
                    if let Some(offset) = reference.row_offset
                        && self.moves(reference.sheet, col)
                    {
                        record_cuts(self.deleted, area.top, area.bottom, offset, &mut rows);
                    }
                }
            }
            rows.sort_unstable();
            rows.dedup();
            for run in rows.windows(2) {
                let (first, last) = (run[0], run[1] - 1);
                if target_moves {
                    let Some((top, bottom)) = self.transform.map_physical_range(first, last) else {
                        continue;
                    };
                    let origin = self
                        .deleted
                        .block_containing(first)
                        .map_or(first, |(_, last)| last + 1);
                    let last_origin = self
                        .deleted
                        .block_containing(last)
                        .map_or(last, |(first, _)| first - 1);
                    let rendered_bottom = if last == LAST_ROW && area.top < LAST_ROW {
                        LAST_ROW
                    } else {
                        bottom
                    };
                    visit(
                        origin,
                        last_origin,
                        bottom,
                        GridRange {
                            top,
                            bottom: rendered_bottom,
                            left,
                            right,
                        },
                    )?;
                } else {
                    visit(
                        first,
                        last,
                        last,
                        GridRange {
                            top: first,
                            bottom: last,
                            left,
                            right,
                        },
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn render(areas: &[GridRange]) -> Result<String> {
    areas
        .iter()
        .map(|area| {
            let first = number_to_column(area.left).ok_or("Coluna inválida na regra.")?;
            let last = number_to_column(area.right).ok_or("Coluna inválida na regra.")?;
            let start = format!("{first}{}", area.top);
            let end = format!("{last}{}", area.bottom);
            Ok(if start == end {
                start
            } else {
                format!("{start}:{end}")
            })
        })
        .collect::<Result<Vec<_>>>()
        .map(|strings| strings.join(" "))
}

fn collect_area(areas: &mut Vec<GridRange>, added: GridRange) {
    if let Some(last) = areas.last_mut()
        && last.left == added.left
        && last.right == added.right
        && last.bottom.checked_add(1) == Some(added.top)
    {
        last.bottom = added.bottom;
    } else {
        areas.push(added);
    }
}

pub(crate) fn rewrite_validation_formulas(
    transform: &GridTransform<'_>,
    owner: u32,
    nodes: &[Node],
    areas: &[GridRange],
) -> Result<Vec<(Vec<Node>, Vec<GridRange>)>> {
    let mut refs = Vec::new();
    for node in nodes {
        references(node, &mut refs);
    }
    let mut variants: Vec<(Vec<Node>, Vec<GridRange>)> = Vec::new();
    let mut indices = HashMap::new();
    let mut save = |before, after: GridRange, end| -> Result<()> {
        let mut shifted = nodes.to_vec();
        for node in &mut shifted {
            rewrite(node, before, (after.top, after.left), transform)?;
        }
        if let Some((origin, target)) = end {
            let mut last = nodes.to_vec();
            for node in &mut last {
                rewrite(node, origin, target, transform)?;
            }
            if last != shifted {
                return Err(
                    "A operação mudaria a fórmula de validação dentro do mesmo intervalo.".into(),
                );
            }
        }
        let key = shifted.iter().map(to_rc_format).collect::<Vec<_>>();
        let index = *indices.entry(key).or_insert_with(|| {
            variants.push((shifted, Vec::new()));
            variants.len() - 1
        });
        collect_area(&mut variants[index].1, after);
        Ok(())
    };
    let deletion = match transform {
        GridTransform::Delete(rows) => Some((*rows, None)),
        GridTransform::TableRows {
            rows,
            left,
            right,
            protect: false,
        } => Some((*rows, Some((*left, *right)))),
        _ => None,
    };
    if let Some((deleted, band)) = deletion {
        let geometry = RuleGeometry {
            transform,
            deleted,
            band,
            owner,
            refs,
        };
        for &area in areas {
            geometry.add_pieces(area, |origin, last_origin, last_target, target| {
                save(
                    (origin, target.left),
                    target,
                    (origin != last_origin)
                        .then_some(((last_origin, target.left), (last_target, target.left))),
                )
            })?;
        }
    } else {
        let mut row_cuts = Vec::new();
        let mut column_cuts = Vec::new();
        let (row_changes, column_changes, band) = match transform {
            GridTransform::Insert { first, .. } => (vec![*first], vec![], None),
            GridTransform::InsertAt { positions, .. } => (positions.to_vec(), vec![], None),
            GridTransform::ReplaceSummaryRows {
                deleted,
                positions,
                summaries,
            } => (
                positions
                    .iter()
                    .map(|&row| deleted.before_compaction(row))
                    .chain(
                        deleted
                            .blocks
                            .iter()
                            .flat_map(|&(first, last)| [first, last + 1]),
                    )
                    .collect(),
                summaries
                    .keys()
                    .flat_map(|&(_, column)| [column, column + 1])
                    .collect(),
                None,
            ),
            GridTransform::Columns {
                first,
                last,
                insert,
                ..
            } => (
                vec![],
                if *insert {
                    vec![*first]
                } else {
                    vec![*first, last + 1]
                },
                None,
            ),
            GridTransform::TableInsert {
                first, left, right, ..
            } => (vec![*first], vec![], Some((*left, right + 1))),
            GridTransform::TableRows {
                rows, left, right, ..
            } => (
                rows.blocks
                    .iter()
                    .flat_map(|&(start, end)| [start, end + 1])
                    .collect(),
                vec![],
                Some((*left, right + 1)),
            ),
            GridTransform::Delete(_) => unreachable!(),
        };
        if owner == transform.sheet() {
            row_cuts.extend(&row_changes);
            column_cuts.extend(&column_changes);
            if let Some((left, right)) = band {
                column_cuts.extend([left, right]);
            }
        }
        for reference in refs
            .iter()
            .filter(|reference| reference.sheet == transform.sheet())
        {
            if let Some(offset) = reference.row_offset {
                row_cuts.extend(row_changes.iter().map(|&row| row - offset));
            }
            if !reference.absolute_column {
                column_cuts.extend(
                    column_changes
                        .iter()
                        .map(|&column| column - reference.column),
                );
                if let Some((left, right)) = band {
                    column_cuts.extend([left - reference.column, right - reference.column]);
                }
            }
        }
        for &area in areas {
            let rows = cuts(area.top, area.bottom, &row_cuts);
            let columns = cuts(area.left, area.right, &column_cuts);
            for row in rows.windows(2) {
                for column in columns.windows(2) {
                    let before = GridRange {
                        top: row[0],
                        bottom: row[1] - 1,
                        left: column[0],
                        right: column[1] - 1,
                    };
                    let after = if owner == transform.sheet() {
                        transform.map_validation_area(before)
                    } else {
                        vec![before]
                    };
                    for after in after {
                        save((before.top, before.left), after, None)?;
                    }
                }
            }
        }
    }
    Ok(variants)
}

fn cuts(first: i32, last: i32, changes: &[i32]) -> Vec<i32> {
    let mut cuts = vec![first, last + 1];
    cuts.extend(
        changes
            .iter()
            .copied()
            .filter(|&index| first < index && index <= last),
    );
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

pub(super) fn prepare(book: &Book, transform: &GridTransform<'_>) -> Result<Vec<ConditionalEdit>> {
    let (deleted, band) = match transform {
        GridTransform::Delete(deleted) => (*deleted, None),
        GridTransform::TableRows {
            rows,
            left,
            right,
            protect: false,
        } => (*rows, Some((*left, *right))),
        _ => return Ok(Vec::new()),
    };
    if book
        .workbook
        .worksheets
        .iter()
        .all(|tab| tab.conditional_formatting.is_empty())
    {
        return Ok(Vec::new());
    }
    let mut parser = new_parser_english(
        book.workbook.get_worksheet_names(),
        book.workbook.get_defined_names_with_scope(),
        book.workbook.tables.clone(),
    );
    let mut edits = Vec::new();
    for (index, sheet) in book.workbook.worksheets.iter().enumerate() {
        let owner = index as u32;
        let mut updated = Vec::new();
        for original in &sheet.conditional_formatting {
            let areas = original
                .range
                .split_whitespace()
                .map(parse_area)
                .collect::<Result<Vec<_>>>()?;
            let (row, column) = anchor(&areas)?;
            let context = CellReferenceRC {
                sheet: sheet.name.clone(),
                row,
                column,
            };
            let mut rule = original.cf_rule.clone();
            let mut nodes = Vec::new();
            let mut refs = Vec::new();
            visit_formulas(&mut rule, |text| {
                let body = text.trim().strip_prefix('=').unwrap_or(text.trim());
                let node = parser.parse(body, &context);
                if matches!(node, Node::ParseErrorKind { .. }) {
                    return Err(
                        "Uma fórmula de formatação condicional não pôde ser interpretada.".into(),
                    );
                }
                references(&node, &mut refs);
                nodes.push(node);
                Ok(())
            })?;
            let cell_rule = matches!(rule, CfRule::Formula { .. } | CfRule::CellIs { .. });
            if let Some((left, right)) = band
                && owner == deleted.sheet
                && areas.iter().any(|area| {
                    area.left <= right
                        && area.right >= left
                        && (area.left < left || area.right > right)
                        && refs.iter().any(|reference| {
                            if reference.sheet != deleted.sheet || reference.row_offset.is_none() {
                                return false;
                            }
                            if reference.absolute_column {
                                (left..=right).contains(&reference.column)
                            } else {
                                area.left + reference.column <= right
                                    && area.right + reference.column >= left
                            }
                        })
                })
            {
                return Err("A regra de formatação condicional que atravessa a tabela precisa de tratamento adicional para esta exclusão.".into());
            }
            if !cell_rule
                && refs
                    .iter()
                    .any(|reference| reference.row_offset.is_some() || !reference.absolute_column)
            {
                return Err("Os limites de uma regra de formatação condicional precisam usar referências absolutas para esta exclusão.".into());
            }
            let geometry = RuleGeometry {
                transform,
                deleted,
                band,
                owner,
                refs,
            };
            let mut variants: Vec<(Vec<Node>, Vec<GridRange>)> = Vec::new();
            let mut indices = HashMap::new();
            for area in areas {
                geometry.add_pieces(area, |origin, last_origin, last_target, target| {
                    let mut shifted = nodes.clone();
                    for node in &mut shifted {
                        rewrite(node, (origin, target.left), (target.top, target.left), transform)?;
                    }
                    if origin != last_origin {
                        let mut end = nodes.clone();
                        for node in &mut end {
                            rewrite(node, (last_origin, target.left), (last_target, target.left), transform)?;
                        }
                        if shifted != end {
                            return Err("Um intervalo da formatação condicional exigiria fórmulas diferentes dentro da mesma área após a exclusão.".into());
                        }
                    }
                    let key = shifted.iter().map(to_rc_format).collect::<Vec<_>>();
                    let index = *indices.entry(key).or_insert_with(|| {
                        variants.push((shifted, Vec::new()));
                        variants.len() - 1
                    });
                    collect_area(&mut variants[index].1, target);
                    Ok(())
                })?;
            }
            for (nodes, areas) in variants {
                let (row, column) = anchor(&areas)?;
                let context = CellReferenceRC {
                    row,
                    column,
                    ..context.clone()
                };
                let mut formulas = nodes.iter();
                let mut cf_rule = rule.clone();
                visit_formulas(&mut cf_rule, |text| {
                    let formula =
                        to_excel_string(formulas.next().expect("recorded rule formula"), &context);
                    let prefix = if text.trim().starts_with('=') {
                        "="
                    } else {
                        ""
                    };
                    *text = format!("{prefix}{formula}");
                    Ok(())
                })?;
                updated.push(ConditionalFormatting {
                    range: render(&areas)?,
                    cf_rule,
                    priority: original.priority,
                });
            }
        }
        if updated != sheet.conditional_formatting {
            edits.push(ConditionalEdit {
                sheet: owner,
                original: sheet.conditional_formatting.clone(),
                updated,
            });
        }
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{Filter, Scope, blank, deletion};

    #[test]
    fn deletion_rebases_rules_and_splits_an_offset_reference() {
        let mut book = blank();
        let formats = |book: &Book| {
            book.workbook.worksheets[0]
                .conditional_formatting
                .iter()
                .map(|rule| match &rule.cf_rule {
                    CfRule::Formula { formula, .. } => (rule.range.clone(), formula.clone()),
                    _ => panic!("expected formula rule"),
                })
                .collect::<Vec<_>>()
        };
        for (index, (range, formula)) in [("C2:C7", "$A2>2"), ("D2:D7", "$A3>2"), ("E2", "$A$2>0")]
            .into_iter()
            .enumerate()
        {
            book.workbook.worksheets[0]
                .conditional_formatting
                .push(ConditionalFormatting {
                    range: range.into(),
                    cf_rule: CfRule::Formula {
                        formula: formula.into(),
                        dxf_id: 0,
                        stop_if_true: false,
                    },
                    priority: index as u32 + 1,
                });
        }
        let original = formats(&book);
        let filter = Filter {
            sheet: 0,
            column: 1,
            value: String::new(),
            first: 2,
            last: 7,
        };
        let mut edit = deletion(&book, &filter, &[2, 4], Scope::Sheet).unwrap();
        edit.swap(&mut book).unwrap();
        let actual = formats(&book);
        assert_eq!(
            actual,
            [
                ("C2:C5".into(), "$A2>2".into()),
                ("D2".into(), "#REF!>2".into()),
                ("D3:D5".into(), "$A4>2".into()),
            ]
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(formats(&book), original);
        edit.swap(&mut book).unwrap();
        assert_eq!(formats(&book), actual);
    }
}
