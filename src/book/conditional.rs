use super::{Book, GridRange, Result};
use crate::xlsx_filter::coordinate;
use ironcalc::base::{
    cf_types::{CfRule, CfRuleInput, ConditionalFormatting, ValueOperator},
    expressions::utils::number_to_column,
    locale::get_locale,
    types::{Color, Dxf, DxfFont, Fill},
};

pub struct ConditionalEdit {
    sheet: u32,
    other: Vec<ConditionalFormatting>,
}

impl ConditionalEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let worksheet = book.workbook.worksheet_mut(self.sheet)?;
        std::mem::swap(&mut worksheet.conditional_formatting, &mut self.other);
        book.model.evaluate_conditional_formatting();
        Ok(())
    }
}

#[derive(PartialEq)]
pub struct ValueRule {
    pub range: String,
    pub operator: ValueOperator,
    pub first: f64,
    pub second: Option<f64>,
    pub stop_if_true: bool,
}

impl ValueRule {
    pub fn normalize_range(input: &str) -> Result<String> {
        HighlightRule::normalize_range(input)
    }
}

#[derive(PartialEq)]
pub enum HighlightCondition {
    Value {
        operator: ValueOperator,
        first: f64,
        second: Option<f64>,
    },
    Duplicate,
    Unique,
    Formula(String),
}

#[derive(PartialEq)]
pub struct HighlightRule {
    pub range: String,
    pub condition: HighlightCondition,
    pub stop_if_true: bool,
}

impl From<ValueRule> for HighlightRule {
    fn from(rule: ValueRule) -> Self {
        Self {
            range: rule.range,
            condition: HighlightCondition::Value {
                operator: rule.operator,
                first: rule.first,
                second: rule.second,
            },
            stop_if_true: rule.stop_if_true,
        }
    }
}

impl HighlightRule {
    pub fn normalize_range(input: &str) -> Result<String> {
        let invalid = "Informe um intervalo como A1:B10. Separe vários intervalos com espaços.";
        let mut areas = Vec::new();
        for part in input
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
            .filter(|part| !part.is_empty())
        {
            let part = part.to_ascii_uppercase();
            let (first, last) = part.split_once(':').unwrap_or((&part, &part));
            let range = GridRange::between(
                coordinate(first).ok_or(invalid)?,
                coordinate(last).ok_or(invalid)?,
            );
            let start = format!("{}{}", number_to_column(range.left).unwrap(), range.top);
            areas.push(if (range.top, range.left) == (range.bottom, range.right) {
                start
            } else {
                format!(
                    "{start}:{}{}",
                    number_to_column(range.right).unwrap(),
                    range.bottom
                )
            });
        }
        if areas.is_empty() {
            return Err(invalid.into());
        }
        Ok(areas.join(" "))
    }

    fn input(self, locale: &str, format: Dxf) -> Result<CfRuleInput> {
        let stop_if_true = self.stop_if_true;
        Ok(match self.condition {
            HighlightCondition::Value {
                operator,
                first,
                second,
            } => {
                let uses_second =
                    matches!(operator, ValueOperator::Between | ValueOperator::NotBetween);
                if !first.is_finite()
                    || uses_second != second.is_some()
                    || second.is_some_and(|n| !n.is_finite())
                {
                    return Err("Informe os limites numéricos da regra.".into());
                }
                let decimal = &get_locale(locale)
                    .map_err(|_| "Localidade inválida para a regra.")?
                    .numbers
                    .symbols
                    .decimal;
                let number = |value: f64| value.to_string().replace('.', decimal);
                CfRuleInput::CellIs {
                    operator,
                    formula: number(first),
                    formula2: second.map(number),
                    format,
                    stop_if_true,
                }
            }
            HighlightCondition::Duplicate => CfRuleInput::DuplicateValues {
                format,
                stop_if_true,
            },
            HighlightCondition::Unique => CfRuleInput::UniqueValues {
                format,
                stop_if_true,
            },
            HighlightCondition::Formula(formula) => {
                let formula = formula.trim();
                if formula
                    .strip_prefix('=')
                    .is_none_or(|body| body.trim().is_empty())
                {
                    return Err("Digite uma fórmula começando com =.".into());
                }
                CfRuleInput::Formula {
                    formula: formula.into(),
                    format,
                    stop_if_true,
                }
            }
        })
    }
}

fn set_colors(format: &mut Dxf, (fill, text): (Color, Color)) {
    format.fill = Some(Fill { color: fill });
    format.font.get_or_insert_with(DxfFont::default).color = text;
}

