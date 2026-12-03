use super::{Book, GridRange, Result, TabStripView, clipboard::ScenarioReport};
use ironcalc::base::{
    Model,
    expressions::parser::new_parser_english,
    types::{Color, SheetState},
};
use serde::Deserialize;
use std::{collections::HashMap, mem, sync::Arc};

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum TabAction {
    Rename { sheet: u32, name: String },
    SetColor { sheet: u32, color: Color },
    Move { sheet: u32, to: u32 },
    Duplicate { sheet: u32 },
    Hide { sheet: u32 },
    Unhide { sheet: u32 },
}

#[derive(Clone)]
enum TabChange {
    Rename(u32, String),
    Color(u32, Color),
    Move(u32, u32),
    Visibility(u32, SheetState),
    Duplicate(u32, String),
    RemoveDuplicate(u32),
    CreateScenarioSummary(Arc<ScenarioReport>),
    RemoveScenarioSummary(u32, Arc<ScenarioReport>, Vec<GridRange>),
}

pub struct TabEdit {
    inverse: TabChange,
    other_active: u32,
}

impl TabEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        self.inverse = book.apply_tab_change(self.inverse.clone())?;
        mem::swap(&mut self.other_active, &mut book.active_tab);
        Ok(())
    }
}

pub(super) fn first_visible_tab(model: &Model) -> u32 {
    model
        .workbook
        .worksheets
        .iter()
        .position(|sheet| sheet.state == SheetState::Visible)
        .unwrap_or(0) as u32
}

impl Book {
    pub fn tab_strip_view(&self) -> TabStripView {
        self.tab_strip_view
    }

    pub fn set_tab_strip_view(&mut self, view: TabStripView) {
        self.tab_strip_view = TabStripView {
            ratio: view.ratio.min(1000),
            ..view
        };
    }

    pub fn active_tab(&self) -> u32 {
        if self
            .workbook
            .worksheet(self.active_tab)
            .is_ok_and(|sheet| sheet.state == SheetState::Visible)
        {
            self.active_tab
        } else {
            first_visible_tab(self)
        }
    }

    pub fn activate_tab(&mut self, sheet: u32) -> Result<()> {
        if self.workbook.worksheet(sheet)?.state != SheetState::Visible {
            return Err("A planilha está oculta.".into());
        }
        self.active_tab = sheet;
        Ok(())
    }

    pub fn edit_tab(&mut self, action: TabAction) -> Result<Option<TabEdit>> {
        let previous = self.active_tab();
        let (change, next) = match action {
            TabAction::Rename { sheet, name } => {
                if self.workbook.worksheet(sheet)?.name == name {
                    return Ok(None);
                }
                self.validate_tab_name(sheet, &name)?;
                (TabChange::Rename(sheet, name), previous)
            }
            TabAction::SetColor { sheet, color } => {
                let color = match color {
                    Color::Rgb(rgb) => Color::from_rgb(&rgb.to_ascii_uppercase())
                        .map_err(|_| "Escolha uma cor RGB válida para a guia.")?,
                    Color::Theme(index, tint)
                        if !(0..=11).contains(&index) || !(-1.0..=1.0).contains(&tint) =>
                    {
                        return Err("Escolha uma cor válida do tema para a guia.".into());
                    }
                    other => other,
                };
                if self.workbook.worksheet(sheet)?.color == color {
                    return Ok(None);
                }
                (TabChange::Color(sheet, color), previous)
            }
            TabAction::Move { sheet, to } => {
                if self.workbook.worksheet(sheet)?.state != SheetState::Visible {
                    return Err("Reexiba a planilha antes de movê-la.".into());
                }
                self.workbook.worksheet(to)?;
                if sheet == to {
                    return Ok(None);
                }
                (TabChange::Move(sheet, to), to)
            }
            TabAction::Duplicate { sheet } => {
                let source = self.workbook.worksheet(sheet)?;
                if source.state != SheetState::Visible {
                    return Err("Reexiba a planilha antes de duplicá-la.".into());
                }
                if self
                    .workbook
                    .tables
                    .values()
                    .any(|table| table.sheet_name == source.name)
                {
                    return Err("Duplicar uma aba com tabelas requer suporte às referências da tabela copiada.".into());
                }
                (
                    TabChange::Duplicate(sheet, self.duplicate_tab_name(&source.name)),
                    sheet + 1,
                )
            }
            TabAction::Hide { sheet } => {
                if self.workbook.worksheet(sheet)?.state != SheetState::Visible {
                    return Ok(None);
                }
                let count = self.workbook.worksheets.len() as u32;
                let neighbor = (sheet + 1..count)
                    .chain((0..sheet).rev())
                    .find(|&index| {
                        self.workbook.worksheets[index as usize].state == SheetState::Visible
                    })
                    .ok_or("A pasta precisa ter pelo menos uma planilha visível.")?;
                let next = if previous == sheet {
                    neighbor
                } else {
                    previous
                };
                (TabChange::Visibility(sheet, SheetState::Hidden), next)
            }
            TabAction::Unhide { sheet } => {
                match self.workbook.worksheet(sheet)?.state {
                    SheetState::Visible => return Ok(None),
                    SheetState::VeryHidden => {
                        return Err(
                            "Essa planilha foi marcada como muito oculta no arquivo.".into()
                        );
                    }
                    SheetState::Hidden => {}
                }
                (TabChange::Visibility(sheet, SheetState::Visible), previous)
            }
        };
        let inverse = self.apply_tab_change(change)?;
        self.active_tab = next;
        Ok(Some(TabEdit {
            inverse,
            other_active: previous,
        }))
    }

