use super::{BlockEdit, Book, Cell, FormulaValue, GridRange, Result, WriteValue};
use crate::{
    book::{
        AdvancedFilterOptions, FormatPatch, LAST_COLUMN, LAST_ROW, Scenario, ScenarioInput,
        ScenarioValue,
    },
    formula_rows::GridTransform,
    xlsx_filter::{MAX_SCENARIO_INPUTS, ScenarioSet, scenario_address},
};
use ironcalc::base::{Model, cell::CellValue, types::SpillValue};
use std::{
    collections::{BTreeSet, HashSet},
    mem,
};

pub struct ScenarioEdit {
    sheet: u32,
    other: ScenarioSet,
    cells: Option<BlockEdit>,
}

impl ScenarioEdit {
    pub fn changed_table_view(&self) -> bool {
        self.cells
            .as_ref()
            .is_some_and(BlockEdit::changed_table_view)
    }

    pub fn swap(&mut self, book: &mut Book) {
        mem::swap(
            book.scenarios.entry(self.sheet).or_default(),
            &mut self.other,
        );
        if let Some(cells) = &mut self.cells {
            cells.swap(book);
        }
    }
}

pub(crate) struct ScenarioReport {
    pub(crate) name: String,
    pub(crate) source: u32,
    pub(crate) results: Vec<GridRange>,
    values: Vec<(i32, i32, FormulaValue)>,
    columns: i32,
    labels: Vec<i32>,
}

pub fn parse_scenario_cells(text: &str) -> Result<Vec<(i32, i32)>> {
    parse_references(text, MAX_SCENARIO_INPUTS, "Selecione até 32 células.")
}

pub fn parse_scenario_results(text: &str) -> Result<Vec<(i32, i32)>> {
    parse_references(
        text,
        LAST_ROW as usize - 6,
        "O resumo excede a altura da planilha.",
    )
}

fn parse_references(text: &str, limit: usize, limit_message: &str) -> Result<Vec<(i32, i32)>> {
    let mut references = Vec::new();
    let mut unique = HashSet::new();
    for part in text
        .split(|ch: char| ch == ',' || ch == ';' || ch.is_whitespace())
        .filter(|part| !part.is_empty())
    {
        let range = AdvancedFilterOptions::parse_range(part)
            .ok_or_else(|| format!("Referência inválida: {part}."))?;
        for row in range.top..=range.bottom {
            for column in range.left..=range.right {
                if unique.insert((row, column)) {
                    if references.len() == limit {
                        return Err(limit_message.into());
                    }
                    references.push((row, column));
                }
            }
        }
    }
    Ok(references)
}

fn validate_position(cell: (i32, i32)) -> Result<()> {
    GridRange::between(cell, cell).validate()
}

impl ScenarioSet {
    pub(in crate::book) fn remap(&self, sheet: u32, transform: &GridTransform<'_>) -> Option<Self> {
        let mut updated = Self {
            results: self
                .results
                .iter()
                .flat_map(|range| transform.map_validation_area(*range))
                .collect(),
            ..Self::default()
        };
        for (index, entry) in self.entries.iter().enumerate() {
            let mut new = entry.clone();
            new.inputs.retain_mut(|input| {
                let Some(cell) = transform.map_cell(sheet, input.cell.0, input.cell.1) else {
                    return false;
                };
                input.cell = cell;
                true
            });
            if new.inputs.is_empty() {
                continue;
            }
            updated.current = updated
                .current
                .or_else(|| (self.current == Some(index)).then_some(updated.entries.len()));
            updated.shown = updated
                .shown
                .or_else(|| (self.shown == Some(index)).then_some(updated.entries.len()));
            updated.entries.push(new);
        }
        (updated != *self).then_some(updated)
    }
}

fn remove_index(index: Option<usize>, removed: usize) -> Option<usize> {
    index
        .filter(|&index| index != removed)
        .map(|index| index - usize::from(index > removed))
}