impl Book {
    pub fn highlight_rule(&self, sheet: u32, index: usize) -> Option<HighlightRule> {
        let rule = self
            .workbook
            .worksheet(sheet)
            .ok()?
            .conditional_formatting
            .get(index)?;
        let (condition, stop_if_true) = match &rule.cf_rule {
            CfRule::CellIs { .. } => {
                return self.value_conditional_rule(sheet, index).map(Into::into);
            }
            CfRule::DuplicateValues { stop_if_true, .. } => {
                (HighlightCondition::Duplicate, *stop_if_true)
            }
            CfRule::UniqueValues { stop_if_true, .. } => {
                (HighlightCondition::Unique, *stop_if_true)
            }
            CfRule::Formula { stop_if_true, .. } => {
                let view = self
                    .get_conditional_formatting_list(sheet)
                    .ok()?
                    .into_iter()
                    .find(|view| view.index == index)?;
                let CfRule::Formula { formula, .. } = view.cf_rule else {
                    return None;
                };
                let formula = if formula.starts_with('=') {
                    formula
                } else {
                    format!("={formula}")
                };
                (HighlightCondition::Formula(formula), *stop_if_true)
            }
            _ => return None,
        };
        Some(HighlightRule {
            range: rule.range.clone(),
            condition,
            stop_if_true,
        })
    }

    pub fn value_conditional_rule(&self, sheet: u32, index: usize) -> Option<ValueRule> {
        let rule = self
            .workbook
            .worksheet(sheet)
            .ok()?
            .conditional_formatting
            .get(index)?;
        let CfRule::CellIs {
            operator,
            formula,
            formula2,
            stop_if_true,
            ..
        } = &rule.cf_rule
        else {
            return None;
        };
        let number = |text: &str| {
            text.trim()
                .trim_start_matches('=')
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
        };
        let second = match formula2 {
            Some(text) => Some(number(text)?),
            None => None,
        };
        Some(ValueRule {
            range: rule.range.clone(),
            operator: operator.clone(),
            first: number(formula)?,
            second,
            stop_if_true: *stop_if_true,
        })
    }