    pub fn edit_scenario_summary(&mut self, sheet: u32, results: &[(i32, i32)]) -> Result<TabEdit> {
        let previous = self.active_tab();
        let next = self.workbook.worksheets.len() as u32;
        let report = Arc::new(self.build_scenario_report(sheet, results)?);
        let inverse = self.apply_tab_change(TabChange::CreateScenarioSummary(report))?;
        self.active_tab = next;
        Ok(TabEdit {
            inverse,
            other_active: previous,
        })
    }

    pub(super) fn validate_tab_name(&self, sheet: u32, name: &str) -> Result<()> {
        if name.is_empty() || name.encode_utf16().count() > 31 {
            return Err("O nome deve ter de 1 a 31 caracteres.".into());
        }
        if name.starts_with('\'')
            || name.ends_with('\'')
            || name.contains(['\\', '/', '*', '?', ':', '[', ']'])
            || name
                .chars()
                .any(|c| c < ' ' && !matches!(c, '\t' | '\n' | '\r'))
        {
            return Err("O nome contém caracteres inválidos para uma aba.".into());
        }
        let folded = name.to_uppercase();
        if folded == "HISTÓRICO" {
            return Err("Histórico é um nome reservado pelo Excel.".into());
        }
        if self
            .workbook
            .worksheets
            .iter()
            .enumerate()
            .any(|(index, other)| index as u32 != sheet && other.name.to_uppercase() == folded)
        {
            return Err("Já existe uma planilha com esse nome.".into());
        }
        Ok(())
    }

    fn duplicate_tab_name(&self, source: &str) -> String {
        let stem = source
            .strip_suffix(')')
            .and_then(|name| name.rsplit_once(" ("))
            .filter(|(_, ordinal)| ordinal.parse::<u32>().is_ok_and(|n| n >= 2))
            .map_or(source, |(stem, _)| stem);
        (2..)
            .map(|index| {
                let suffix = format!(" ({index})");
                let mut remaining = 31 - suffix.len();
                let stem: String = stem
                    .chars()
                    .filter(|&c| c >= ' ' || matches!(c, '\t' | '\n' | '\r'))
                    .take_while(|c| {
                        if let Some(rest) = remaining.checked_sub(c.len_utf16()) {
                            remaining = rest;
                            true
                        } else {
                            false
                        }
                    })
                    .collect();
                format!("{stem}{suffix}")
            })
            .find(|name| self.validate_tab_name(u32::MAX, name).is_ok())
            .expect("Excel's sheet limit is smaller than the suffix space")
    }

