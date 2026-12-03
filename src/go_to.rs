use eframe::egui::{self, Key, TextEdit};
use ironcalc::base::{
    expressions::utils::column_to_number,
    types::{DefinedName, SheetState, Table},
};
use rustcel::book::{
    Book, CellKinds, DifferenceAxis, GridRange, Result, SpecialCriteria, SpecialSelection,
    is_name_identifier, is_user_defined_name,
};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub sheet: u32,
    pub range: GridRange,
}

pub(crate) struct NamedTarget<'a> {
    pub name: &'a str,
    pub target: Target,
}

fn split_sheet(input: &str) -> Result<(Option<String>, &str)> {
    let Some((sheet, address)) = input.rsplit_once('!') else {
        return Ok((None, input));
    };
    let sheet = sheet.trim();
    let name = if let Some(quoted) = sheet.strip_prefix('\'') {
        let quoted = quoted
            .strip_suffix('\'')
            .ok_or("O nome da aba está incompleto.")?;
        let mut chars = quoted.chars();
        let mut name = String::new();
        while let Some(c) = chars.next() {
            if c == '\'' && chars.next() != Some('\'') {
                return Err("Duplique o apóstrofo dentro do nome da aba.".into());
            }
            name.push(c);
        }
        name
    } else {
        sheet.to_owned()
    };
    Ok((Some(name), address.trim()))
}

fn sheet_index(book: &Book, sheet: &str) -> Result<u32> {
    let name = sheet.to_lowercase();
    book.workbook
        .worksheets
        .iter()
        .position(|sheet| sheet.name.to_lowercase() == name)
        .map(|index| index as u32)
        .ok_or_else(|| format!("A aba \"{sheet}\" não foi encontrada."))
}

pub(super) fn cell(input: &str, absolute: bool) -> Option<(i32, i32)> {
    let mut input = input.trim();
    if let Some(rest) = input.strip_prefix('$') {
        input = rest;
    } else if absolute {
        return None;
    }
    let split = input.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&split) {
        return None;
    }
    let (letters, mut digits) = input.split_at(split);
    if let Some(rest) = digits.strip_prefix('$') {
        digits = rest;
    } else if absolute {
        return None;
    }
    if !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let row = digits
        .parse::<i32>()
        .ok()
        .filter(|row| (1..=1_048_576).contains(row))?;
    let col = column_to_number(&letters.to_ascii_uppercase()).ok()?;
    Some((row, col))
}

fn rectangle(input: &str, absolute: bool) -> Option<GridRange> {
    if let Some((first, last)) = input.split_once(':') {
        Some(GridRange::between(
            cell(first, absolute)?,
            cell(last, absolute)?,
        ))
    } else {
        let at = cell(input, absolute)?;
        Some(GridRange::between(at, at))
    }
}

pub(crate) fn resolve_reference(
    book: &Book,
    current: u32,
    input: &str,
    absolute: bool,
) -> Result<Target> {
    let (owner, address) = split_sheet(input.trim().strip_prefix('=').unwrap_or(input.trim()))?;
    let sheet = match owner {
        Some(owner) => sheet_index(book, &owner)?,
        None if absolute => return Err("O nome precisa apontar para uma aba.".into()),
        None => current,
    };
    let range = rectangle(address, absolute)
        .ok_or("Informe uma célula ou um intervalo contínuo na planilha.")?;
    Ok(Target { sheet, range })
}

pub(crate) fn resolve(book: &Book, current: u32, input: &str) -> Result<Target> {
    let (owner, address) = split_sheet(input.trim())?;
    let sheet = owner
        .as_deref()
        .map_or(Ok(current), |sheet| sheet_index(book, sheet))?;
    let target = if let Some(range) = rectangle(address, false) {
        Target { sheet, range }
    } else if let Some(defined) = defined_name(book, sheet, address) {
        resolve_reference(book, sheet, &defined.formula, true)?
    } else if let Some(table) = table_named(book, address, owner.is_some().then_some(sheet)) {
        table_target(book, table).ok_or("A tabela não tem uma área de dados para selecionar.")?
    } else {
        return Err("Digite uma célula, um intervalo contínuo ou um nome definido.".into());
    };
    if !visible(book, target) {
        return Err("A planilha está oculta.".into());
    }
    Ok(target)
}

