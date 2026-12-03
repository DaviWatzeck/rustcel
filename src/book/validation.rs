use super::{BlockEdit, Book, GridRange, Result};
use crate::xlsx_filter::{DataValidations, ValidationRule, ValidationSource};
use ironcalc::base::{
    cell::CellValue,
    formatter::format::{format_number, parse_formatted_number},
    language::get_language,
    locale::get_locale,
};

pub struct ListChoices {
    pub items: Vec<(String, String)>,
    pub prompt: Option<String>,
}

pub struct DropdownList {
    source: DropdownSource,
    pub prompt: Option<String>,
}

enum DropdownSource {
    Fixed(Vec<String>),
    Range(u32, GridRange),
}

impl DropdownList {
    pub fn len(&self) -> usize {
        match &self.source {
            DropdownSource::Fixed(values) => values.len(),
            DropdownSource::Range(_, area) => {
                (area.bottom - area.top + 1) as usize * (area.right - area.left + 1) as usize
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn item(&self, book: &Book, index: usize) -> Result<(String, String)> {
        if index >= self.len() {
            return Err("Opção fora da lista.".into());
        }
        match &self.source {
            DropdownSource::Fixed(values) => {
                let value = &values[index];
                Ok((list_label(value), literal_input(value)))
            }
            DropdownSource::Range(sheet, area) => {
                let width = (area.right - area.left + 1) as usize;
                let row = area.top + (index / width) as i32;
                let col = area.left + (index % width) as i32;
                let value = book.get_cell_value_by_index(*sheet, row, col)?;
                let label = book.get_formatted_cell_value(*sheet, row, col)?;
                let input = match value {
                    CellValue::None => String::new(),
                    CellValue::String(text) => literal_input(&text),
                    CellValue::Number(number) => {
                        let locale = get_locale(&book.get_locale())?;
                        number
                            .to_string()
                            .replace('.', &locale.numbers.symbols.decimal)
                    }
                    CellValue::Boolean(value) => {
                        let language = get_language(&book.get_language())?;
                        if value {
                            language.booleans.r#true.clone()
                        } else {
                            language.booleans.r#false.clone()
                        }
                    }
                };
                Ok((list_label(&label), input))
            }
        }
    }

    pub fn selected_index(&self, book: &Book, sheet: u32, row: i32, col: i32) -> Option<usize> {
        let current = book.get_cell_value_by_index(sheet, row, col).ok()?;
        if matches!(current, CellValue::None) {
            return None;
        }
        match &self.source {
            DropdownSource::Fixed(values) => {
                let value = match current {
                    CellValue::String(text) => text,
                    _ => book.get_formatted_cell_value(sheet, row, col).ok()?,
                };
                values.iter().position(|option| same_text(option, &value))
            }
            DropdownSource::Range(sheet, area) => {
                let data = &book.workbook.worksheet(*sheet).ok()?.sheet_data;
                let language = get_language(&book.get_language()).ok()?;
                let shared = &book.workbook.shared_strings;
                let width = (area.right - area.left + 1) as usize;
                data.row_indices_in_band(area.left, area.right)
                    .skip_while(|&row| row < area.top)
                    .take_while(|&row| row <= area.bottom)
                    .find_map(|row| {
                        data.cells_in_row_between(row, area.left, area.right)
                            .find(|(_, cell)| {
                                equal_options(&cell.value(shared, language), &current)
                            })
                            .map(|(col, _)| {
                                (row - area.top) as usize * width + (col - area.left) as usize
                            })
                    })
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum ListOrigin {
    Values(Vec<String>),
    Reference(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListAlert {
    Stop,
    Warning,
    Information,
    None,
}

#[derive(Clone, PartialEq)]
pub struct ListSettings {
    pub origin: ListOrigin,
    pub allow_blank: bool,
    pub show_dropdown: bool,
    pub alert: ListAlert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationKind {
    Whole,
    Decimal,
    Date,
    Time,
    TextLength,
}

impl ValidationKind {
    pub const ALL: [Self; 5] = [
        Self::Whole,
        Self::Decimal,
        Self::Date,
        Self::Time,
        Self::TextLength,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Whole => "Número inteiro",
            Self::Decimal => "Decimal",
            Self::Date => "Data",
            Self::Time => "Hora",
            Self::TextLength => "Comprimento do texto",
        }
    }

    pub(crate) fn xml(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Decimal => "decimal",
            Self::Date => "date",
            Self::Time => "time",
            Self::TextLength => "textLength",
        }
    }

    fn allows(self, value: f64) -> bool {
        value.is_finite()
            && match self {
                Self::Whole => value.fract() == 0.,
                Self::Decimal => true,
                Self::Date => (1.0..2_958_466.).contains(&value),
                Self::Time => (0.0..1.).contains(&value),
                Self::TextLength => value >= 0. && value.fract() == 0.,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationOperator {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
}

impl ValidationOperator {
    pub const ALL: [Self; 8] = [
        Self::Between,
        Self::NotBetween,
        Self::Equal,
        Self::NotEqual,
        Self::Greater,
        Self::Less,
        Self::GreaterOrEqual,
        Self::LessOrEqual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Between => "Entre",
            Self::NotBetween => "Fora do intervalo",
            Self::Equal => "Igual a",
            Self::NotEqual => "Diferente de",
            Self::Greater => "Maior que",
            Self::Less => "Menor que",
            Self::GreaterOrEqual => "Maior ou igual a",
            Self::LessOrEqual => "Menor ou igual a",
        }
    }

    pub(crate) fn xml(self) -> &'static str {
        match self {
            Self::Between => "between",
            Self::NotBetween => "notBetween",
            Self::Equal => "equal",
            Self::NotEqual => "notEqual",
            Self::Greater => "greaterThan",
            Self::Less => "lessThan",
            Self::GreaterOrEqual => "greaterThanOrEqual",
            Self::LessOrEqual => "lessThanOrEqual",
        }
    }

    pub fn needs_second(self) -> bool {
        matches!(self, Self::Between | Self::NotBetween)
    }

    fn matches(self, actual: f64, first: f64, second: Option<f64>) -> bool {
        match self {
            Self::Between => second.is_some_and(|second| (first..=second).contains(&actual)),
            Self::NotBetween => second.is_some_and(|second| actual < first || actual > second),
            Self::Equal => actual == first,
            Self::NotEqual => actual != first,
            Self::Greater => actual > first,
            Self::Less => actual < first,
            Self::GreaterOrEqual => actual >= first,
            Self::LessOrEqual => actual <= first,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ValidationCriteria {
    pub kind: ValidationKind,
    pub operator: ValidationOperator,
    pub first: f64,
    pub second: Option<f64>,
}

#[derive(Clone, PartialEq)]
pub struct CriteriaSettings {
    pub kind: ValidationKind,
    pub operator: ValidationOperator,
    pub first: String,
    pub second: String,
    pub allow_blank: bool,
    pub alert: ListAlert,
}

pub enum ValidationSettings {
    List(ListSettings),
    Criteria(CriteriaSettings),
}

pub struct ListValidationEdit {
    sheet: u32,
    other: Option<DataValidations>,
}

impl ListValidationEdit {
    pub(super) fn apply(book: &mut Book, sheet: u32, next: DataValidations) -> Option<Self> {
        let other = (!next.is_empty()).then_some(next);
        if book.data_validations.get(&sheet) == other.as_ref() {
            return None;
        }
        let mut edit = Self { sheet, other };
        edit.swap(book);
        Some(edit)
    }

    pub fn swap(&mut self, book: &mut Book) {
        let current = book.data_validations.remove(&self.sheet);
        if let Some(previous) = std::mem::replace(&mut self.other, current) {
            book.data_validations.insert(self.sheet, previous);
        }
    }
}

pub enum ValueEntry {
    Unchanged,
    Applied(Option<BlockEdit>),
    Confirm(ValidationConfirmation),
}

pub struct ValidationConfirmation {
    pub title: String,
    pub message: String,
    pub warning: bool,
    pub(super) edit: BlockEdit,
}

impl ValidationConfirmation {
    pub(super) fn from_rejected_rule(rule: &ValidationRule, edit: BlockEdit) -> Result<ValueEntry> {
        let (default_title, default_message) = match &rule.source {
            ValidationSource::Criteria(_) => (
                "Valor inválido",
                "Digite um valor que atenda à regra de validação da célula.",
            ),
            _ => (
                "Valor fora da lista",
                "Escolha um valor da lista de validação.",
            ),
        };
        let title = rule
            .property("errorTitle")
            .filter(|text| !text.is_empty())
            .unwrap_or(default_title)
            .to_owned();
        let message = rule
            .property("error")
            .filter(|text| !text.is_empty())
            .unwrap_or(default_message)
            .to_owned();
        match rule.property("errorStyle") {
            Some("warning" | "information") => Ok(ValueEntry::Confirm(Self {
                title,
                message,
                warning: rule.property("errorStyle") == Some("warning"),
                edit,
            })),
            _ => Err(format!("{title} · {message}")),
        }
    }

    pub fn accept(mut self, book: &mut Book) -> BlockEdit {
        self.edit.swap_states(book);
        self.edit
    }
}

impl Book {
    pub fn list_settings(&self, sheet: u32, area: GridRange) -> Option<ListSettings> {
        match self.validation_settings(sheet, area)? {
            ValidationSettings::List(settings) => Some(settings),
            ValidationSettings::Criteria(_) => None,
        }
    }

    pub fn validation_settings(&self, sheet: u32, area: GridRange) -> Option<ValidationSettings> {
        let rule = self.data_validations.get(&sheet)?.covers(area)?;
        let alert = if rule.flag("showErrorMessage") {
            match rule.property("errorStyle") {
                Some("warning") => ListAlert::Warning,
                Some("information") => ListAlert::Information,
                _ => ListAlert::Stop,
            }
        } else {
            ListAlert::None
        };
        let allow_blank = rule.flag("allowBlank");
        let origin = match &rule.source {
            ValidationSource::Fixed { values, .. } => ListOrigin::Values(values.clone()),
            ValidationSource::Criteria(criteria) => {
                let locale = get_locale(&self.get_locale()).ok()?;
                let display = |number: f64| match criteria.kind {
                    ValidationKind::Date
                        if criteria.kind.allows(number) && number.fract() == 0. =>
                    {
                        format_number(number, "yyyy-mm-dd", locale).text
                    }
                    ValidationKind::Time
                        if criteria.kind.allows(number)
                            && (number * 86_400. - (number * 86_400.).round()).abs() < 1e-9 =>
                    {
                        format_number(number, "hh:mm:ss", locale).text
                    }
                    _ => number
                        .to_string()
                        .replace('.', &locale.numbers.symbols.decimal),
                };
                return Some(ValidationSettings::Criteria(CriteriaSettings {
                    kind: criteria.kind,
                    operator: criteria.operator,
                    first: display(criteria.first),
                    second: criteria.second.map(display).unwrap_or_default(),
                    allow_blank,
                    alert,
                }));
            }
            source => ListOrigin::Reference(source.formula()),
        };
        Some(ValidationSettings::List(ListSettings {
            origin,
            allow_blank,
            show_dropdown: !rule.flag("showDropDown"),
            alert,
        }))
    }

    pub fn has_validation_in_area(&self, sheet: u32, area: GridRange) -> bool {
        self.data_validations
            .get(&sheet)
            .is_some_and(|rules| rules.overlaps(area))
    }

    pub fn edit_validation_list(
        &mut self,
        sheet: u32,
        area: GridRange,
        settings: Option<ListSettings>,
    ) -> Result<Option<ListValidationEdit>> {
        self.edit_validation(sheet, area, settings.map(ValidationSettings::List))
    }

    pub fn edit_validation(
        &mut self,
        sheet: u32,
        area: GridRange,
        settings: Option<ValidationSettings>,
    ) -> Result<Option<ListValidationEdit>> {
        self.workbook.worksheet(sheet)?;
        area.validate()?;
        let empty = DataValidations::default();
        let current = self.data_validations.get(&sheet).unwrap_or(&empty);
        let next = if let Some(settings) = settings {
            let (source, allow_blank, dropdown, alert) = match settings {
                ValidationSettings::List(settings) => {
                    if self.list_settings(sheet, area).as_ref() == Some(&settings) {
                        return Ok(None);
                    }
                    let source = match settings.origin {
                        ListOrigin::Values(values) => ValidationSource::from_values(values)?,
                        ListOrigin::Reference(reference) => {
                            self.validation_origin(sheet, &reference)?
                        }
                    };
                    (
                        source,
                        settings.allow_blank,
                        settings.show_dropdown,
                        settings.alert,
                    )
                }
                ValidationSettings::Criteria(settings) => {
                    if matches!(self.validation_settings(sheet, area),
                        Some(ValidationSettings::Criteria(current)) if current == settings)
                    {
                        return Ok(None);
                    }
                    let locale = get_locale(&self.get_locale())?;
                    let bound = |text: &str| -> Result<f64> {
                        parse_formatted_number(text, &[], locale)
                            .ok()
                            .map(|(number, _)| number)
                            .filter(|&number| settings.kind.allows(number))
                            .ok_or("Informe um limite válido para o tipo de dado.".into())
                    };
                    let first = bound(&settings.first)?;
                    let second = settings
                        .operator
                        .needs_second()
                        .then(|| bound(&settings.second))
                        .transpose()?;
                    if second.is_some_and(|second| first > second) {
                        return Err("O limite inicial deve ser menor ou igual ao final.".into());
                    }
                    (
                        ValidationSource::Criteria(ValidationCriteria {
                            kind: settings.kind,
                            operator: settings.operator,
                            first,
                            second,
                        }),
                        settings.allow_blank,
                        false,
                        settings.alert,
                    )
                }
            };
            let (show_error, style) = match alert {
                ListAlert::Stop => ("1", "stop"),
                ListAlert::Warning => ("1", "warning"),
                ListAlert::Information => ("1", "information"),
                ListAlert::None => ("0", "stop"),
            };
            current.with_rule(
                area,
                source,
                &[
                    ("allowBlank", if allow_blank { "1" } else { "0" }),
                    ("showDropDown", if dropdown { "0" } else { "1" }),
                    ("showErrorMessage", show_error),
                    ("errorStyle", style),
                ],
            )
        } else {
            current.without_area(area)
        };
        Ok(ListValidationEdit::apply(self, sheet, next))
    }

    fn validation_origin(&self, sheet: u32, text: &str) -> Result<ValidationSource> {
        let text = text.trim();
        let source = ValidationSource::parse_user_reference(text)
            .unwrap_or_else(|| ValidationSource::Named(text.trim_start_matches('=').to_owned()));
        match self.resolve_list_source(sheet, &source) {
            ValidationSource::Range { sheet: name, .. } => {
                if self.list_source_sheet(sheet, name.as_deref()).is_none() {
                    return Err("A aba de origem da lista não existe.".into());
                }
                Ok(source)
            }
            _ => Err("Use uma única linha ou coluna, como A2:A10, 'Outra aba'!A2:A10, ou um nome definido para esse intervalo.".into()),
        }
    }

    pub(super) fn validation_rule(
        &self,
        sheet: u32,
        row: i32,
        col: i32,
    ) -> Option<&ValidationRule> {
        self.data_validations.get(&sheet)?.at(row, col)
    }

    pub fn has_list_choices(&self, sheet: u32, row: i32, col: i32) -> bool {
        self.validation_rule(sheet, row, col).is_some_and(|rule| {
            !rule.flag("showDropDown")
                && !matches!(
                    rule.source,
                    ValidationSource::Broken | ValidationSource::Criteria(_)
                )
        })
    }

    pub fn list_choices(&self, sheet: u32, row: i32, col: i32) -> Result<ListChoices> {
        let list = self.dropdown_list(sheet, row, col)?;
        let items = (0..list.len())
            .map(|index| list.item(self, index))
            .collect::<Result<_>>()?;
        Ok(ListChoices {
            items,
            prompt: list.prompt,
        })
    }

    pub fn dropdown_list(&self, sheet: u32, row: i32, col: i32) -> Result<DropdownList> {
        let rule = self
            .validation_rule(sheet, row, col)
            .filter(|rule| !rule.flag("showDropDown"))
            .ok_or("Nenhuma lista suspensa nesta célula.")?;
        let source = match self.resolve_list_source(sheet, &rule.source) {
            ValidationSource::Fixed { values, .. } => DropdownSource::Fixed(values),
            ValidationSource::Range { sheet: name, area } => {
                let source = self
                    .list_source_sheet(sheet, name.as_deref())
                    .ok_or("A aba de origem da lista não está disponível.")?;
                DropdownSource::Range(source, area)
            }
            _ => return Err("A origem da lista suspensa não está disponível.".into()),
        };
        let prompt = rule
            .flag("showInputMessage")
            .then(|| {
                [rule.property("promptTitle"), rule.property("prompt")]
                    .into_iter()
                    .flatten()
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|text| !text.is_empty());
        Ok(DropdownList { source, prompt })
    }

    fn list_source_sheet(&self, own: u32, name: Option<&str>) -> Option<u32> {
        match name {
            None => Some(own),
            Some(name) => self
                .workbook
                .worksheets
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(name))
                .map(|i| i as u32),
        }
    }

    fn resolve_list_source(&self, sheet: u32, source: &ValidationSource) -> ValidationSource {
        let ValidationSource::Named(key) = source else {
            return source.clone();
        };
        let own = self.workbook.worksheets[sheet as usize].sheet_id;
        self.workbook
            .defined_names
            .iter()
            .filter(|name| {
                name.name.eq_ignore_ascii_case(key)
                    && (name.sheet_id.is_none() || name.sheet_id == Some(own))
            })
            .max_by_key(|name| name.sheet_id.is_some())
            .and_then(|name| ValidationSource::parse_reference(&name.formula))
            .unwrap_or(ValidationSource::Broken)
    }

    pub(super) fn validation_accepts(
        &self,
        sheet: u32,
        position: (i32, i32),
        rule: &ValidationRule,
    ) -> Result<bool> {
        let (row, column) = position;
        let value = &self.get_cell_value_by_index(sheet, row, column)?;
        if let ValidationSource::Criteria(criteria) = &rule.source {
            if self
                .workbook
                .worksheet(sheet)?
                .cell(row, column)
                .is_some_and(|cell| {
                    matches!(cell.as_ref(), ironcalc::base::types::Cell::ErrorCell { .. })
                        || super::evaluated_formula_error(cell.as_ref()).is_some()
                })
            {
                return Ok(false);
            }
            if matches!(value, CellValue::None)
                || matches!(value, CellValue::String(text) if text.is_empty())
            {
                return Ok(rule.flag("allowBlank")
                    || criteria.kind == ValidationKind::TextLength
                        && criteria
                            .operator
                            .matches(0., criteria.first, criteria.second));
            }
            let actual = match (criteria.kind, value) {
                (ValidationKind::TextLength, CellValue::String(text)) => {
                    text.encode_utf16().count() as f64
                }
                (ValidationKind::TextLength, CellValue::Number(number)) => {
                    number.to_string().len() as f64
                }
                (ValidationKind::TextLength, CellValue::Boolean(boolean)) => get_language(
                    &self.get_language(),
                )
                .map_or(if *boolean { 4. } else { 5. }, |language| {
                    let text = if *boolean {
                        &language.booleans.r#true
                    } else {
                        &language.booleans.r#false
                    };
                    text.encode_utf16().count() as f64
                }),
                (_, CellValue::Number(number)) => *number,
                _ => return Ok(false),
            };
            return Ok(criteria.kind.allows(actual)
                && criteria
                    .operator
                    .matches(actual, criteria.first, criteria.second));
        }
        if matches!(value, CellValue::None) {
            return Ok(rule.flag("allowBlank"));
        }
        Ok(match self.resolve_list_source(sheet, &rule.source) {
            ValidationSource::Fixed { values, .. } => match value {
                CellValue::String(text) => values.iter().any(|choice| same_text(choice, text)),
                CellValue::Number(n) => {
                    let locale_id = self.get_locale();
                    let decimal = get_locale(&locale_id)
                        .map_or(".", |locale| &locale.numbers.symbols.decimal);
                    values.iter().any(|choice| {
                        choice
                            .replace(decimal, ".")
                            .parse::<f64>()
                            .is_ok_and(|choice| choice == *n)
                    })
                }
                CellValue::Boolean(b) => {
                    let language_id = self.get_language();
                    let options = get_language(&language_id).ok().map(|language| {
                        if *b {
                            &language.booleans.r#true
                        } else {
                            &language.booleans.r#false
                        }
                    });
                    let english = if *b { "TRUE" } else { "FALSE" };
                    values.iter().any(|choice| {
                        same_text(choice, english)
                            || options.is_some_and(|text| same_text(choice, text))
                    })
                }
                CellValue::None => false,
            },
            ValidationSource::Range { sheet: name, area } => self
                .list_source_sheet(sheet, name.as_deref())
                .is_none_or(|source| {
                    list_positions(area).any(|(row, col)| {
                        self.get_cell_value_by_index(source, row, col)
                            .is_ok_and(|option| equal_options(&option, value))
                    })
                }),
            _ => true,
        })
    }
}

fn literal_input(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!("'{text}")
    }
}

fn list_label(value: &str) -> String {
    if value.is_empty() {
        "(vazio)".into()
    } else {
        value.into()
    }
}

fn same_text(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn equal_options(left: &CellValue, right: &CellValue) -> bool {
    match (left, right) {
        (CellValue::String(left), CellValue::String(right)) => same_text(left, right),
        _ => left == right,
    }
}

fn list_positions(area: GridRange) -> impl Iterator<Item = (i32, i32)> {
    (area.top..=area.bottom)
        .flat_map(move |row| (area.left..=area.right).map(move |col| (row, col)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx_filter::DataValidations;

    fn book_with_lists() -> Book {
        let mut book = super::super::blank();
        let xml = r#"<worksheet><dataValidations count="2">
            <dataValidation type="list" showErrorMessage="1" errorTitle="Estado inválido" sqref="B2:B3">
                <formula1>"Aberto,Fechado"</formula1>
            </dataValidation>
            <dataValidation type="list" showErrorMessage="1" errorStyle="warning" sqref="C2">
                <formula1>"Normal,Alta"</formula1>
            </dataValidation>
        </dataValidations></worksheet>"#;
        book.data_validations
            .insert(0, DataValidations::read(xml).unwrap().unwrap());
        book
    }

    #[test]
    fn dropdown_reads_visible_values_on_demand_from_a_full_column() {
        let mut book = crate::book::blank();
        book.add_sheet("Fonte").unwrap();
        book.update_cell_with_text(1, 1_048_576, 1, "Última opção")
            .unwrap();
        book.update_cell_with_text(0, 2, 2, "Última opção").unwrap();
        book.edit_validation_list(
            0,
            GridRange::between((2, 2), (2, 2)),
            Some(ListSettings {
                origin: ListOrigin::Reference("Fonte!A1:A1048576".into()),
                allow_blank: true,
                show_dropdown: true,
                alert: ListAlert::Stop,
            }),
        )
        .unwrap();
        let list = book.dropdown_list(0, 2, 2).unwrap();
        assert_eq!(list.len(), 1_048_576);
        assert_eq!(list.selected_index(&book, 0, 2, 2), Some(1_048_575));
        assert_eq!(list.item(&book, 1_048_575).unwrap().0, "Última opção");
    }

    #[test]
    fn authored_lists_preserve_neighbors_and_round_trip_across_sheets() {
        let mut book = book_with_lists();
        book.add_sheet("Fonte da lista").unwrap();
        for (row, value) in [(2, "SIM"), (3, "NÃO")] {
            book.update_cell_with_text(1, row, 1, value).unwrap();
        }
        let fixed = ListSettings {
            origin: ListOrigin::Values(vec!["A, B".into(), "Concluído".into()]),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        };
        let list_cell = GridRange::between((2, 2), (2, 2));
        let list_settings = |book: &Book, row, col| {
            book.list_choices(0, row, col)
                .unwrap()
                .items
                .into_iter()
                .map(|(value, _)| value)
                .collect::<Vec<_>>()
        };
        let mut edit = book
            .edit_validation_list(0, list_cell, Some(fixed.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(list_settings(&book, 2, 2), ["A, B", "Concluído"]);
        assert_eq!(list_settings(&book, 3, 2), ["Aberto", "Fechado"]);
        assert!(
            book.edit_validation_list(0, list_cell, Some(fixed))
                .unwrap()
                .is_none()
        );
        edit.swap(&mut book);
        assert_eq!(list_settings(&book, 2, 2), ["Aberto", "Fechado"]);
        edit.swap(&mut book);

        let from_cells = ListSettings {
            origin: ListOrigin::Reference("'Fonte da lista'!a2:a3".into()),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Warning,
        };
        book.edit_validation_list(0, GridRange::between((5, 5), (6, 5)), Some(from_cells))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("listas.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (mut saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(list_settings(&saved, 2, 2), ["A, B", "Concluído"]);
        assert_eq!(list_settings(&saved, 3, 2), ["Aberto", "Fechado"]);
        assert_eq!(list_settings(&saved, 6, 5), ["SIM", "NÃO"]);
        assert!(matches!(
            saved.prepare_value_entry(0, 6, 5, "Outro".into()).unwrap(),
            ValueEntry::Confirm(_)
        ));
        saved
            .edit_validation_list(0, list_cell, None)
            .unwrap()
            .unwrap();
        assert!(!saved.has_list_choices(0, 2, 2));
        assert!(saved.has_list_choices(0, 3, 2));
    }

    #[test]
    fn blocked_entry_restores_cell_and_warning_waits_for_acceptance() {
        let mut book = book_with_lists();
        book.edit_value(0, 2, 2, "aberto".into()).unwrap();
        assert!(book.prepare_value_entry(0, 2, 2, "Outro".into()).is_err());
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "aberto");

        let ValueEntry::Confirm(confirm) =
            book.prepare_value_entry(0, 2, 3, "Urgente".into()).unwrap()
        else {
            panic!("warning must wait for confirmation");
        };
        assert!(confirm.warning);
        assert!(book.is_empty_cell(0, 2, 3).unwrap());
        let mut edit = confirm.accept(&mut book);
        assert_eq!(book.get_formatted_cell_value(0, 2, 3).unwrap(), "Urgente");
        edit.swap(&mut book);
        assert!(book.is_empty_cell(0, 2, 3).unwrap());
    }

    #[test]
    fn paste_special_preserves_destination_lists() {
        for paste_as_formulas in [false, true] {
            let mut book = book_with_lists();
            book.set_user_input(0, 2, 2, "=\"Aberto\"".into()).unwrap();
            book.update_cell_with_text(0, 3, 2, "Fechado").unwrap();
            book.evaluate();
            let source = book
                .copy_grid(0, GridRange::between((2, 2), (3, 2)))
                .unwrap();
            let previous = book.data_validations.get(&0).cloned();
            let (mut edit, _) = if paste_as_formulas {
                book.paste_formulas(0, (2, 3), &source).unwrap()
            } else {
                book.paste_values(0, (2, 3), &source).unwrap()
            };
            assert_eq!(
                book.get_cell_value_by_index(0, 2, 3).unwrap(),
                CellValue::String("Aberto".into())
            );
            assert_eq!(
                book.get_cell_formula(0, 2, 3).unwrap().is_some(),
                paste_as_formulas
            );
            assert!(book.data_validations.get(&0) == previous.as_ref());
            edit.swap(&mut book);
            assert!(book.data_validations.get(&0) == previous.as_ref());
            edit.swap(&mut book);
            assert!(book.data_validations.get(&0) == previous.as_ref());
        }
    }

    #[test]
    fn undo_and_redo_restore_copied_and_extended_validation_rules() {
        let mut book = book_with_lists();
        book.paste_text(0, (1, 1), "ID\tEstado\n1\tAberto\n2\tFechado")
            .unwrap();
        book.create_table(0, GridRange::between((1, 1), (3, 2)), "Pedidos", true)
            .unwrap();
        let mut append = book.edit_value(0, 4, 1, "3".into()).unwrap().unwrap();
        assert!(book.has_list_choices(0, 4, 2));
        append.swap(&mut book);
        assert!(!book.has_list_choices(0, 4, 2));
        append.swap(&mut book);
        assert!(book.has_list_choices(0, 4, 2));

        let block = book
            .copy_grid(0, GridRange::between((2, 2), (3, 2)))
            .unwrap();
        let (mut edit, _) = book.paste_grid(0, (5, 5), &block).unwrap();
        assert!(book.has_list_choices(0, 6, 5));
        edit.swap(&mut book);
        assert!(!book.has_list_choices(0, 6, 5));
        edit.swap(&mut book);
        assert!(book.has_list_choices(0, 6, 5));
    }

    #[test]
    fn native_validation_types_reject_invalid_entries_after_saving_and_reopening() {
        use ValidationKind::*;
        use ValidationOperator::*;
        let mut book = crate::book::blank();
        let cases = [
            (Whole, Between, "1", "10", "10", "1,5"),
            (Decimal, LessOrEqual, "1,5", "", "1,5", "1,6"),
            (
                Date,
                Between,
                "2026-12-01",
                "2026-12-31",
                "2026-12-03",
                "2027-01-01",
            ),
            (Time, Between, "08:30", "17:00", "08:30", "08:29:59"),
            (TextLength, Equal, "3", "", "abc", "abcd"),
        ];
        for (index, &(kind, operator, first, second, _, _)) in cases.iter().enumerate() {
            let column = index as i32 + 1;
            book.edit_validation(
                0,
                GridRange::between((2, column), (3, column)),
                Some(ValidationSettings::Criteria(CriteriaSettings {
                    kind,
                    operator,
                    first: first.into(),
                    second: second.into(),
                    allow_blank: true,
                    alert: ListAlert::Stop,
                })),
            )
            .unwrap()
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("criterios.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (mut saved, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        for (index, &(kind, operator, _, _, valid, invalid)) in cases.iter().enumerate() {
            let column = index as i32 + 1;
            let area = GridRange::between((2, column), (3, column));
            let Some(ValidationSettings::Criteria(settings)) = saved.validation_settings(0, area)
            else {
                panic!("critério ausente: {kind:?}");
            };
            assert_eq!(settings.kind, kind);
            assert_eq!(settings.operator, operator);
            assert!(!saved.has_list_choices(0, 2, column));
            saved.edit_value(0, 2, column, valid.into()).unwrap();
            let previous = saved.get_cell_value_by_index(0, 2, column).unwrap();
            assert!(
                saved
                    .prepare_value_entry(0, 2, column, invalid.into())
                    .is_err(),
                "{kind:?}"
            );
            assert_eq!(
                saved.get_cell_value_by_index(0, 2, column).unwrap(),
                previous
            );
            assert!(
                saved
                    .edit_validation(0, area, Some(ValidationSettings::Criteria(settings)))
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(saved.get_formatted_cell_value(0, 2, 4).unwrap(), "08:30");
    }

    #[test]
    fn imported_bounds_preserve_warnings_when_copied_or_shifted() {
        let mut book = crate::book::blank();
        let xml = r#"<worksheet><extLst><ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="whole" operator="notBetween" showErrorMessage="1" errorStyle="warning" errorTitle="Conferir" error="Fora da política"><x14:formula1><xm:f>10</xm:f></x14:formula1><x14:formula2><xm:f>20</xm:f></x14:formula2><xm:sqref>A2:A3</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst></worksheet>"#;
        let rules = DataValidations::read(xml).unwrap().unwrap();
        let rendered = format!("<worksheet>{}</worksheet>", rules.render(true));
        assert!(DataValidations::read(&rendered).unwrap().as_ref() == Some(&rules));
        book.data_validations.insert(0, rules);
        let area = GridRange::between((2, 1), (3, 1));
        book.edit_value(0, 2, 1, "9".into()).unwrap();
        let block = book.copy_grid(0, area).unwrap();
        let (mut edit, _) = book.paste_grid(0, (4, 2), &block).unwrap();
        let ValueEntry::Confirm(confirm) = book.prepare_value_entry(0, 4, 2, "20".into()).unwrap()
        else {
            panic!("aviso esperado");
        };
        assert_eq!(confirm.title, "Conferir");
        assert_eq!(confirm.message, "Fora da política");
        assert_eq!(
            book.get_cell_value_by_index(0, 4, 2).unwrap(),
            CellValue::Number(9.)
        );
        edit.swap(&mut book);
        assert!(!book.has_validation_in_area(0, GridRange::between((4, 2), (5, 2))));
        let mut insertion = crate::book::insertion(&book, 0, 1, 1).unwrap();
        insertion.swap(&mut book).unwrap();
        assert!(book.validation_rule(0, 2, 1).is_none());
        assert!(matches!(
            book.prepare_value_entry(0, 3, 1, "10".into()).unwrap(),
            ValueEntry::Confirm(_)
        ));
    }

    #[test]
    fn length_validation_accepts_literal_text_but_rejects_a_formula_error() {
        let mut book = crate::book::blank();
        let area = GridRange::between((1, 1), (1, 1));
        book.edit_validation(
            0,
            area,
            Some(ValidationSettings::Criteria(CriteriaSettings {
                kind: ValidationKind::TextLength,
                operator: ValidationOperator::Greater,
                first: "0".into(),
                second: String::new(),
                allow_blank: true,
                alert: ListAlert::Stop,
            })),
        )
        .unwrap();
        book.edit_value(0, 1, 1, "'#DIV/0!".into()).unwrap();
        assert!(book.prepare_value_entry(0, 1, 1, "=1/0".into()).is_err());
        assert_eq!(
            book.get_cell_value_by_index(0, 1, 1).unwrap(),
            CellValue::String("#DIV/0!".into())
        );
    }
}