    fn apply_tab_change(&mut self, change: TabChange) -> Result<TabChange> {
        Ok(match change {
            TabChange::Rename(sheet, name) => {
                let old = self.rename_tab(sheet, &name)?;
                TabChange::Rename(sheet, old)
            }
            TabChange::Color(sheet, color) => {
                let old = mem::replace(&mut self.workbook.worksheet_mut(sheet)?.color, color);
                TabChange::Color(sheet, old)
            }
            TabChange::Move(from, to) => {
                self.model.move_sheet(from, to)?;
                self.remap_tab_parts(|index| match index {
                    i if i == from => Some(to),
                    i if from < i && i <= to => Some(i - 1),
                    i if to <= i && i < from => Some(i + 1),
                    i => Some(i),
                });
                TabChange::Move(to, from)
            }
            TabChange::Visibility(sheet, state) => {
                let old = mem::replace(&mut self.workbook.worksheet_mut(sheet)?.state, state);
                TabChange::Visibility(sheet, old)
            }
            TabChange::Duplicate(source, name) => {
                let source_name = self.workbook.worksheet(source)?.name.clone();
                let mut validations = self.data_validations.get(&source).cloned();
                if let Some(rules) = &mut validations {
                    rules.renamed(&source_name, &name);
                    if rules.has_formulas() {
                        let mut parser = new_parser_english(
                            self.workbook.get_worksheet_names(),
                            self.workbook.get_defined_names_with_scope(),
                            self.workbook.tables.clone(),
                        );
                        rules.renamed_formulas(&source_name, source, &name, &mut parser)?;
                    }
                }
                let (temporary, index) = self.model.duplicate_sheet(source)?;
                if temporary != name {
                    self.rename_tab(index, &name)?;
                }
                let filter = self.saved_filters.get(&source).cloned();
                let sort = self.saved_sorts.get(&source).cloned();
                let print_layout = self.print_layouts.get(&source).cloned();
                let scenarios = self.scenarios.get(&source).cloned();
                let watches = self.watched_cells.get(&source).cloned();
                let ignored_errors = self.ignored_errors.get(&source).cloned();
                let zoom = self.sheet_zoom(source);
                let position = self.sheet_position(source);
                let view_options = self.view_options.get(&source).copied();
                self.remap_tab_parts(|i| Some(if i >= index { i + 1 } else { i }));
                if let Some(filter) = filter {
                    self.saved_filters.insert(index, filter);
                }
                if let Some(sort) = sort {
                    self.saved_sorts.insert(index, sort);
                }
                if let Some(print_layout) = print_layout {
                    self.print_layouts.insert(index, print_layout);
                }
                if let Some(validations) = validations {
                    self.data_validations.insert(index, validations);
                }
                if let Some(scenarios) = scenarios {
                    self.scenarios.insert(index, scenarios);
                }
                if let Some(watches) = watches {
                    self.watched_cells.insert(index, watches);
                }
                if let Some(errors) = ignored_errors {
                    self.ignored_errors.insert(index, errors);
                }
                self.set_sheet_zoom(index, zoom)?;
                if let Some(options) = view_options {
                    self.view_options.insert(index, options);
                }
                if let Some(position) = position {
                    self.set_sheet_position(index, position)?;
                }
                TabChange::RemoveDuplicate(index)
            }
            TabChange::RemoveDuplicate(index) => {
                let sheet = self.workbook.worksheet(index)?;
                let id = sheet.sheet_id;
                let name = sheet.name.clone();
                self.workbook
                    .defined_names
                    .retain(|item| item.sheet_id != Some(id));
                self.model.delete_sheet(index)?;
                self.remap_tab_parts(|i| match i.cmp(&index) {
                    std::cmp::Ordering::Less => Some(i),
                    std::cmp::Ordering::Equal => None,
                    std::cmp::Ordering::Greater => Some(i - 1),
                });
                TabChange::Duplicate(index - 1, name)
            }
            TabChange::CreateScenarioSummary(report) => {
                let index = self.workbook.worksheets.len() as u32;
                if !self.scenarios.contains_key(&report.source) {
                    return Err("Os cenários de origem do resumo foram removidos.".into());
                }
                self.model.add_sheet(&report.name)?;
                if let Err(error) = self.fill_scenario_report(index, &report) {
                    self.model.delete_sheet(index)?;
                    self.evaluate();
                    return Err(error);
                }
                let set = self
                    .scenarios
                    .get_mut(&report.source)
                    .expect("scenario summary source");
                let previous = mem::replace(&mut set.results, report.results.clone());
                TabChange::RemoveScenarioSummary(index, report, previous)
            }
            TabChange::RemoveScenarioSummary(index, report, previous) => {
                if self.workbook.worksheet(index)?.name != report.name {
                    return Err("A aba de resumo mudou desde que foi criada.".into());
                }
                self.model.delete_sheet(index)?;
                if let Some(set) = self.scenarios.get_mut(&report.source) {
                    set.results = previous;
                }
                self.remap_tab_parts(|i| match i.cmp(&index) {
                    std::cmp::Ordering::Less => Some(i),
                    std::cmp::Ordering::Equal => None,
                    std::cmp::Ordering::Greater => Some(i - 1),
                });
                self.evaluate();
                TabChange::CreateScenarioSummary(report)
            }
        })
    }