fn scenario_write(value: ScenarioValue) -> WriteValue<'static> {
    match value {
        ScenarioValue::Blank => WriteValue::Input(String::new()),
        ScenarioValue::Number(value) => WriteValue::Calculated(FormulaValue::Number(value)),
        ScenarioValue::Boolean(value) => WriteValue::Calculated(FormulaValue::Boolean(value)),
        ScenarioValue::Text(value) => WriteValue::Calculated(FormulaValue::Text(value)),
    }
}

fn result_value(model: &Model<'_>, sheet: u32, cell: (i32, i32)) -> Result<Option<FormulaValue>> {
    let (row, column) = cell;
    let worksheet = model.workbook.worksheet(sheet)?;
    let error = match worksheet.cell(row, column).as_deref() {
        Some(
            Cell::ErrorCell { ei, .. }
            | Cell::SpillCell {
                v: SpillValue::Error(ei),
                ..
            }
            | Cell::CellFormula {
                v: FormulaValue::Error { ei, .. },
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Error { ei, .. },
                ..
            },
        ) => Some(ei.clone()),
        _ => None,
    };
    Ok(if let Some(error) = error {
        Some(FormulaValue::new_error(
            error,
            scenario_address(cell),
            "Valor do relatório".into(),
        ))
    } else {
        match model.get_cell_value_by_index(sheet, row, column)? {
            CellValue::Number(value) => Some(FormulaValue::Number(value)),
            CellValue::String(value) => Some(FormulaValue::Text(value)),
            CellValue::Boolean(value) => Some(FormulaValue::Boolean(value)),
            CellValue::None => None,
        }
    })
}

fn write_working_input(model: &mut Model<'_>, sheet: u32, input: &ScenarioInput) -> Result<()> {
    let (row, column) = input.cell;
    match &input.value {
        ScenarioValue::Blank => {
            let style = model.get_cell_style_index(sheet, row, column)?;
            model.workbook.worksheet_mut(sheet)?.sheet_data.set_cell(
                row,
                column,
                Cell::EmptyCell { s: style },
            );
            Ok(())
        }
        ScenarioValue::Number(value) => model.update_cell_with_number(sheet, row, column, *value),
        ScenarioValue::Boolean(value) => model.update_cell_with_bool(sheet, row, column, *value),
        ScenarioValue::Text(value) => model.update_cell_with_text(sheet, row, column, value),
    }
}

impl Book {
    pub fn scenarios(&self, sheet: u32) -> &[Scenario] {
        self.scenarios
            .get(&sheet)
            .map_or(&[], |set| set.entries.as_slice())
    }

    pub fn shown_scenario(&self, sheet: u32) -> Option<usize> {
        self.scenarios.get(&sheet)?.shown
    }

    pub fn selected_scenario(&self, sheet: u32) -> Option<usize> {
        self.scenarios.get(&sheet)?.current
    }