fn visible(book: &Book, target: Target) -> bool {
    book.workbook
        .worksheets
        .get(target.sheet as usize)
        .is_some_and(|sheet| sheet.state == SheetState::Visible)
}

fn defined_name<'a>(book: &'a Book, sheet: u32, address: &str) -> Option<&'a DefinedName> {
    let sheet_id = book.workbook.worksheets.get(sheet as usize)?.sheet_id;
    let key = address.to_lowercase();
    book.workbook
        .defined_names
        .iter()
        .filter(|item| item.sheet_id.is_none() || item.sheet_id == Some(sheet_id))
        .filter(|item| item.name.to_lowercase() == key)
        .max_by_key(|item| item.sheet_id.is_some())
}

fn table_named<'a>(book: &'a Book, address: &str, sheet: Option<u32>) -> Option<&'a Table> {
    let key = address.to_lowercase();
    book.workbook.tables.values().find(|table| {
        (table.name.to_lowercase() == key || table.display_name.to_lowercase() == key)
            && sheet.is_none_or(|sheet| {
                book.workbook.worksheets[sheet as usize].name == table.sheet_name
            })
    })
}

fn table_target(book: &Book, table: &Table) -> Option<Target> {
    let sheet = sheet_index(book, &table.sheet_name).ok()?;
    let mut range = rectangle(&table.reference, false)?;
    range.top = range
        .top
        .checked_add(i32::try_from(table.header_row_count).ok()?)?;
    range.bottom = range
        .bottom
        .checked_sub(i32::try_from(table.totals_row_count).ok()?)?;
    (range.top <= range.bottom).then_some(Target { sheet, range })
}

pub(crate) fn can_name_selection(book: &Book, sheet: u32, input: &str) -> bool {
    is_name_identifier(input)
        && defined_name(book, sheet, input).is_none()
        && table_named(book, input, None).is_none()
}

pub(crate) fn named_targets(book: &Book, current: u32) -> Vec<NamedTarget<'_>> {
    let mut items: Vec<_> = names_in_scope(book, current)
        .filter_map(|item| {
            let target = resolve_reference(book, current, &item.formula, true).ok()?;
            visible(book, target).then_some(NamedTarget {
                name: &item.name,
                target,
            })
        })
        .collect();
    items.extend(book.workbook.tables.values().filter_map(|table| {
        let target = table_target(book, table)?;
        visible(book, target).then_some(NamedTarget {
            name: &table.name,
            target,
        })
    }));
    items.sort_by_cached_key(|item| item.name.to_lowercase());
    items
}

pub(crate) fn names_in_scope(book: &Book, current: u32) -> impl Iterator<Item = &DefinedName> {
    let sheet_id = book
        .workbook
        .worksheets
        .get(current as usize)
        .map(|sheet| sheet.sheet_id);
    let definitions = &book.workbook.defined_names;
    let locals: HashSet<_> = definitions
        .iter()
        .filter(|item| item.sheet_id.is_some() && item.sheet_id == sheet_id)
        .map(|item| item.name.to_lowercase())
        .collect();
    definitions
        .iter()
        .filter(|item| is_user_defined_name(&item.name))
        .filter(move |item| match item.sheet_id {
            Some(id) => Some(id) == sheet_id,
            None => !locals.contains(&item.name.to_lowercase()),
        })
}