    fn rename_tab(&mut self, sheet: u32, name: &str) -> Result<String> {
        let old = self.workbook.worksheet(sheet)?.name.clone();
        let mut updated = Vec::new();
        if self
            .data_validations
            .values()
            .any(|rules| rules.has_formulas())
        {
            let mut parser = new_parser_english(
                self.workbook.get_worksheet_names(),
                self.workbook.get_defined_names_with_scope(),
                self.workbook.tables.clone(),
            );
            for (&index, rules) in self
                .data_validations
                .iter()
                .filter(|(_, rules)| rules.has_formulas())
            {
                let mut rules = rules.clone();
                rules.renamed_formulas(
                    &self.workbook.worksheet(index)?.name,
                    sheet,
                    name,
                    &mut parser,
                )?;
                updated.push((index, rules));
            }
        }
        self.model.rename_sheet_by_index(sheet, name)?;
        self.data_validations.extend(updated);
        for rules in self.data_validations.values_mut() {
            rules.renamed(&old, name);
        }
        let mut has_tables = false;
        for table in self
            .workbook
            .tables
            .values_mut()
            .filter(|table| table.sheet_name == old)
        {
            table.sheet_name = name.into();
            has_tables = true;
        }
        if has_tables {
            self.refresh_table_parser();
        }
        Ok(old)
    }

