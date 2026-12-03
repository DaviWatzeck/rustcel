use super::{Book, GridRange, LAST_COLUMN, LAST_ROW, Result};
use ironcalc::base::{
    cell::CellValue,
    expressions::utils::{is_valid_identifier, number_to_column, parse_reference_r1c1, quote_name},
    types::DefinedName,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub enum NameChange {
    Create { name: String, scope: Option<u32> },
    ReferTo(usize),
    Delete(usize),
}

pub struct DefinedNameEdit {
    other: Vec<DefinedName>,
}

#[derive(Clone, Copy, Default)]
pub struct NameEdges {
    pub top: bool,
    pub left: bool,
    pub bottom: bool,
    pub right: bool,
}

impl NameEdges {
    pub fn any(self) -> bool {
        self.top || self.left || self.bottom || self.right
    }
}

pub struct NameProposal {
    pub name: String,
    first: String,
    last: String,
    previous: Option<String>,
    pub table: bool,
}

impl NameProposal {
    pub fn reference(&self, overwrite: bool) -> &str {
        if overwrite { &self.last } else { &self.first }
    }

    pub fn repeated(&self) -> bool {
        self.first != self.last
    }

    pub fn existing(&self) -> bool {
        self.previous.is_some()
    }

    pub fn preview_reference(&self, overwrite: bool) -> &str {
        if !overwrite && let Some(previous) = &self.previous {
            previous
        } else {
            self.reference(overwrite)
        }
    }

    pub fn changes(&self, overwrite: bool) -> bool {
        !self.table
            && (self.previous.is_none()
                || overwrite && self.previous.as_deref() != Some(self.reference(overwrite)))
    }
}

pub struct NamesFromSelection {
    pub entries: Vec<NameProposal>,
    pub ignored: usize,
    pub conflicts: bool,
    pending: [usize; 2],
}

impl NamesFromSelection {
    pub fn pending(&self, overwrite: bool) -> usize {
        self.pending[usize::from(overwrite)]
    }
}

impl DefinedNameEdit {
    pub fn swap(&mut self, book: &mut Book) {
        book.sync_worksheet_filters();
        book.model.swap_defined_names(&mut self.other);
        book.formula_values_current = !book.calculation_pending();
    }
}

pub fn is_user_defined_name(name: &str) -> bool {
    !name
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("_xlnm."))
}

pub fn is_name_identifier(name: &str) -> bool {
    name.chars().count() <= 255 && is_valid_identifier(name) && is_user_defined_name(name)
}

pub fn absolute_name_reference(sheet: &str, range: GridRange) -> Result<String> {
    let GridRange {
        top,
        left,
        bottom,
        right,
    } = range;
    if !(1..=LAST_ROW).contains(&top)
        || !(top..=LAST_ROW).contains(&bottom)
        || !(1..=LAST_COLUMN).contains(&left)
        || !(left..=LAST_COLUMN).contains(&right)
    {
        return Err("A referência está fora dos limites da planilha.".into());
    }
    let sheet = quote_name(sheet);
    let start = number_to_column(left).expect("valid column");
    if top == bottom && left == right {
        Ok(format!("{sheet}!${start}${top}"))
    } else {
        let end = number_to_column(right).expect("valid column");
        Ok(format!("{sheet}!${start}${top}:${end}${bottom}"))
    }
}