    fn change_conditional_rules(
        &mut self,
        sheet: u32,
        change: impl FnOnce(&mut Book) -> Result<()>,
    ) -> Result<Option<ConditionalEdit>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        let other = worksheet.conditional_formatting.clone();
        change(self)?;
        if self.workbook.worksheet(sheet)?.conditional_formatting == other {
            return Ok(None);
        }
        self.model.evaluate_conditional_formatting();
        Ok(Some(ConditionalEdit { sheet, other }))
    }

    pub fn add_value_rule(
        &mut self,
        sheet: u32,
        rule: ValueRule,
        colors: (Color, Color),
    ) -> Result<Option<ConditionalEdit>> {
        self.add_highlight_rule(sheet, rule.into(), colors)
    }

    pub fn add_highlight_rule(
        &mut self,
        sheet: u32,
        rule: HighlightRule,
        colors: (Color, Color),
    ) -> Result<Option<ConditionalEdit>> {
        let range = HighlightRule::normalize_range(&rule.range)?;
        let mut format = Dxf::default();
        set_colors(&mut format, colors);
        let input = rule.input(&self.get_locale(), format)?;
        self.change_conditional_rules(sheet, |book| {
            book.model
                .add_conditional_formatting(sheet, &range, input)?;
            Ok(())
        })
    }

    pub fn edit_value_rule(
        &mut self,
        sheet: u32,
        index: usize,
        rule: ValueRule,
        colors: Option<(Color, Color)>,
    ) -> Result<Option<ConditionalEdit>> {
        if self.value_conditional_rule(sheet, index).is_none() {
            return Err("Escolha uma regra com limites numéricos fixos.".into());
        }
        self.edit_highlight_rule(sheet, index, rule.into(), colors)
    }

    pub fn edit_highlight_rule(
        &mut self,
        sheet: u32,
        index: usize,
        mut rule: HighlightRule,
        colors: Option<(Color, Color)>,
    ) -> Result<Option<ConditionalEdit>> {
        let current = self
            .highlight_rule(sheet, index)
            .ok_or("Este tipo de regra ainda não pode ser editado.")?;
        if current == rule && colors.is_none() {
            return Ok(None);
        }
        if rule.range != current.range {
            rule.range = HighlightRule::normalize_range(&rule.range)?;
        }
        let range = rule.range.clone();
        let mut format = self
            .get_dxf_for_conditional_formatting(sheet, index)?
            .unwrap_or_default();
        if let Some(colors) = colors {
            set_colors(&mut format, colors);
        }
        let input = rule.input(&self.get_locale(), format)?;
        self.change_conditional_rules(sheet, |book| {
            book.model
                .update_conditional_formatting(sheet, index, &range, input)?;
            Ok(())
        })
    }

    pub fn move_conditional_rule(
        &mut self,
        sheet: u32,
        index: usize,
        raise: bool,
    ) -> Result<Option<ConditionalEdit>> {
        self.change_conditional_rules(sheet, |book| {
            if raise {
                book.model
                    .raise_conditional_formatting_priority(sheet, index)
            } else {
                book.model
                    .lower_conditional_formatting_priority(sheet, index)
            }
        })
    }

    pub fn remove_conditional_rule(
        &mut self,
        sheet: u32,
        index: usize,
    ) -> Result<Option<ConditionalEdit>> {
        self.change_conditional_rules(sheet, |book| {
            book.model.delete_conditional_formatting(sheet, index)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill_is(book: &Book, row: i32, column: i32, color: &Color) -> bool {
        book.get_extended_style_for_cell(0, row, column)
            .unwrap()
            .style
            .fill
            .color
            == *color
    }

    fn palette() -> (Color, Color) {
        (
            Color::from_rgb("#F5E1DE").unwrap(),
            Color::from_rgb("#752E2A").unwrap(),
        )
    }

    #[test]
    fn frequency_rules_cover_sparse_and_overlapping_areas_and_respect_wildcards() {
        let mut book = crate::book::blank();
        book.paste_text(0, (1, 1), "A*\nabc\nRUST\nrust\nsolo")
            .unwrap();
        book.update_cell_with_text(0, 1_048_576, 16_384, "Rust")
            .unwrap();
        let (fill, text) = palette();
        let rule = HighlightRule {
            range: "A1:XFD1048576;A5:B5".into(),
            condition: HighlightCondition::Duplicate,
            stop_if_true: false,
        };
        let mut edit = book
            .add_highlight_rule(0, rule, (fill.clone(), text))
            .unwrap()
            .unwrap();
        for row in [1, 3, 4] {
            assert!(fill_is(&book, row, 1, &fill));
        }
        assert!(!fill_is(&book, 5, 1, &fill));
        assert!(!fill_is(&book, 6, 1, &fill));
        assert!(fill_is(&book, 1_048_576, 16_384, &fill));
        edit.swap(&mut book).unwrap();
        assert!(!fill_is(&book, 1, 1, &fill));
        edit.swap(&mut book).unwrap();
        assert!(fill_is(&book, 4, 1, &fill));
        let mut rule = book.highlight_rule(0, 0).unwrap();
        rule.condition = HighlightCondition::Unique;
        rule.stop_if_true = true;
        book.edit_highlight_rule(0, 0, rule, None).unwrap().unwrap();
        assert!(fill_is(&book, 5, 1, &fill));
        assert!(!fill_is(&book, 1, 1, &fill));
        assert!(!fill_is(&book, 3, 1, &fill));
        assert!(!fill_is(&book, 6, 1, &fill));
        assert!(book.highlight_rule(0, 0).unwrap().stop_if_true);
    }

    #[test]
    fn localized_formula_formats_only_its_areas_and_reopens_from_xlsx() {
        let mut book = crate::book::blank();
        for (row, value) in [(4, 2.), (5, 2.75), (6, 5.)] {
            book.update_cell_with_number(0, row, 2, value).unwrap();
        }
        let (fill, text) = palette();
        let rule = HighlightRule {
            range: "$D$4:$E$6 G4:G6".into(),
            condition: HighlightCondition::Formula("=$B4>=2,5".into()),
            stop_if_true: true,
        };
        book.add_highlight_rule(0, rule, (fill.clone(), text))
            .unwrap()
            .unwrap();
        assert!(!fill_is(&book, 4, 4, &fill));
        assert!(fill_is(&book, 5, 4, &fill));
        assert!(fill_is(&book, 5, 7, &fill));
        assert!(!fill_is(&book, 5, 6, &fill));
        book.update_cell_with_number(0, 4, 2, 3.).unwrap();
        book.evaluate();
        assert!(fill_is(&book, 4, 4, &fill));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("regra-formula.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (mut book, limitations) = crate::book::open(&path).unwrap();
        assert!(limitations.is_empty(), "{limitations:?}");
        assert!(fill_is(&book, 4, 4, &fill));
        assert!(fill_is(&book, 6, 7, &fill));
        assert!(!fill_is(&book, 6, 6, &fill));
        let mut rule = book.highlight_rule(0, 0).unwrap();
        assert!(rule.stop_if_true);
        assert!(rule.condition == HighlightCondition::Formula("=$B4>=2,5".into()));
        rule.range = "D4:D6".into();
        rule.condition = HighlightCondition::Formula("=$B4>=4".into());
        let mut edit = book.edit_highlight_rule(0, 0, rule, None).unwrap().unwrap();
        assert!(!fill_is(&book, 4, 4, &fill));
        assert!(fill_is(&book, 6, 4, &fill));
        assert!(!fill_is(&book, 6, 7, &fill));
        edit.swap(&mut book).unwrap();
        assert!(fill_is(&book, 6, 7, &fill));
    }

    #[test]
    fn an_invalid_formula_rule_does_not_create_a_format_or_change_the_rules() {
        let mut book = crate::book::blank();
        let before = book.workbook.styles.dxfs.len();
        let result = book.add_highlight_rule(
            0,
            HighlightRule {
                range: "A1:A2".into(),
                condition: HighlightCondition::Formula("=1+*".into()),
                stop_if_true: false,
            },
            palette(),
        );
        assert!(result.is_err());
        assert!(book.get_conditional_formatting_list(0).unwrap().is_empty());
        assert_eq!(book.workbook.styles.dxfs.len(), before);
    }

    #[test]
    fn editing_and_reordering_preserves_imported_format_and_stops_lower_rules() {
        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 1, 1, 25.).unwrap();
        book.update_cell_with_number(0, 1, 2, 12.).unwrap();
        let red = Color::from_rgb("#F5E1DE").unwrap();
        let green = Color::from_rgb("#E0F0E6").unwrap();
        book.add_conditional_formatting(
            0,
            "A1:B1",
            CfRuleInput::CellIs {
                operator: ValueOperator::GreaterThan,
                formula: "10".into(),
                formula2: None,
                format: Dxf {
                    fill: Some(Fill { color: red.clone() }),
                    font: Some(DxfFont {
                        b: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                stop_if_true: false,
            },
        )
        .unwrap();
        book.add_value_rule(
            0,
            ValueRule {
                range: "A1:B1".into(),
                operator: ValueOperator::GreaterThan,
                first: 20.,
                second: None,
                stop_if_true: false,
            },
            (green.clone(), Color::None),
        )
        .unwrap();
        let style = |book: &Book, row, column| {
            book.get_extended_style_for_cell(0, row, column)
                .unwrap()
                .style
        };
        assert_eq!(style(&book, 1, 1).fill.color, green);
        assert!(style(&book, 1, 1).font.b);
        assert!(book.move_conditional_rule(0, 1, true).unwrap().is_none());
        let mut rule = book.value_conditional_rule(0, 1).unwrap();
        rule.range = "$A$1 c4".into();
        rule.first = 15.5;
        rule.stop_if_true = true;
        let mut edit = book.edit_value_rule(0, 1, rule, None).unwrap().unwrap();
        assert_eq!(style(&book, 1, 1).fill.color, green);
        assert!(!style(&book, 1, 1).font.b);
        assert_eq!(style(&book, 1, 2).fill.color, red);
        edit.swap(&mut book).unwrap();
        assert!(style(&book, 1, 1).font.b);
        edit.swap(&mut book).unwrap();
        assert!(!style(&book, 1, 1).font.b);
        let mut move_rule = book.move_conditional_rule(0, 1, false).unwrap().unwrap();
        assert_eq!(style(&book, 1, 1).fill.color, red);
        assert!(style(&book, 1, 1).font.b);
        move_rule.swap(&mut book).unwrap();
        assert_eq!(style(&book, 1, 1).fill.color, green);
        assert!(!style(&book, 1, 1).font.b);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prioridade.xlsx");
        crate::book::save(&book, &path).unwrap();
        let (saved, limits) = crate::book::open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        let rules = saved.get_conditional_formatting_list(0).unwrap();
        let first = saved.value_conditional_rule(0, rules[0].index).unwrap();
        assert_eq!(first.range, "A1 C4");
        assert_eq!(first.first, 15.5);
        assert!(first.stop_if_true);
        assert_eq!(style(&saved, 1, 1).fill.color, green);
        assert!(!style(&saved, 1, 1).font.b);
    }

    #[test]
    fn numeric_rule_accepts_the_entire_sheet_with_sparse_data() {
        let mut book = crate::book::blank();
        book.update_cell_with_number(0, 12, 3, -1.).unwrap();
        book.update_cell_with_number(0, 1_048_576, 16_384, -2.)
            .unwrap();
        let fill = Color::from_rgb("#FFF0D1").unwrap();
        book.add_value_rule(
            0,
            ValueRule {
                range: "A1:XFD1048576".into(),
                operator: ValueOperator::Between,
                first: -3.25,
                second: Some(-1.25),
                stop_if_true: false,
            },
            (fill.clone(), Color::None),
        )
        .unwrap();
        assert_eq!(
            book.get_extended_style_for_cell(0, 12, 3)
                .unwrap()
                .style
                .fill
                .color,
            Color::None
        );
        assert_eq!(
            book.get_extended_style_for_cell(0, 1_048_576, 16_384)
                .unwrap()
                .style
                .fill
                .color,
            fill
        );
    }
}