    pub(super) fn remap_tab_parts(&mut self, map: impl Fn(u32) -> Option<u32>) {
        fn remap<T>(parts: &mut HashMap<u32, T>, map: impl Fn(u32) -> Option<u32>) {
            *parts = mem::take(parts)
                .into_iter()
                .filter_map(|(index, part)| map(index).map(|index| (index, part)))
                .collect();
        }
        remap(&mut self.saved_filters, &map);
        remap(&mut self.saved_sorts, &map);
        remap(&mut self.print_layouts, &map);
        remap(&mut self.zoom_scales, &map);
        remap(&mut self.sheet_positions, &map);
        remap(&mut self.scenarios, &map);
        remap(&mut self.watched_cells, &map);
        remap(&mut self.ignored_errors, &map);
        remap(&mut self.view_options, &map);
        remap(&mut self.data_validations, map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{GridRange, SheetPosition, blank, open, save};

    #[test]
    fn tab_colors_survive_history_and_xlsx_export_with_filters() {
        let mut book = blank();
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("cor.xlsx");
        let rgb = Color::Rgb("#387BC2".into());
        let theme = Color::Theme(5, -0.25);
        let mut color_edit = book
            .edit_tab(TabAction::SetColor {
                sheet: 0,
                color: rgb.clone(),
            })
            .unwrap()
            .unwrap();
        color_edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets[0].color, Color::None);
        color_edit.swap(&mut book).unwrap();
        save(&book, &plain).unwrap();
        let (mut book, limits) = open(&plain).unwrap();
        assert!(limits.is_empty());
        assert_eq!(book.workbook.worksheets[0].color, rgb);

        book.add_sheet("Resumo").unwrap();
        book.edit_tab(TabAction::SetColor {
            sheet: 1,
            color: theme.clone(),
        })
        .unwrap();
        assert_eq!(book.active_tab(), 0);
        book.edit_tab(TabAction::Duplicate { sheet: 1 }).unwrap();
        assert_eq!(book.workbook.worksheets[2].color, theme);
        book.paste_text(2, (1, 1), "ID\tStatus\n1\tSIM\n2\tNÃO")
            .unwrap();
        book.edit_toggle_range_auto_filter(2, GridRange::between((1, 1), (3, 2)))
            .unwrap();
        book.edit_filter_by_cell(2, 2, 2).unwrap();
        book.edit_tab(TabAction::SetColor {
            sheet: 1,
            color: Color::None,
        })
        .unwrap();
        let filtered = dir.path().join("cor-e-filtro.xlsx");
        save(&book, &filtered).unwrap();
        let (reopened, limits) = open(&filtered).unwrap();
        assert!(limits.is_empty());
        assert_eq!(reopened.workbook.worksheets[0].color, rgb);
        assert_eq!(reopened.workbook.worksheets[1].color, Color::None);
        assert_eq!(reopened.workbook.worksheets[2].color, theme);
        assert_eq!(reopened.saved_view(2).unwrap().1, [2]);
    }

    #[test]
    fn worksheet_view_settings_follow_a_moved_or_duplicated_tab_through_save() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.set_sheet_zoom(0, 140).unwrap();
        book.set_sheet_zoom(1, 75).unwrap();
        let position = SheetPosition {
            active: (30, 15),
            range: GridRange::between((29, 13), (33, 17)),
            top_left: (28, 12),
        };
        book.set_sheet_position(1, position).unwrap();
        book.workbook.worksheet_mut(1).unwrap().frozen_rows = 4;
        book.workbook.worksheet_mut(1).unwrap().frozen_columns = 2;
        book.set_show_grid_lines(1, false).unwrap();
        book.set_sheet_headings(1, false).unwrap();
        book.set_sheet_show_formulas(1, true).unwrap();
        book.edit_tab(TabAction::Move { sheet: 1, to: 0 }).unwrap();
        let mut duplicate = book
            .edit_tab(TabAction::Duplicate { sheet: 0 })
            .unwrap()
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                (book.sheet_zoom(0), book.sheet_zoom(1), book.sheet_zoom(2)),
                (75, 75, 140)
            );
            assert!(book.sheet_shows_formulas(0) && book.sheet_shows_formulas(1));
            assert!(!book.sheet_shows_formulas(2));
            duplicate.swap(&mut book).unwrap();
            assert_eq!(book.sheet_zoom(1), 140);
            assert!(book.sheet_headings(1));
            assert!(!book.sheet_shows_formulas(1));
            assert_eq!(book.sheet_position(1), None);
            duplicate.swap(&mut book).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("exibicao.xlsx");
        save(&book, &path).unwrap();
        let (book, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(
            (book.sheet_zoom(0), book.sheet_zoom(1), book.sheet_zoom(2)),
            (75, 75, 140)
        );
        assert!(!book.workbook.worksheet(0).unwrap().show_grid_lines);
        assert!(!book.workbook.worksheet(1).unwrap().show_grid_lines);
        assert!(book.workbook.worksheet(2).unwrap().show_grid_lines);
        assert!(!book.sheet_headings(0));
        assert!(!book.sheet_headings(1));
        assert!(book.sheet_headings(2));
        assert!(book.sheet_shows_formulas(0) && book.sheet_shows_formulas(1));
        assert!(!book.sheet_shows_formulas(2));
        assert_eq!(book.sheet_position(0), Some(position));
        assert_eq!(book.sheet_position(1), Some(position));
    }

    #[test]
    fn saves_and_reopens_the_active_tab_and_both_hidden_states() {
        let mut book = blank();
        book.add_sheet("Ativa").unwrap();
        book.add_sheet("Oculta").unwrap();
        book.add_sheet("Interna").unwrap();
        book.update_cell_with_number(1, 3, 2, 47.).unwrap();
        book.activate_tab(1).unwrap();
        book.edit_tab(TabAction::Hide { sheet: 2 }).unwrap();
        book.set_sheet_state(3, SheetState::VeryHidden).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abas.xlsx");
        save(&book, &path).unwrap();
        let (mut book, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty());
        assert_eq!(book.active_tab(), 1);
        assert_eq!(book.get_formatted_cell_value(1, 3, 2).unwrap(), "47");
        assert_eq!(book.workbook.worksheets[2].state, SheetState::Hidden);
        assert_eq!(book.workbook.worksheets[3].state, SheetState::VeryHidden);
        assert!(book.edit_tab(TabAction::Unhide { sheet: 3 }).is_err());
    }
}