    pub fn scenario_result_references(&self, sheet: u32) -> String {
        self.scenarios.get(&sheet).map_or_else(String::new, |set| {
            set.results
                .iter()
                .map(|range| {
                    let first = scenario_address((range.top, range.left));
                    if range.top == range.bottom && range.left == range.right {
                        first
                    } else {
                        format!("{first}:{}", scenario_address((range.bottom, range.right)))
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    fn validate_scenario_cell(&self, sheet: u32, cell: (i32, i32)) -> Result<()> {
        validate_position(cell)?;
        let worksheet = self.workbook.worksheet(sheet)?;
        if worksheet.is_covered_cell(cell.0, cell.1)
            || worksheet.cell(cell.0, cell.1).is_some_and(|value| {
                value.has_formula() || matches!(value.as_ref(), Cell::SpillCell { .. })
            })
        {
            return Err(format!(
                "{} precisa ser uma célula de entrada sem fórmula ou mesclagem coberta.",
                scenario_address(cell)
            ));
        }
        Ok(())
    }

    pub fn scenario_input(&self, sheet: u32, cell: (i32, i32)) -> Result<ScenarioInput> {
        self.validate_scenario_cell(sheet, cell)?;
        let value = match self.get_cell_value_by_index(sheet, cell.0, cell.1)? {
            CellValue::None => ScenarioValue::Blank,
            CellValue::Number(value) => ScenarioValue::Number(value),
            CellValue::String(value) => ScenarioValue::Text(value),
            CellValue::Boolean(value) => ScenarioValue::Boolean(value),
        };
        let mut input = ScenarioInput::new(cell, value);
        let style = self.get_cell_style_index(sheet, cell.0, cell.1)?;
        input.number_format = self
            .workbook
            .styles
            .cell_xfs
            .get(style as usize)
            .and_then(|style| u32::try_from(style.num_fmt_id).ok())
            .filter(|&format| format != 0);
        Ok(input)
    }

    pub fn edit_scenario(
        &mut self,
        sheet: u32,
        index: Option<usize>,
        mut scenario: Scenario,
    ) -> Result<ScenarioEdit> {
        self.workbook.worksheet(sheet)?;
        scenario.name = scenario.name.trim().into();
        if scenario.name.is_empty()
            || scenario.name.encode_utf16().count() > 255
            || scenario.comment.encode_utf16().count() > 255
        {
            return Err("Informe um nome e use até 255 caracteres por nome e comentário.".into());
        }
        if !(1..=MAX_SCENARIO_INPUTS).contains(&scenario.inputs.len()) {
            return Err("Informe de 1 a 32 células de entrada.".into());
        }
        let key = scenario.name.to_lowercase();
        if self
            .scenarios(sheet)
            .iter()
            .enumerate()
            .any(|(i, entry)| Some(i) != index && entry.name.to_lowercase() == key)
        {
            return Err("Já existe um cenário com esse nome nesta aba.".into());
        }
        let mut cells = HashSet::new();
        for input in &mut scenario.inputs {
            self.validate_scenario_cell(sheet, input.cell)?;
            if !cells.insert(input.cell) {
                return Err("Cada endereço pode aparecer só uma vez no cenário.".into());
            }
            match &input.value {
                ScenarioValue::Number(number) if !number.is_finite() => {
                    return Err("Use valores numéricos finitos.".into());
                }
                ScenarioValue::Text(_) if input.value.encoded().encode_utf16().count() > 255 => {
                    return Err(
                        "O valor de texto ultrapassa o limite de 255 caracteres do XLSX.".into(),
                    );
                }
                _ => {}
            }
            if input.number_format.is_none() {
                input.number_format = self.scenario_input(sheet, input.cell)?.number_format;
            }
        }
        let set = self.scenarios.entry(sheet).or_default();
        let index = match index {
            Some(index) if index >= set.entries.len() => {
                return Err("O cenário selecionado não está disponível.".into());
            }
            Some(index) => index,
            None => set.entries.len(),
        };
        let old = set.clone();
        if index == set.entries.len() {
            set.entries.push(scenario);
        } else {
            set.entries[index] = scenario;
        }
        set.current = Some(index);
        Ok(ScenarioEdit {
            sheet,
            other: old,
            cells: None,
        })
    }

    pub fn delete_scenario(&mut self, sheet: u32, index: usize) -> Result<ScenarioEdit> {
        let set = self
            .scenarios
            .get_mut(&sheet)
            .filter(|set| index < set.entries.len())
            .ok_or("Selecione um cenário existente.")?;
        let old = set.clone();
        set.entries.remove(index);
        set.current = remove_index(set.current, index);
        set.shown = remove_index(set.shown, index);
        Ok(ScenarioEdit {
            sheet,
            other: old,
            cells: None,
        })
    }

    pub fn merge_scenarios(&mut self, sheet: u32, source: u32) -> Result<ScenarioEdit> {
        self.workbook.worksheet(sheet)?;
        if sheet == source {
            return Err("Selecione outra aba como origem dos cenários.".into());
        }
        let source = self.scenarios(source).to_vec();
        if source.is_empty() {
            return Err("A aba de origem precisa ter pelo menos um cenário.".into());
        }
        for scenario in &source {
            for item in &scenario.inputs {
                self.validate_scenario_cell(sheet, item.cell)?;
            }
        }
        let set = self.scenarios.entry(sheet).or_default();
        let old = set.clone();
        let mut names: HashSet<_> = set
            .entries
            .iter()
            .map(|item| item.name.to_lowercase())
            .collect();
        let first = set.entries.len();
        for mut entry in source {
            if !names.insert(entry.name.to_lowercase()) {
                let base = entry.name.clone();
                for number in 2.. {
                    let suffix = format!(" ({number})");
                    let prefix = base
                        .char_indices()
                        .scan(0, |length, (index, ch)| {
                            *length += ch.len_utf16();
                            Some((index, *length))
                        })
                        .find(|&(_, length)| length + suffix.len() > 255)
                        .map_or(base.len(), |(index, _)| index);
                    let name = format!("{}{suffix}", &base[..prefix]);
                    if names.insert(name.to_lowercase()) {
                        entry.name = name;
                        break;
                    }
                }
            }
            set.entries.push(entry);
        }
        set.current = Some(first);
        Ok(ScenarioEdit {
            sheet,
            other: old,
            cells: None,
        })
    }

    pub fn show_scenario(&mut self, sheet: u32, index: usize) -> Result<ScenarioEdit> {
        let item = self
            .scenarios(sheet)
            .get(index)
            .ok_or("Selecione um cenário existente.")?;
        for entry in &item.inputs {
            self.validate_scenario_cell(sheet, entry.cell)?;
        }
        let inputs = item.inputs.clone();
        let writes = inputs
            .into_iter()
            .map(|input| (input.cell.0, input.cell.1, scenario_write(input.value)));
        let cells = self.write_block(sheet, writes, &[], &[])?;
        let set = self.scenarios.get_mut(&sheet).expect("scenario set");
        let old = set.clone();
        set.current = Some(index);
        set.shown = Some(index);
        Ok(ScenarioEdit {
            sheet,
            other: old,
            cells: Some(cells),
        })
    }

    pub(in crate::book) fn build_scenario_report(
        &self,
        sheet: u32,
        results: &[(i32, i32)],
    ) -> Result<ScenarioReport> {
        let entries = self.scenarios(sheet);
        if entries.is_empty() {
            return Err("Crie um cenário antes de gerar o resumo.".into());
        }
        let mut inputs = BTreeSet::new();
        for scenario in entries {
            for item in &scenario.inputs {
                self.validate_scenario_cell(sheet, item.cell)?;
                inputs.insert(item.cell);
            }
        }
        for &cell in results {
            validate_position(cell)?;
        }
        let columns = entries.len() as i32 + 2;
        if columns > LAST_COLUMN || inputs.len() + results.len() + 6 > LAST_ROW as usize {
            return Err("O resumo excede os limites da planilha.".into());
        }
        let language = self.get_language();
        let mut working = Model::from_workbook(self.workbook.clone(), &language)?;
        working.set_worksheet_filter_intervals(crate::book::worksheet_filter_intervals(
            &self.saved_filters,
        ));
        working.evaluate();
        let mut values = vec![
            (1, 1, FormulaValue::Text("Resumo de Cenários".into())),
            (2, 1, FormulaValue::Text("Célula".into())),
            (2, 2, FormulaValue::Text("Valores atuais".into())),
            (3, 1, FormulaValue::Text("Células variáveis".into())),
        ];
        let mut labels = vec![3];
        let mut rows = Vec::new();
        let mut row = 4;
        for cell in inputs {
            values.push((row, 1, FormulaValue::Text(scenario_address(cell))));
            rows.push((row, cell));
            row += 1;
        }
        if !results.is_empty() {
            labels.push(row);
            values.push((row, 1, FormulaValue::Text("Células de resultado".into())));
            row += 1;
            for &cell in results {
                values.push((row, 1, FormulaValue::Text(scenario_address(cell))));
                rows.push((row, cell));
                row += 1;
            }
        }
        for &(row, cell) in &rows {
            if let Some(value) = result_value(&working, sheet, cell)? {
                values.push((row, 2, value));
            }
        }
        let mut previous: Vec<((i32, i32), Option<Cell>)> = Vec::new();
        for (index, scenario) in entries.iter().enumerate() {
            let column = index as i32 + 3;
            let data = &mut working.workbook.worksheet_mut(sheet)?.sheet_data;
            for ((row, column), original) in previous.drain(..) {
                if let Some(original) = original {
                    data.set_cell(row, column, original);
                } else {
                    data.remove_cell(row, column);
                }
            }
            for entry in &scenario.inputs {
                let original = working
                    .workbook
                    .worksheet(sheet)?
                    .cell(entry.cell.0, entry.cell.1)
                    .map(|value| value.into_owned());
                previous.push((entry.cell, original));
                write_working_input(&mut working, sheet, entry)?;
            }
            working.evaluate();
            values.push((2, column, FormulaValue::Text(scenario.name.clone())));
            for &(row, cell) in &rows {
                if let Some(value) = result_value(&working, sheet, cell)? {
                    values.push((row, column, value));
                }
            }
        }
        let taken: HashSet<_> = self
            .workbook
            .worksheets
            .iter()
            .map(|sheet| sheet.name.to_lowercase())
            .collect();
        let name = if !taken.contains("resumo de cenários") {
            "Resumo de Cenários".into()
        } else {
            (2..)
                .map(|suffix| format!("Resumo de Cenários ({suffix})"))
                .find(|name| !taken.contains(&name.to_lowercase()))
                .expect("unused summary sheet name")
        };
        Ok(ScenarioReport {
            name,
            source: sheet,
            results: results
                .iter()
                .map(|&cell| GridRange::between(cell, cell))
                .collect(),
            values,
            columns,
            labels,
        })
    }

    pub(in crate::book) fn fill_scenario_report(
        &mut self,
        sheet: u32,
        report: &ScenarioReport,
    ) -> Result<()> {
        self.write_block(
            sheet,
            report
                .values
                .iter()
                .cloned()
                .map(|(row, column, value)| (row, column, WriteValue::Calculated(value))),
            &[],
            &[],
        )?;
        self.model.set_column_width(sheet, 1, 190.)?;
        for column in 2..=report.columns {
            self.model.set_column_width(sheet, column, 144.)?;
        }
        for row in [1, 2].into_iter().chain(report.labels.iter().copied()) {
            let headline = row == 1;
            let patch = FormatPatch {
                bold: Some(true),
                fill: Some(if headline { "#195B47" } else { "#E7EEE9" }.into()),
                text_color: headline.then(|| "#FFFFFF".into()),
                ..FormatPatch::default()
            };
            self.format_grid(
                sheet,
                GridRange::between((row, 1), (row, report.columns)),
                &patch,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{TabAction, blank, insertion, open, save};
    use std::{fs::File, io::Read};

    fn sample() -> Book {
        let mut book = blank();
        book.paste_text(0, (2, 2), "100\n30\n=B2-B3").unwrap();
        book
    }

    fn scenario(name: &str, values: &[(i32, f64)]) -> Scenario {
        Scenario::new(
            name.into(),
            values
                .iter()
                .map(|&(row, value)| ScenarioInput::new((row, 2), ScenarioValue::Number(value)))
                .collect(),
        )
    }

    #[test]
    fn scenarios_write_native_xlsx_and_apply_typed_values_with_undo() {
        let mut book = sample();
        book.paste_text(0, (5, 2), "Texto\n12\nManter").unwrap();
        let mut draft = scenario("Melhor & cedo", &[(2, 150.), (3, 50.)]);
        draft.comment = "Linha 1\nLinha 2 & _x000A_\tOlá".into();
        draft.inputs.extend([
            ScenarioInput::new((5, 2), ScenarioValue::Text("001".into())),
            ScenarioInput::new((6, 2), ScenarioValue::Boolean(true)),
            ScenarioInput::new((7, 2), ScenarioValue::Blank),
        ]);
        book.edit_scenario(0, None, draft.clone()).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 2).unwrap(),
            CellValue::Number(70.)
        );
        let mut edit = book.show_scenario(0, 0).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 2).unwrap(),
            CellValue::Number(100.)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 5, 2).unwrap(),
            CellValue::String("001".into())
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 6, 2).unwrap(),
            CellValue::Boolean(true)
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 7, 2).unwrap(),
            CellValue::None
        );
        edit.swap(&mut book);
        assert_eq!(book.shown_scenario(0), None);
        assert_eq!(
            book.get_cell_value_by_index(0, 7, 2).unwrap(),
            CellValue::String("Manter".into())
        );
        edit.swap(&mut book);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cenarios.xlsx");
        save(&book, &path).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        archive
            .by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(
            xml.contains(r#"</sheetData><scenarios current="0" show="0">"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<inputCells r="B2" val="150"/>"#));
        let (book, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(book.scenarios(0), &[draft]);
        assert_eq!(book.shown_scenario(0), Some(0));
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 2).unwrap(),
            CellValue::Number(100.)
        );
    }

    #[test]
    fn summary_compares_against_current_values_without_leaking_one_scenario_into_another() {
        let mut book = sample();
        book.edit_scenario(0, None, scenario("Receita", &[(2, 150.)]))
            .unwrap();
        book.edit_scenario(0, None, scenario("Custos", &[(3, 50.)]))
            .unwrap();
        let mut edit = book.edit_scenario_summary(0, &[(4, 2)]).unwrap();
        assert_eq!(book.active_tab(), 1);
        assert_eq!(book.scenario_result_references(0), "B4");
        assert_eq!(book.get_formatted_cell_value(1, 2, 3).unwrap(), "Receita");
        let values = (2..=4)
            .map(|col| book.get_cell_value_by_index(1, 7, col).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            [
                CellValue::Number(70.),
                CellValue::Number(120.),
                CellValue::Number(50.)
            ]
        );
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 2).unwrap(),
            CellValue::Number(70.)
        );
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets.len(), 1);
        assert!(book.scenario_result_references(0).is_empty());
        assert_eq!(book.active_tab(), 0);
        edit.swap(&mut book).unwrap();
        assert_eq!(book.active_tab(), 1);
        assert_eq!(
            book.get_cell_value_by_index(1, 7, 4).unwrap(),
            CellValue::Number(50.)
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("resumo.xlsx");
        save(&book, &path).unwrap();
        let (reopened, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(reopened.scenario_result_references(0), "B4");
        assert_eq!(
            reopened.get_cell_value_by_index(1, 7, 4).unwrap(),
            CellValue::Number(50.)
        );
    }

    #[test]
    fn scenario_locations_follow_rows_tabs_and_merge_with_stable_names() {
        assert_eq!(
            parse_scenario_cells("$b$2:B3, B2; F7").unwrap(),
            [(2, 2), (3, 2), (7, 6)]
        );
        assert!(parse_scenario_cells("A1:A33").is_err());
        assert_eq!(parse_scenario_results("A1:A33").unwrap().len(), 33);
        let mut book = sample();
        book.edit_scenario(0, None, scenario("Base", &[(2, 100.)]))
            .unwrap();
        let mut rows = insertion(&book, 0, 2, 2).unwrap();
        rows.swap(&mut book).unwrap();
        assert_eq!(book.scenarios(0)[0].inputs[0].cell, (3, 2));
        rows.swap(&mut book).unwrap();
        assert_eq!(book.scenarios(0)[0].inputs[0].cell, (2, 2));
        book.edit_tab(TabAction::Duplicate { sheet: 0 }).unwrap();
        book.edit_scenario(1, Some(0), scenario("base", &[(2, 200.)]))
            .unwrap();
        let mut merged = book.merge_scenarios(0, 1).unwrap();
        assert_eq!(book.scenarios(0)[1].name, "base (2)");
        merged.swap(&mut book);
        assert_eq!(book.scenarios(0).len(), 1);
        book.edit_tab(TabAction::Move { sheet: 0, to: 1 }).unwrap();
        assert_eq!(book.scenarios(1)[0].name, "Base");
        let mut deleted = book.delete_scenario(1, 0).unwrap();
        assert!(book.scenarios(1).is_empty());
        deleted.swap(&mut book);
        assert_eq!(book.scenarios(1)[0].name, "Base");
    }
}