pub(crate) fn selection_name(book: &Book, current: u32, range: GridRange) -> Option<&str> {
    let sheet = book.workbook.worksheets.get(current as usize)?;
    let target = Target {
        sheet: current,
        range,
    };
    book.workbook
        .defined_names
        .iter()
        .filter(|item| is_user_defined_name(&item.name))
        .filter(|item| item.sheet_id.is_none() || item.sheet_id == Some(sheet.sheet_id))
        .filter(|item| resolve_reference(book, current, &item.formula, true).ok() == Some(target))
        .filter(|item| defined_name(book, current, &item.name) == Some(*item))
        .min_by_key(|item| (item.sheet_id.is_none(), &item.name))
        .map(|item| item.name.as_str())
        .or_else(|| {
            book.workbook
                .tables
                .values()
                .filter(|table| table.sheet_name == sheet.name)
                .find(|table| table_target(book, table) == Some(target))
                .map(|table| table.name.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcel::book::{self, NameChange};

    #[test]
    fn name_choices_resolve_scope_and_table_bodies() {
        let mut book = book::blank();
        book.add_sheet("Dados d'abril").unwrap();
        book.add_sheet("Oculta").unwrap();
        book.workbook.worksheets[2].state = SheetState::Hidden;
        book.paste_text(1, (1, 1), "Código\tValor\nAB-01\t5\nAB-02\t7")
            .unwrap();
        let all = GridRange::between((1, 1), (3, 2));
        book.create_table(1, all, "TabelaPedidos", true).unwrap();
        let cell = |row, col| GridRange::between((row, col), (row, col));
        for (name, scope, target) in [
            ("Duplicado", None, (1, cell(2, 1))),
            ("Duplicado", Some(0), (0, cell(4, 4))),
            ("ApenasDados", Some(1), (1, cell(3, 1))),
            ("IntervaloOculto", None, (2, cell(1, 1))),
        ] {
            book.edit_defined_name(
                NameChange::Create {
                    name: name.to_owned(),
                    scope,
                },
                Some(target),
            )
            .unwrap();
        }
        let item = named_targets(&book, 0);
        assert_eq!(
            item.iter().map(|item| item.name).collect::<Vec<_>>(),
            ["Duplicado", "TabelaPedidos"]
        );
        assert_eq!(item[0].target.sheet, 0);
        assert_eq!(item[0].target.range, cell(4, 4));
        let table = resolve(&book, 0, "tabelapedidos").unwrap();
        assert_eq!(table.sheet, 1);
        assert_eq!(table.range, GridRange::between((2, 1), (3, 2)));
        assert!(item[1].target == table);
        assert_eq!(selection_name(&book, 1, table.range), Some("TabelaPedidos"));
        assert_eq!(selection_name(&book, 1, cell(2, 1)), Some("Duplicado"));
        assert!(!can_name_selection(&book, 0, "IntervaloOculto"));
        assert!(!can_name_selection(&book, 0, "Duplicado"));
        assert!(!can_name_selection(&book, 0, "TabelaPedidos"));
        assert!(can_name_selection(&book, 0, "Cadastro"));
        assert!(resolve(&book, 0, "IntervaloOculto").is_err());
        assert_eq!(named_targets(&book, 1)[0].name, "ApenasDados");
    }
}

pub(crate) fn select_text(response: &egui::Response, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    if let Some(mut state) = TextEdit::load_state(&response.ctx, response.id) {
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(text.chars().count()),
        )));
        TextEdit::store_state(&response.ctx, response.id, state);
    }
}