fn name_from_label(text: &str) -> Option<String> {
    fn body_char(ch: char) -> bool {
        ch.is_alphanumeric() || matches!(ch, '_' | '.')
    }
    let text = text.trim_matches(|ch| !body_char(ch) && ch != '\\');
    if text.is_empty() || text.chars().all(|ch| ch.is_numeric()) {
        return None;
    }
    let mut candidate: String = text
        .chars()
        .enumerate()
        .take(255)
        .map(|(index, ch)| {
            if body_char(ch) || index == 0 && ch == '\\' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if !is_user_defined_name(&candidate)
        || parse_reference_r1c1(&candidate.to_ascii_uppercase()).is_some()
        || candidate
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_ascii_alphabetic() && ch != '_' && ch != '\\')
    {
        candidate = std::iter::once('_')
            .chain(candidate.chars())
            .take(255)
            .collect();
    }
    if matches!(candidate.to_uppercase().as_str(), "FALSO" | "VERDADEIRO")
        || !is_name_identifier(&candidate)
    {
        if is_valid_identifier(&format!("{candidate}_")) {
            candidate.push('_');
        } else {
            candidate = std::iter::once('_')
                .chain(candidate.chars())
                .take(255)
                .collect();
        }
    }
    is_name_identifier(&candidate).then_some(candidate)
}

impl Book {
    pub fn names_from_selection(
        &self,
        sheet: u32,
        source: GridRange,
        edges: NameEdges,
    ) -> Result<NamesFromSelection> {
        let worksheet = self.workbook.worksheet(sheet)?;
        absolute_name_reference(&worksheet.name, source)?;
        let body = GridRange {
            top: source.top + i32::from(edges.top),
            left: source.left + i32::from(edges.left),
            bottom: source.bottom - i32::from(edges.bottom),
            right: source.right - i32::from(edges.right),
        };
        if !edges.any() || body.top > body.bottom || body.left > body.right {
            return Err("Escolha as bordas que contêm os rótulos e deixe pelo menos uma célula para os dados.".into());
        }
        let existing: HashMap<_, _> = self
            .workbook
            .defined_names
            .iter()
            .filter(|name| name.sheet_id.is_none())
            .map(|name| {
                (
                    name.name.to_lowercase(),
                    name.formula.trim_start_matches('='),
                )
            })
            .collect();
        let tables: HashSet<_> = self
            .workbook
            .tables
            .values()
            .flat_map(|table| [&table.name, &table.display_name])
            .map(|name| name.to_lowercase())
            .collect();
        let mut entries = BTreeMap::<String, NameProposal>::new();
        let mut ignored = 0;
        let date_styles = self.date_styles();
        let mut add = |row, column, range| -> Result<()> {
            let value = match self.get_cell_value_by_index(sheet, row, column)? {
                CellValue::String(text) if !text.trim().is_empty() => name_from_label(&text),
                CellValue::None | CellValue::String(_) => return Ok(()),
                CellValue::Number(_)
                    if date_styles
                        .get(self.get_cell_style_index(sheet, row, column)? as usize)
                        .copied()
                        .unwrap_or(false) =>
                {
                    name_from_label(&self.get_formatted_cell_value(sheet, row, column)?)
                }
                _ => None,
            };
            let Some(name) = value else {
                ignored += 1;
                return Ok(());
            };
            let key = name.to_lowercase();
            let reference = absolute_name_reference(&worksheet.name, range)?;
            if let Some(proposal) = entries.get_mut(&key) {
                proposal.last = reference;
            } else {
                let previous = existing.get(&key).map(|value| (*value).to_owned());
                let table = tables.contains(&key);
                entries.insert(
                    key,
                    NameProposal {
                        name,
                        first: reference.clone(),
                        last: reference,
                        previous,
                        table,
                    },
                );
            }
            Ok(())
        };
        for (selected, row) in [(edges.top, source.top), (edges.bottom, source.bottom)] {
            if selected {
                for (column, _) in
                    worksheet
                        .sheet_data
                        .cells_in_row_between(row, source.left, source.right)
                {
                    let range = if (body.left..=body.right).contains(&column) {
                        GridRange::between((body.top, column), (body.bottom, column))
                    } else {
                        body
                    };
                    add(row, column, range)?;
                }
            }
        }
        for (selected, column) in [(edges.left, source.left), (edges.right, source.right)] {
            if selected {
                for row in worksheet
                    .sheet_data
                    .row_indices_in_band(column, column)
                    .skip_while(|&row| row < body.top)
                    .take_while(|&row| row <= body.bottom)
                {
                    add(
                        row,
                        column,
                        GridRange::between((row, body.left), (row, body.right)),
                    )?;
                }
            }
        }
        let mut conflicts = false;
        let mut pending = [0, 0];
        for proposal in entries.values() {
            conflicts |= proposal.existing() || proposal.repeated();
            pending[0] += usize::from(proposal.changes(false));
            pending[1] += usize::from(proposal.changes(true));
        }
        Ok(NamesFromSelection {
            entries: entries.into_values().collect(),
            ignored,
            conflicts,
            pending,
        })
    }

    pub fn apply_names_from_selection(
        &mut self,
        plan: NamesFromSelection,
        overwrite: bool,
    ) -> (Option<DefinedNameEdit>, usize, usize) {
        let mut names = self.workbook.defined_names.clone();
        let existing: HashMap<_, _> = names
            .iter()
            .enumerate()
            .filter(|(_, name)| name.sheet_id.is_none())
            .map(|(index, name)| (name.name.to_lowercase(), index))
            .collect();
        let mut added = 0;
        let mut replaced = 0;
        for proposal in plan
            .entries
            .into_iter()
            .filter(|proposal| proposal.changes(overwrite))
        {
            let formula = proposal.reference(overwrite).to_owned();
            if let Some(&index) = existing.get(&proposal.name.to_lowercase()) {
                if overwrite && names[index].formula.trim_start_matches('=') != formula {
                    names[index].formula = formula;
                    replaced += 1;
                }
            } else {
                names.push(DefinedName {
                    name: proposal.name,
                    formula,
                    sheet_id: None,
                });
                added += 1;
            }
        }
        if added + replaced == 0 {
            return (None, 0, 0);
        }
        let mut edit = DefinedNameEdit { other: names };
        edit.swap(self);
        (Some(edit), added, replaced)
    }

    pub fn edit_defined_name(
        &mut self,
        change: NameChange,
        target: Option<(u32, GridRange)>,
    ) -> Result<Option<DefinedNameEdit>> {
        let reference = || {
            let (sheet, range) = target.ok_or("Informe o intervalo que o nome representa.")?;
            absolute_name_reference(&self.workbook.worksheet(sheet)?.name, range)
        };
        let mut names = self.workbook.defined_names.clone();
        match change {
            NameChange::Create { name, scope } => {
                let name = name.trim();
                if !is_name_identifier(name) {
                    return Err("Use um nome válido, sem espaços ou endereços de células, com até 255 caracteres.".into());
                }
                let sheet_id = scope
                    .map(|sheet| self.workbook.worksheet(sheet).map(|sheet| sheet.sheet_id))
                    .transpose()?;
                let key = name.to_lowercase();
                if names
                    .iter()
                    .any(|item| item.sheet_id == sheet_id && item.name.to_lowercase() == key)
                {
                    return Err("Já existe um nome igual neste escopo.".into());
                }
                if self
                    .workbook
                    .tables
                    .keys()
                    .any(|table| table.to_lowercase() == key)
                {
                    return Err("Este nome já identifica uma tabela da pasta de trabalho.".into());
                }
                names.push(DefinedName {
                    name: name.to_owned(),
                    formula: reference()?,
                    sheet_id,
                });
            }
            NameChange::ReferTo(index) | NameChange::Delete(index) => {
                let item = names
                    .get_mut(index)
                    .filter(|item| is_user_defined_name(&item.name))
                    .ok_or("Este nome não pode ser alterado.")?;
                if matches!(change, NameChange::Delete(_)) {
                    names.remove(index);
                } else {
                    let formula = reference()?;
                    if item.formula == formula {
                        return Ok(None);
                    }
                    item.formula = formula;
                }
            }
        }
        let mut edit = DefinedNameEdit { other: names };
        edit.swap(self);
        Ok(Some(edit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironcalc::base::cell::CellValue;

    #[test]
    fn creates_names_from_all_edges_with_one_reversible_change() {
        let mut book = super::super::blank();
        book.add_sheet("Movimentos d'abril").unwrap();
        book.paste_text(
            1,
            (1, 1),
            "Grupo\tValor líquido\tLateral\nJaneiro\t7\tTotal linha\nRodapé grupo\t2026 total\tFim",
        )
        .unwrap();
        book.new_defined_name("Valor_líquido", None, "Planilha1!$A$1")
            .unwrap();
        let all = GridRange::between((1, 1), (3, 3));
        let edges = NameEdges {
            top: true,
            left: true,
            bottom: true,
            right: true,
        };
        let plan = book.names_from_selection(1, all, edges).unwrap();
        assert_eq!(plan.entries.len(), 8);
        assert_eq!(
            plan.entries.iter().filter(|entry| entry.existing()).count(),
            1
        );
        let retained = plan.entries.iter().find(|entry| entry.existing()).unwrap();
        assert_eq!(retained.preview_reference(false), "Planilha1!$A$1");
        assert_eq!(
            retained.preview_reference(true),
            "'Movimentos d''abril'!$B$2"
        );
        let (edit, added, replaced) = book.apply_names_from_selection(plan, false);
        assert_eq!((added, replaced), (7, 0));
        assert_eq!(book.workbook.defined_names[0].formula, "Planilha1!$A$1");
        let mut edit = edit.unwrap();
        edit.swap(&mut book);
        assert_eq!(book.workbook.defined_names.len(), 1);
        let plan = book.names_from_selection(1, all, edges).unwrap();
        let (edit, added, replaced) = book.apply_names_from_selection(plan, true);
        assert_eq!((added, replaced), (7, 1));
        assert!(
            book.workbook
                .defined_names
                .iter()
                .all(|item| item.formula == "'Movimentos d''abril'!$B$2")
        );
        edit.unwrap().swap(&mut book);
        assert_eq!(book.workbook.defined_names.len(), 1);
    }

    #[test]
    fn selection_normalizes_labels_and_repeated_names_have_explicit_destinations() {
        let mut book = super::super::blank();
        book.paste_text(0, (1, 1), "Cliente final\tValor/R$\t2026 total\tA1\tR1C1\tCliente final\t12345\n1\t2\t3\t4\t5\t6\t7")
            .unwrap();
        let source = GridRange::between((1, 1), (2, 7));
        let edges = NameEdges {
            top: true,
            ..NameEdges::default()
        };
        let plan = book.names_from_selection(0, source, edges).unwrap();
        let names: Vec<_> = plan.entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(
            names,
            ["_2026_total", "_R1C1", "A1_", "Cliente_final", "Valor_R"]
        );
        assert_eq!(plan.ignored, 1);
        let duplicate = plan.entries.iter().find(|item| item.repeated()).unwrap();
        assert_eq!(duplicate.reference(false), "Planilha1!$A$2");
        assert_eq!(duplicate.reference(true), "Planilha1!$F$2");
        assert!(
            book.names_from_selection(
                0,
                source,
                NameEdges {
                    top: true,
                    bottom: true,
                    ..NameEdges::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn names_rebind_formulas_by_scope_through_edit_delete_undo_and_xlsx() {
        let mut book = super::super::blank();
        book.add_sheet("Vendas d'abril").unwrap();
        for (row, value) in [(1, 5.), (2, 7.), (3, 11.)] {
            book.update_cell_with_number(1, row, 2, value).unwrap();
        }
        for sheet in [0, 1] {
            book.update_cell_with_formula(sheet, 1, 1, "=SUM(Valores)".into())
                .unwrap();
        }
        let destination = |a, b| Some((1, GridRange::between((a, 2), (b, 2))));
        let create = |name: &str, scope| NameChange::Create {
            name: name.to_owned(),
            scope,
        };
        let value = |book: &Book, sheet| book.get_cell_value_by_index(sheet, 1, 1).unwrap();
        book.edit_defined_name(create("Valores", None), destination(1, 2))
            .unwrap();
        assert_eq!(value(&book, 0), CellValue::Number(12.));
        assert_eq!(value(&book, 1), CellValue::Number(12.));
        assert!(
            book.edit_defined_name(create("vALores", None), destination(3, 3))
                .is_err()
        );
        assert!(
            book.edit_defined_name(create("B22", None), destination(3, 3))
                .is_err()
        );
        book.edit_defined_name(create("Valores", Some(1)), destination(3, 3))
            .unwrap();
        assert_eq!(value(&book, 1), CellValue::Number(11.));
        let mut edit = book
            .edit_defined_name(NameChange::ReferTo(0), destination(2, 3))
            .unwrap()
            .unwrap();
        assert_eq!(value(&book, 0), CellValue::Number(18.));
        assert_eq!(value(&book, 1), CellValue::Number(11.));
        let mut deletion = book
            .edit_defined_name(NameChange::Delete(1), None)
            .unwrap()
            .unwrap();
        assert_eq!(value(&book, 1), CellValue::Number(18.));
        deletion.swap(&mut book);
        assert_eq!(value(&book, 1), CellValue::Number(11.));
        edit.swap(&mut book);
        assert_eq!(value(&book, 0), CellValue::Number(12.));
        edit.swap(&mut book);
        assert_eq!(value(&book, 0), CellValue::Number(18.));
        let path = tempfile::tempdir().unwrap();
        let xlsx = path.path().join("nomes.xlsx");
        super::super::save(&book, &xlsx).unwrap();
        let (opened, limitations) = super::super::open(&xlsx).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(opened.workbook.defined_names, book.workbook.defined_names);
        assert_eq!(value(&opened, 0), CellValue::Number(18.));
        assert_eq!(value(&opened, 1), CellValue::Number(11.));
    }
}
