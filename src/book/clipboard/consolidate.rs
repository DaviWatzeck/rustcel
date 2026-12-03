use super::{BlockEdit, Book, Cell, FormulaValue, GridRange, Result, WriteValue};
use ironcalc::base::{
    Function,
    expressions::{
        parser::{Node, stringify::to_localized_string},
        types::{CellReferenceIndex, CellReferenceRC},
    },
    language::get_language,
    locale::get_locale,
};
use std::collections::{BTreeMap, HashMap, HashSet, btree_map::Entry};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConsolidationFunction {
    #[default]
    Sum,
    Count,
    Average,
    Maximum,
    Minimum,
    Product,
    CountNumbers,
    SampleDeviation,
    PopulationDeviation,
    SampleVariance,
    PopulationVariance,
}

impl ConsolidationFunction {
    pub const ALL: [Self; 11] = [
        Self::Sum,
        Self::Count,
        Self::Average,
        Self::Maximum,
        Self::Minimum,
        Self::Product,
        Self::CountNumbers,
        Self::SampleDeviation,
        Self::PopulationDeviation,
        Self::SampleVariance,
        Self::PopulationVariance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sum => "Soma",
            Self::Count => "Contagem",
            Self::Average => "Média",
            Self::Maximum => "Máximo",
            Self::Minimum => "Mínimo",
            Self::Product => "Produto",
            Self::CountNumbers => "Contar números",
            Self::SampleDeviation => "Desvio padrão amostral",
            Self::PopulationDeviation => "Desvio padrão populacional",
            Self::SampleVariance => "Variância amostral",
            Self::PopulationVariance => "Variância populacional",
        }
    }

    fn formula(self) -> Function {
        match self {
            Self::Sum => Function::Sum,
            Self::Count => Function::Counta,
            Self::Average => Function::Average,
            Self::Maximum => Function::Max,
            Self::Minimum => Function::Min,
            Self::Product => Function::Product,
            Self::CountNumbers => Function::Count,
            Self::SampleDeviation => Function::Stdev,
            Self::PopulationDeviation => Function::StDevPCompat,
            Self::SampleVariance => Function::VarCompat,
            Self::PopulationVariance => Function::VarPCompat,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsolidationSource {
    pub sheet: u32,
    pub range: GridRange,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ConsolidationOptions {
    pub function: ConsolidationFunction,
    pub top_labels: bool,
    pub left_labels: bool,
    pub link_sources: bool,
}

enum Output {
    Value(FormulaValue),
    Formula(String),
    Clear,
}

pub struct ConsolidationPlan {
    sheet: u32,
    pub area: GridRange,
    pub overwrites: usize,
    cells: BTreeMap<(i32, i32), Output>,
}

#[derive(Default)]
struct Categories {
    indices: HashMap<String, i32>,
    names: Vec<String>,
}

impl Categories {
    fn index(&mut self, text: String) -> Option<i32> {
        if text.is_empty() {
            return None;
        }
        let index = *self.indices.entry(text.to_lowercase()).or_insert_with(|| {
            self.names.push(text);
            self.names.len() as i32 - 1
        });
        Some(index)
    }
}

type Locations = BTreeMap<(i32, i32), Vec<CellReferenceIndex>>;

enum LinkedAxis {
    Position { first: i32, last: i32 },
    Labels(HashMap<i32, Vec<i32>>),
}

impl LinkedAxis {
    fn new(first: i32, last: i32, labelled: bool, indices: &[Option<i32>]) -> Self {
        if !labelled {
            return Self::Position { first, last };
        }
        let mut coordinates = HashMap::<i32, Vec<i32>>::new();
        for (offset, index) in indices.iter().enumerate() {
            if let Some(index) = index {
                coordinates
                    .entry(*index)
                    .or_default()
                    .push(first + offset as i32);
            }
        }
        Self::Labels(coordinates)
    }

    fn coordinates(&self, index: i32) -> impl Iterator<Item = i32> + '_ {
        let (position, labels) = match self {
            Self::Position { first, last } => {
                let position = first + index;
                ((position <= *last).then_some(position), &[][..])
            }
            Self::Labels(map) => (None, map.get(&index).map_or(&[][..], Vec::as_slice)),
        };
        position.into_iter().chain(labels.iter().copied())
    }
}

impl Book {
    pub fn plan_consolidation(
        &mut self,
        sheet: u32,
        at: (i32, i32),
        sources: &[ConsolidationSource],
        options: ConsolidationOptions,
    ) -> Result<ConsolidationPlan> {
        let dest_name = self.workbook.worksheet(sheet)?.name.clone();
        GridRange::between(at, at).validate()?;
        if sources.is_empty() {
            return Err("Adicione pelo menos um intervalo de origem.".into());
        }
        let mut selected = HashSet::new();
        for &ConsolidationSource {
            sheet: source_sheet,
            range,
        } in sources
        {
            self.workbook.worksheet(source_sheet)?;
            range.validate()?;
            if options.link_sources && sheet == source_sheet {
                return Err("Para criar vínculos, use origens em outras abas.".into());
            }
            if !selected.insert((
                source_sheet,
                range.top,
                range.left,
                range.bottom,
                range.right,
            )) {
                return Err("A lista contém um intervalo repetido.".into());
            }
        }
        if !self.formula_values_current {
            self.evaluate();
        }
        let mut rows = Categories::default();
        let mut columns = Categories::default();
        let mut locations = Locations::new();
        let mut linked = Vec::new();
        let (mut height, mut width) = (0, 0);
        let (header, sidebar) = (
            i32::from(options.top_labels),
            i32::from(options.left_labels),
        );

        for &source in sources {
            let range = source.range;
            let first_row = range.top + header;
            let first_col = range.left + sidebar;
            if first_row > range.bottom || first_col > range.right {
                return Err(
                    "Cada intervalo precisa ter dados além dos rótulos selecionados.".into(),
                );
            }
            let row_map = (first_row..=range.bottom)
                .map(|row| {
                    if options.left_labels {
                        self.get_formatted_cell_value(source.sheet, row, range.left)
                            .map(|text| rows.index(text))
                    } else {
                        Ok(Some(row - first_row))
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            let column_map = (first_col..=range.right)
                .map(|col| {
                    if options.top_labels {
                        self.get_formatted_cell_value(source.sheet, range.top, col)
                            .map(|text| columns.index(text))
                    } else {
                        Ok(Some(col - first_col))
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            height = if options.left_labels {
                rows.names.len() as i32
            } else {
                height.max(range.bottom - first_row + 1)
            };
            width = if options.top_labels {
                columns.names.len() as i32
            } else {
                width.max(range.right - first_col + 1)
            };
            if height != 0 && width != 0 {
                GridRange::for_block(at, (height + header) as usize, (width + sidebar) as usize)?;
            }
            if options.link_sources {
                linked.push((
                    source.sheet,
                    LinkedAxis::new(first_row, range.bottom, options.left_labels, &row_map),
                    LinkedAxis::new(first_col, range.right, options.top_labels, &column_map),
                ));
            }
            let data = &self.workbook.worksheet(source.sheet)?.sheet_data;
            for row in data
                .row_indices_in_band(first_col, range.right)
                .skip_while(|&row| row < first_row)
                .take_while(|&row| row <= range.bottom)
            {
                let Some(row_index) = row_map[(row - first_row) as usize] else {
                    continue;
                };
                for (column, cell) in data.cells_in_row_between(row, first_col, range.right) {
                    if matches!(cell.as_ref(), Cell::EmptyCell { .. }) {
                        continue;
                    }
                    if let Some(column_index) = column_map[(column - first_col) as usize] {
                        let inputs = locations
                            .entry((at.0 + header + row_index, at.1 + sidebar + column_index))
                            .or_default();
                        if !options.link_sources {
                            inputs.push(CellReferenceIndex {
                                sheet: source.sheet,
                                row,
                                column,
                            });
                        }
                    }
                }
            }
        }

        if locations.is_empty() {
            return Err(
                "Os intervalos não têm dados para consolidar com os rótulos escolhidos.".into(),
            );
        }
        let area =
            GridRange::for_block(at, (height + header) as usize, (width + sidebar) as usize)?;
        if sources
            .iter()
            .any(|source| source.sheet == sheet && area.intersection(source.range).is_some())
        {
            return Err("Escolha um destino que não sobreponha as origens.".into());
        }
        let names: Vec<_> = self
            .workbook
            .worksheets
            .iter()
            .map(|sheet| sheet.name.clone())
            .collect();
        let locale = get_locale(&self.get_locale())?;
        let language = get_language(&self.get_language())?;
        let mut cells = BTreeMap::new();
        for (column, label) in columns.names.into_iter().enumerate() {
            cells.insert(
                (area.top, area.left + sidebar + column as i32),
                Output::Value(FormulaValue::Text(label)),
            );
        }
        for (row, label) in rows.names.into_iter().enumerate() {
            cells.insert(
                (area.top + header + row as i32, area.left),
                Output::Value(FormulaValue::Text(label)),
            );
        }
        for ((row, column), mut inputs) in locations {
            for (source_sheet, rows, columns) in &linked {
                for source_row in rows.coordinates(row - at.0 - header) {
                    for source_column in columns.coordinates(column - at.1 - sidebar) {
                        if inputs.len() == 255 {
                            return Err(
                                "O resultado ultrapassa 255 referências por fórmula.".into()
                            );
                        }
                        inputs.push(CellReferenceIndex {
                            sheet: *source_sheet,
                            row: source_row,
                            column: source_column,
                        });
                    }
                }
            }
            let args = inputs
                .into_iter()
                .map(|input| Node::RangeKind {
                    sheet_name: options
                        .link_sources
                        .then(|| names[input.sheet as usize].clone()),
                    sheet_index: input.sheet,
                    absolute_row1: true,
                    absolute_column1: true,
                    row1: input.row,
                    column1: input.column,
                    absolute_row2: true,
                    absolute_column2: true,
                    row2: input.row,
                    column2: input.column,
                })
                .collect();
            let expression = Node::FunctionKind {
                kind: options.function.formula(),
                args,
            };
            let value = if options.link_sources {
                let destination = CellReferenceRC {
                    sheet: dest_name.clone(),
                    row,
                    column,
                };
                let formula = to_localized_string(&expression, &destination, locale, language);
                if formula.encode_utf16().count() >= 8192 {
                    return Err(
                        "Uma fórmula de consolidação excede o limite de 8.192 caracteres.".into(),
                    );
                }
                Output::Formula(format!("={formula}"))
            } else {
                Output::Value(self.model.evaluate_numeric_expression(
                    &expression,
                    CellReferenceIndex { sheet, row, column },
                ))
            };
            cells.insert((row, column), value);
        }

        let destination = self.workbook.worksheet(sheet)?;
        let data = &destination.sheet_data;
        let mut overwrites = 0;
        for row in data
            .row_indices_in_band(area.left, area.right)
            .skip_while(|&row| row < area.top)
            .take_while(|&row| row <= area.bottom)
        {
            for (column, cell) in data.cells_in_row_between(row, area.left, area.right) {
                if !matches!(cell.as_ref(), Cell::EmptyCell { .. }) {
                    overwrites += 1;
                    cells.entry((row, column)).or_insert(Output::Clear);
                }
            }
        }
        for &location in destination
            .links
            .keys()
            .filter(|&&(r, c)| area.contains(r, c))
        {
            let has_value = destination
                .cell(location.0, location.1)
                .is_some_and(|cell| !matches!(cell.as_ref(), Cell::EmptyCell { .. }));
            if !has_value {
                overwrites += 1;
            }
            if let Entry::Vacant(entry) = cells.entry(location) {
                entry.insert(Output::Clear);
            }
        }
        Ok(ConsolidationPlan {
            sheet,
            area,
            overwrites,
            cells,
        })
    }

    pub fn apply_consolidation(
        &mut self,
        plan: ConsolidationPlan,
        replace: bool,
    ) -> Result<(BlockEdit, GridRange)> {
        if plan.overwrites > 0 && !replace {
            return Err("Confirme a substituição dos dados do destino.".into());
        }
        let writes = plan.cells.into_iter().map(|((row, column), output)| {
            let value = match output {
                Output::Value(value) => WriteValue::Calculated(value),
                Output::Formula(formula) => WriteValue::LinkedFormula(formula),
                Output::Clear => WriteValue::Input(String::new()),
            };
            (row, column, value)
        });
        self.write_block(plan.sheet, writes, &[], &[])
            .map(|edit| (edit, plan.area))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};
    use ironcalc::base::cell::CellValue;

    fn sample() -> (Book, [ConsolidationSource; 2]) {
        let mut book = blank();
        book.add_sheet("Jan d'2026").unwrap();
        book.add_sheet("Fevereiro").unwrap();
        book.paste_text(1, (1, 1), "Equipe\tHoras\tValor\nSul\t2\t10\nNorte\t3\t20")
            .unwrap();
        book.paste_text(
            2,
            (1, 1),
            "Equipe\tValor\tHoras\nnorte\t40\t5\nLeste\t99\t10\nSul\t7",
        )
        .unwrap();
        (
            book,
            [
                ConsolidationSource {
                    sheet: 1,
                    range: GridRange::between((1, 1), (3, 3)),
                },
                ConsolidationSource {
                    sheet: 2,
                    range: GridRange::between((1, 1), (4, 3)),
                },
            ],
        )
    }

    #[test]
    fn combines_reordered_labels_keeps_unmatched_categories_and_undoes_overwrites() {
        let (mut book, sources) = sample();
        book.paste_text(0, (2, 2), "Anterior").unwrap();
        let options = ConsolidationOptions {
            top_labels: true,
            left_labels: true,
            ..Default::default()
        };
        let plan = book
            .plan_consolidation(0, (2, 2), &sources, options)
            .unwrap();
        assert_eq!(plan.area, GridRange::between((2, 2), (5, 4)));
        assert_eq!(plan.overwrites, 1);
        assert!(book.apply_consolidation(plan, false).is_err());
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "Anterior");
        let plan = book
            .plan_consolidation(0, (2, 2), &sources, options)
            .unwrap();
        let (mut history, _) = book.apply_consolidation(plan, true).unwrap();
        for (row, col, output) in [
            (2, 3, "Horas"),
            (2, 4, "Valor"),
            (3, 2, "Sul"),
            (4, 2, "Norte"),
            (5, 2, "Leste"),
        ] {
            assert_eq!(book.get_formatted_cell_value(0, row, col).unwrap(), output);
        }
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 2).unwrap(),
            CellValue::None
        );
        for (row, col, value) in [(3, 4, 17.), (4, 3, 8.), (4, 4, 60.), (5, 4, 99.)] {
            assert_eq!(
                book.get_cell_value_by_index(0, row, col).unwrap(),
                CellValue::Number(value)
            );
        }
        history.swap(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "Anterior");
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 4).unwrap(),
            CellValue::None
        );
        history.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 4).unwrap(),
            CellValue::Number(60.)
        );
    }

    #[test]
    fn linked_results_recalculate_and_stay_linked_after_xlsx_roundtrip() {
        let (mut book, sources) = sample();
        let options = ConsolidationOptions {
            top_labels: true,
            left_labels: true,
            link_sources: true,
            ..Default::default()
        };
        let plan = book
            .plan_consolidation(0, (2, 2), &sources, options)
            .unwrap();
        book.apply_consolidation(plan, false).unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 3).unwrap(),
            CellValue::Number(2.)
        );
        let formula = book.get_localized_cell_content(0, 3, 3).unwrap();
        assert!(formula.contains("'Jan d''2026'!"), "{formula:?}");
        book.paste_text(2, (4, 3), "6").unwrap();
        assert_eq!(
            book.get_cell_value_by_index(0, 3, 3).unwrap(),
            CellValue::Number(8.)
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("consolidado.xlsx");
        save(&book, &path).unwrap();
        let (mut reopened, limitations) = open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(
            reopened.get_cell_value_by_index(0, 3, 3).unwrap(),
            CellValue::Number(8.)
        );
        reopened.paste_text(1, (2, 2), "12").unwrap();
        assert_eq!(
            reopened.get_cell_value_by_index(0, 3, 3).unwrap(),
            CellValue::Number(18.)
        );
    }

    #[test]
    fn position_matches_all_eleven_summary_functions() {
        let (mut book, _) = sample();
        book.paste_text(1, (6, 1), "2\n4\nTexto").unwrap();
        let sources = [6, 7, 8].map(|row| ConsolidationSource {
            sheet: 1,
            range: GridRange::between((row, 1), (row, 1)),
        });
        let expected = [6., 3., 3., 4., 2., 8., 2., 2f64.sqrt(), 1., 2., 1.];
        for (index, (function, expected)) in ConsolidationFunction::ALL
            .into_iter()
            .zip(expected)
            .enumerate()
        {
            let col = index as i32 + 1;
            let options = ConsolidationOptions {
                function,
                ..Default::default()
            };
            let plan = book
                .plan_consolidation(0, (1, col), &sources, options)
                .unwrap();
            book.apply_consolidation(plan, false).unwrap();
            let CellValue::Number(result) = book.get_cell_value_by_index(0, 1, col).unwrap() else {
                panic!("Resultado inválido para {function:?}");
            };
            assert!((result - expected).abs() < 1e-12, "{function:?}: {result}");
        }

        assert!(
            book.plan_consolidation(1, (6, 1), &sources, ConsolidationOptions::default())
                .is_err()
        );
        assert!(
            book.plan_consolidation(
                0,
                (1, 1),
                &[sources[0], sources[0]],
                ConsolidationOptions::default()
            )
            .is_err()
        );
    }
}