pub(crate) struct Dialog {
    draft: String,
    focus: bool,
    error: Option<String>,
    special: Option<SpecialOptions>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpecialOptions {
    pub mode: SpecialMode,
    pub kinds: CellKinds,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecialMode {
    Range(SpecialSelection),
    ByType(SpecialCriteria),
    Blanks,
    Differences(DifferenceAxis),
    Visible,
}

pub(crate) enum Action {
    Apply(String),
    ApplySpecial(SpecialOptions),
    Close,
}

impl Dialog {
    pub fn new(draft: String, error: Option<String>) -> Self {
        Self {
            draft,
            focus: true,
            error,
            special: None,
        }
    }

    pub fn special(selection: SpecialSelection, error: Option<String>) -> Self {
        Self::special_with(
            SpecialOptions {
                mode: SpecialMode::Range(selection),
                kinds: CellKinds::default(),
            },
            error,
        )
    }

    pub fn special_with(options: SpecialOptions, error: Option<String>) -> Self {
        Self {
            special: Some(options),
            ..Self::new(String::new(), error)
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        if let Some(selection) = self.special {
            return self.show_special(ctx, selection);
        }
        let mut apply = false;
        let mut close = false;
        let mut special = false;
        let modal = egui::Modal::new("go_to".into()).show(ctx, |ui| {
            ui.heading("Ir para");
            ui.label("Referência");
            let field = ui.add(
                TextEdit::singleline(&mut self.draft)
                    .hint_text("A2, A2:D8 ou um nome definido")
                    .desired_width(328.),
            );
            if self.focus {
                field.request_focus();
                select_text(&field, &self.draft);
                self.focus = false;
            }
            apply = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                special = ui.button("Especial…").clicked();
                close = ui.button("Cancelar").clicked();
                apply |= ui.button("Ir").clicked();
            });
        });
        if special {
            *self = Self::special(SpecialSelection::CurrentRegion, None);
            ctx.request_repaint();
            None
        } else if apply {
            Some(Action::Apply(self.draft.clone()))
        } else if close || modal.should_close() {
            Some(Action::Close)
        } else {
            None
        }
    }

    fn show_special(&mut self, ctx: &egui::Context, mut options: SpecialOptions) -> Option<Action> {
        use SpecialMode::{ByType, Range};
        let mut apply = false;
        let mut close = false;
        let modal = egui::Modal::new("go_to".into()).show(ctx, |ui| {
            ui.set_min_width(292.);
            ui.heading("Ir para especial");
            ui.columns(2, |columns| {
                let [types, ranges] = columns else {
                    unreachable!()
                };
                types.radio_value(
                    &mut options.mode,
                    ByType(SpecialCriteria::Constants),
                    "Constantes",
                );
                types.radio_value(
                    &mut options.mode,
                    ByType(SpecialCriteria::Formulas),
                    "Fórmulas",
                );
                types.add_enabled_ui(matches!(options.mode, ByType(_)), |ui| {
                    ui.indent("tipos-de-celula", |ui| {
                        ui.checkbox(&mut options.kinds.numbers, "Números");
                        ui.checkbox(&mut options.kinds.text, "Texto");
                        ui.checkbox(&mut options.kinds.logical, "Valores lógicos");
                        ui.checkbox(&mut options.kinds.errors, "Erros");
                    });
                });
                ranges.radio_value(
                    &mut options.mode,
                    Range(SpecialSelection::CurrentRegion),
                    "Região atual",
                );
                ranges.radio_value(
                    &mut options.mode,
                    Range(SpecialSelection::CurrentArray),
                    "Matriz atual",
                );
                ranges.radio_value(
                    &mut options.mode,
                    Range(SpecialSelection::LastCell),
                    "Última célula",
                );
                ranges.radio_value(&mut options.mode, SpecialMode::Blanks, "Em branco");
                ranges
                    .radio_value(
                        &mut options.mode,
                        SpecialMode::Differences(DifferenceAxis::Rows),
                        "Diferenças de linha",
                    )
                    .on_hover_text("Usa a coluna da célula ativa como referência em cada linha.");
                ranges
                    .radio_value(
                        &mut options.mode,
                        SpecialMode::Differences(DifferenceAxis::Columns),
                        "Diferenças de coluna",
                    )
                    .on_hover_text("Usa a linha da célula ativa como referência em cada coluna.");
                ranges
                    .radio_value(
                        &mut options.mode,
                        SpecialMode::Visible,
                        "Somente células visíveis",
                    )
                    .on_hover_text("Alt+;");
            });
            if self.special == Some(options) {
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            } else {
                self.error = None;
            }
            ui.horizontal(|ui| {
                close = ui.button("Cancelar").clicked();
                let button = ui.button("OK");
                if self.focus {
                    button.request_focus();
                    self.focus = false;
                }
                apply = button.clicked()
                    || ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
            });
        });
        self.special = Some(options);
        if close || modal.should_close() {
            Some(Action::Close)
        } else if apply {
            Some(Action::ApplySpecial(options))
        } else {
            None
        }
    }
}
