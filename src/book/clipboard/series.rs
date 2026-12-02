use super::{
    BlockEdit, Book, Cell, CopyStyle, GridRange, MAX_COLUMN, MAX_ROW, Result, RichCell, WriteValue,
};
use crate::filter::uses_calendar_date;
use chrono::{Datelike, NaiveDate};
use ironcalc::base::{
    cell::CellValue,
    formatter::dates::{date_to_serial_number, excel_calendar_date},
    locale::{Locale, get_locale},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesLayout {
    Rows,
    Columns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateUnit {
    Day,
    Weekday,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesKind {
    Linear,
    Growth,
    Date(DateUnit),
    Auto,
}

#[derive(Clone, Copy)]
pub struct SeriesOptions {
    pub layout: SeriesLayout,
    pub kind: SeriesKind,
    pub step: f64,
    pub stop: Option<f64>,
    pub trend: bool,
}

impl SeriesOptions {
    pub fn parse_stop(kind: SeriesKind, text: &str) -> Option<f64> {
        let text = text.trim();
        if matches!(kind, SeriesKind::Date(_))
            && let Some(date) = ["%d/%m/%Y", "%Y-%m-%d"]
                .into_iter()
                .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
        {
            return calendar_serial(date.year(), date.month(), date.day()).map(|n| n as f64);
        }
        text.replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }

    fn validate(self, single: bool) -> Result<()> {
        if self.trend && !matches!(self.kind, SeriesKind::Linear | SeriesKind::Growth) {
            return Err("A tendência exige uma série linear ou de crescimento.".into());
        }
        if (!self.trend && !self.step.is_finite()) || self.stop.is_some_and(|v| !v.is_finite()) {
            return Err("Informe um incremento e um limite válidos.".into());
        }
        if matches!(self.kind, SeriesKind::Date(_))
            && (self.step.fract() != 0. || self.step.abs() > 2_958_465.)
        {
            return Err("Informe um incremento inteiro para as datas.".into());
        }
        if matches!(self.kind, SeriesKind::Date(_))
            && self
                .stop
                .is_some_and(|v| excel_calendar_date(v.floor() as i64).is_none())
        {
            return Err("Informe uma data de término dentro do calendário da planilha.".into());
        }
        if self.kind == SeriesKind::Growth && !self.trend && self.stop.is_some() && self.step < 0. {
            return Err(
                "Um fator de crescimento negativo exige seleção do intervalo, sem limite.".into(),
            );
        }
        if single && (self.trend || self.kind == SeriesKind::Auto || self.stop.is_none()) {
            return Err("Selecione um intervalo maior ou informe um limite para a série.".into());
        }
        Ok(())
    }
}

pub(super) enum SeriesValue<'a> {
    Number(f64, Option<&'a str>),
    Text(String),
}

enum Output {
    Number(f64, Option<usize>),
    Text(String),
    Copy(usize),
}

struct SeriesPlan {
    writes: Vec<(i32, i32, Output)>,
    sources: Vec<RichCell>,
    formats: Vec<String>,
}

impl SeriesPlan {
    fn push(&mut self, (row, column): (i32, i32), value: Output) {
        self.writes.push((row, column, value));
    }
}

impl Book {
    pub fn series_starts_with_date(&self, sheet: u32, row: i32, column: i32) -> Result<bool> {
        let format = self.get_style_for_cell(sheet, row, column)?.num_fmt;
        Ok(uses_calendar_date(&format))
    }

    pub fn fill_series(
        &mut self,
        sheet: u32,
        selection: GridRange,
        options: SeriesOptions,
    ) -> Result<(BlockEdit, Option<GridRange>)> {
        selection.validate()?;
        let single = selection.top == selection.bottom && selection.left == selection.right;
        options.validate(single)?;
        if !self.formula_values_current {
            self.evaluate();
        }
        let mut area = selection;
        if single {
            match options.layout {
                SeriesLayout::Columns => area.bottom = MAX_ROW,
                SeriesLayout::Rows => area.right = MAX_COLUMN,
            }
        }
        let sheet_data = self.workbook.worksheet(sheet)?;
        let mut hidden: Vec<_> = if self.active_saved_filter(sheet).is_some() {
            sheet_data
                .rows
                .iter()
                .filter(|row| row.hidden)
                .map(|row| row.r)
                .collect()
        } else {
            Vec::new()
        };
        hidden.sort_unstable();
        hidden.dedup();
        let visible_rows: Option<Vec<_>> = (!hidden.is_empty()).then(|| {
            (area.top..=area.bottom)
                .filter(|row| hidden.binary_search(row).is_err())
                .collect()
        });
        let height = visible_rows
            .as_ref()
            .map_or((area.bottom - area.top + 1) as usize, Vec::len);
        let row_at = |offset: usize| {
            visible_rows
                .as_ref()
                .map_or_else(|| area.top + offset as i32, |rows| rows[offset])
        };
        let width = (area.right - area.left + 1) as usize;
        let (lanes, length) = match options.layout {
            SeriesLayout::Columns => (width, height),
            SeriesLayout::Rows => (height, width),
        };
        let locale = get_locale(&self.get_locale())?;
        let mut plan = SeriesPlan {
            writes: Vec::new(),
            sources: Vec::new(),
            formats: Vec::new(),
        };
        let mut usable_lanes = 0;
        for lane in 0..lanes {
            let position = |offset| match options.layout {
                SeriesLayout::Columns => (row_at(offset), area.left + lane as i32),
                SeriesLayout::Rows => (row_at(lane), area.left + offset as i32),
            };
            if length == 0 {
                break;
            }
            let usable = if options.kind == SeriesKind::Auto {
                self.plan_automatic_series(sheet, length, position, locale, &mut plan)?
            } else {
                self.plan_number_series(sheet, length, position, options, &mut plan)?
            };
            usable_lanes += usize::from(usable);
        }
        if usable_lanes == 0 {
            return Err(if options.trend {
                "A tendência exige pelo menos dois valores iniciais válidos na mesma linha ou coluna."
            } else {
                "Informe um valor inicial para a série na primeira célula da seleção."
            }.into());
        }
        let mut destination = selection;
        for &(row, column, _) in &plan.writes {
            destination.bottom = destination.bottom.max(row);
            destination.right = destination.right.max(column);
            if sheet_data
                .merged_cells
                .iter()
                .any(|merge| merge.contains(row, column))
            {
                return Err("O preenchimento em série exige células sem mesclagens.".into());
            }
        }
        let SeriesPlan {
            writes,
            sources,
            formats,
        } = plan;
        let values = writes.into_iter().map(|(row, column, value)| {
            let write = match value {
                Output::Number(value, format) => WriteValue::Series(SeriesValue::Number(
                    value,
                    format.map(|idx| formats[idx].as_str()),
                )),
                Output::Text(text) => WriteValue::Series(SeriesValue::Text(text)),
                Output::Copy(index) => WriteValue::Copied(&sources[index], CopyStyle::Source),
            };
            (row, column, write)
        });
        let edit = self.write_block(sheet, values, &[], &[])?;
        Ok((edit, (destination != selection).then_some(destination)))
    }

    fn plan_number_series(
        &self,
        sheet: u32,
        length: usize,
        position: impl Fn(usize) -> (i32, i32),
        options: SeriesOptions,
        plan: &mut SeriesPlan,
    ) -> Result<bool> {
        let (row, col) = position(0);
        let value = |index| -> Result<Option<f64>> {
            let (row, col) = position(index);
            Ok(match self.get_cell_value_by_index(sheet, row, col)? {
                CellValue::Number(value) if value.is_finite() => Some(value),
                _ => None,
            })
        };
        let (generator, start) = if options.trend {
            let mut regression = Regression::default();
            for index in 0..length {
                if let Some(value) = value(index)? {
                    let transformed = if options.kind == SeriesKind::Growth {
                        if value <= 0. {
                            return Err(
                                "A tendência de crescimento exige valores positivos.".into()
                            );
                        }
                        value.ln()
                    } else {
                        value
                    };
                    regression.add(index as f64, transformed);
                }
            }
            let Some((first, step)) = regression.fit() else {
                return Ok(false);
            };
            (
                Generator::Trend {
                    first,
                    step,
                    exponential: options.kind == SeriesKind::Growth,
                },
                0,
            )
        } else {
            let Some(first) = value(0)? else {
                return Ok(false);
            };
            (
                Generator::Fixed {
                    first,
                    step: options.step,
                    kind: options.kind,
                },
                1,
            )
        };
        let date = matches!(options.kind, SeriesKind::Date(_));
        let format = self.get_style_for_cell(sheet, row, col)?.num_fmt;
        let format = if date && !uses_calendar_date(&format) {
            "dd/mm/yyyy".into()
        } else {
            format
        };
        let format = (!format.eq_ignore_ascii_case("general")).then(|| {
            let index = plan.formats.len();
            plan.formats.push(format);
            index
        });
        let initial = generator
            .value(0)
            .ok_or("O valor inicial está fora dos limites da série.")?;
        let direction = generator.value(1).unwrap_or(initial) - initial;
        let mut last = initial;
        for index in start..length {
            let value = generator
                .value(index)
                .ok_or("A série ultrapassa os valores válidos da planilha.")?;
            if let Some(stop) = options.stop {
                let tolerance = if date {
                    0.
                } else {
                    f64::EPSILON * 4. * value.abs().max(stop.abs()).max(f64::MIN_POSITIVE)
                };
                let at_limit = (value - stop).abs() <= tolerance;
                if !at_limit
                    && ((direction > 0. && value > stop)
                        || (direction < 0. && value < stop)
                        || direction == 0.)
                {
                    break;
                }
                if at_limit {
                    plan.push(position(index), Output::Number(stop, format));
                    break;
                }
            }
            plan.push(position(index), Output::Number(value, format));
            if options.stop.is_some() && value == last {
                break;
            }
            last = value;
        }
        Ok(true)
    }

    fn plan_automatic_series(
        &self,
        sheet: u32,
        length: usize,
        position: impl Fn(usize) -> (i32, i32),
        locale: &Locale,
        plan: &mut SeriesPlan,
    ) -> Result<bool> {
        let first = plan.sources.len();
        for index in 0..length {
            let (row, col) = position(index);
            let cell = RichCell::capture(self, sheet, row, col)?
                .ok_or("A série inclui uma fórmula matricial ou seus resultados.")?;
            if !cell.has_value() {
                break;
            }
            plan.sources.push(cell);
        }
        let count = plan.sources.len() - first;
        if count == 0 {
            return Ok(false);
        }
        if count == length {
            plan.sources.truncate(first);
            return Ok(true);
        }
        let seeds = &plan.sources[first..];
        let numbers = seeds.iter().map(|seed| match seed.value {
            Some(Cell::NumberCell { v, .. }) => Some(v),
            _ => None,
        });
        if let Some(numbers) = numbers.collect::<Option<Vec<_>>>() {
            let (row, col) = position(0);
            let format = self.get_style_for_cell(sheet, row, col)?.num_fmt;
            let date = uses_calendar_date(&format);
            let index = plan.formats.len();
            plan.formats.push(format);
            let mut regression = Regression::default();
            for (index, &value) in numbers.iter().enumerate() {
                regression.add(index as f64, value);
            }
            let (first, step) = regression
                .fit()
                .unwrap_or((numbers[0], if date { 1. } else { 0. }));
            for offset in count..length {
                let value = step.mul_add(offset as f64, first);
                if !value.is_finite() || date && excel_calendar_date(value.floor() as i64).is_none()
                {
                    return Err("A série ultrapassa os valores válidos da planilha.".into());
                }
                plan.push(position(offset), Output::Number(value, Some(index)));
            }
        } else {
            let texts = seeds
                .iter()
                .map(|seed| {
                    let Some(Cell::SharedString { si, .. }) = seed.value else {
                        return None;
                    };
                    self.workbook
                        .shared_strings
                        .get(si as usize)
                        .map(String::as_str)
                })
                .collect::<Option<Vec<_>>>();
            let pattern = texts
                .as_ref()
                .and_then(|texts| TextPattern::infer(texts, locale));
            for offset in count..length {
                let value = match pattern.as_ref() {
                    Some(pattern) => Output::Text(pattern.value(offset)?),
                    None => Output::Copy(first + offset % count),
                };
                plan.push(position(offset), value);
            }
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Regression {
    n: f64,
    x: f64,
    y: f64,
    xx: f64,
    xy: f64,
}

impl Regression {
    fn add(&mut self, x: f64, y: f64) {
        self.n += 1.;
        let dx = x - self.x;
        let dy = y - self.y;
        self.x += dx / self.n;
        self.y += dy / self.n;
        self.xx += dx * (x - self.x);
        self.xy += dx * (y - self.y);
    }

    fn fit(&self) -> Option<(f64, f64)> {
        if self.n < 2. || self.xx == 0. {
            return None;
        }
        let slope = self.xy / self.xx;
        let intercept = self.y - slope * self.x;
        Some((intercept, slope))
    }
}

enum Generator {
    Fixed {
        first: f64,
        step: f64,
        kind: SeriesKind,
    },
    Trend {
        first: f64,
        step: f64,
        exponential: bool,
    },
}

impl Generator {
    fn value(&self, index: usize) -> Option<f64> {
        let value = match *self {
            Self::Fixed { first, step, kind } => match kind {
                SeriesKind::Linear => step.mul_add(index as f64, first),
                SeriesKind::Growth => first * step.powi(index as i32),
                SeriesKind::Date(unit) => shift_date(first, step as i64 * index as i64, unit)?,
                SeriesKind::Auto => unreachable!("automatic series has a separate pattern"),
            },
            Self::Trend {
                first,
                step,
                exponential,
            } => {
                let value = step.mul_add(index as f64, first);
                if exponential { value.exp() } else { value }
            }
        };
        value.is_finite().then_some(value)
    }
}

fn calendar_serial(year: i32, month: u32, day: u32) -> Option<i64> {
    if !(1900..=9999).contains(&year) {
        return None;
    }
    match (year, month, day) {
        (1900, 1, 0) => Some(0),
        (1900, 2, 29) => Some(60),
        _ => {
            let value = date_to_serial_number(day, month, year).ok()?;
            Some(i64::from(value) - i64::from(year == 1900 && month <= 2))
        }
    }
}

fn shift_date(value: f64, delta: i64, unit: DateUnit) -> Option<f64> {
    let serial = value.floor() as i64;
    let (year, month, day) = excel_calendar_date(serial)?;
    let shifted = match unit {
        DateUnit::Day => serial.checked_add(delta)?,
        DateUnit::Weekday => shift_weekdays(serial, delta),
        DateUnit::Month | DateUnit::Year if delta == 0 => serial,
        DateUnit::Month | DateUnit::Year => {
            let months = if unit == DateUnit::Year {
                delta.checked_mul(12)?
            } else {
                delta
            };
            let index = i64::from(year) * 12 + i64::from(month) - 1 + months;
            let year = i32::try_from(index.div_euclid(12)).ok()?;
            let month = index.rem_euclid(12) as u32 + 1;
            (1..=day.max(1))
                .rev()
                .find_map(|day| calendar_serial(year, month, day))?
        }
    };
    excel_calendar_date(shifted)?;
    Some(shifted as f64 + value.fract())
}

fn shift_weekdays(serial: i64, delta: i64) -> i64 {
    if delta == 0 {
        return serial;
    }
    // Excel weekday indices are Sunday-first and include its fictitious leap day.
    let weekday = (serial + 6).rem_euclid(7);
    let (origin, weekday) = match (weekday, delta.is_positive()) {
        (0, true) => (serial - 2, 5),
        (6, true) => (serial - 1, 5),
        (0, false) => (serial + 1, 1),
        (6, false) => (serial + 2, 1),
        _ => (serial, weekday),
    };
    let index = weekday - 1 + delta;
    origin - (weekday - 1) + index.div_euclid(5) * 7 + index.rem_euclid(5)
}

enum TextPattern<'a> {
    Calendar {
        names: &'a [String],
        first: usize,
        step: usize,
        uppercase: bool,
    },
    Suffix {
        prefix: &'a str,
        number: i64,
        width: usize,
        step: i64,
    },
}

impl<'a> TextPattern<'a> {
    fn infer(texts: &[&'a str], locale: &'a Locale) -> Option<Self> {
        let sample = texts[0];
        for names in [
            &locale.dates.months,
            &locale.dates.months_short,
            &locale.dates.day_names,
            &locale.dates.day_names_short,
        ] {
            let indices = texts
                .iter()
                .map(|text| {
                    let text = text.to_lowercase();
                    names.iter().position(|name| name == &text)
                })
                .collect::<Option<Vec<_>>>();
            if let Some(indices) = indices {
                let size = names.len();
                let first = indices[0];
                let step = indices
                    .get(1)
                    .map_or(1, |second| (second + size - first) % size);
                if indices
                    .iter()
                    .enumerate()
                    .all(|(i, &index)| index == (first + step * i) % size)
                {
                    return Some(Self::Calendar {
                        names,
                        first,
                        step,
                        uppercase: sample.chars().next().is_some_and(char::is_uppercase),
                    });
                }
            }
        }
        let (prefix, number, width) = numeric_suffix(sample)?;
        let next = texts.get(1).and_then(|text| numeric_suffix(text));
        let step = next.map_or(Some(1), |(_, value, _)| value.checked_sub(number))?;
        texts
            .iter()
            .enumerate()
            .all(|(index, text)| {
                numeric_suffix(text).is_some_and(|(other, value, _)| {
                    other == prefix
                        && step
                            .checked_mul(index as i64)
                            .and_then(|n| number.checked_add(n))
                            == Some(value)
                })
            })
            .then_some(Self::Suffix {
                prefix,
                number,
                width,
                step,
            })
    }

    fn value(&self, offset: usize) -> Result<String> {
        match *self {
            Self::Calendar {
                names,
                first,
                step,
                uppercase,
            } => {
                let name = &names[(first + step * offset) % names.len()];
                let mut chars = name.chars();
                Ok(if uppercase {
                    chars
                        .next()
                        .into_iter()
                        .flat_map(char::to_uppercase)
                        .collect::<String>()
                        + chars.as_str()
                } else {
                    name.clone()
                })
            }
            Self::Suffix {
                prefix,
                number,
                width,
                step,
            } => {
                let value = step
                    .checked_mul(offset as i64)
                    .and_then(|offset| number.checked_add(offset))
                    .ok_or("O número no texto ultrapassa os limites da série.")?;
                Ok(format!("{prefix}{value:0width$}"))
            }
        }
    }
}

fn numeric_suffix(text: &str) -> Option<(&str, i64, usize)> {
    let end = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let prefix = &text[..end];
    let suffix = &text[end..];
    (!prefix.is_empty()).then_some((prefix, suffix.parse().ok()?, suffix.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::blank;

    fn options(kind: SeriesKind) -> SeriesOptions {
        SeriesOptions {
            layout: SeriesLayout::Columns,
            kind,
            step: 1.,
            stop: None,
            trend: false,
        }
    }

    fn number(book: &Book, row: i32, col: i32) -> f64 {
        let CellValue::Number(number) = book.get_cell_value_by_index(0, row, col).unwrap() else {
            panic!("expected a numeric value at ({row}, {col})");
        };
        number
    }

    #[test]
    fn one_seed_expands_to_a_decimal_limit_and_undo_restores_overwritten_data() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, 0.1).unwrap();
        book.update_cell_with_number(0, 3, 1, 99.).unwrap();
        book.update_cell_with_number(0, 4, 1, 77.).unwrap();
        let mut opts = options(SeriesKind::Linear);
        opts.step = 0.1;
        opts.stop = Some(0.3);
        let (mut edit, extended) = book
            .fill_series(0, GridRange::between((1, 1), (1, 1)), opts)
            .unwrap();
        assert_eq!(extended, Some(GridRange::between((1, 1), (3, 1))));
        assert_eq!(number(&book, 2, 1), 0.2);
        assert_eq!(number(&book, 3, 1), 0.3);
        assert_eq!(number(&book, 4, 1), 77.);
        edit.swap(&mut book);
        assert_eq!(
            book.get_cell_value_by_index(0, 2, 1).unwrap(),
            CellValue::None
        );
        assert_eq!(number(&book, 3, 1), 99.);
    }

    #[test]
    fn fills_rows_with_growth_and_fits_linear_and_exponential_trends() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "2\n3\t5\t8\n2\t\t8").unwrap();
        let mut opts = options(SeriesKind::Growth);
        opts.layout = SeriesLayout::Rows;
        opts.step = 1.5;
        book.fill_series(0, GridRange::between((1, 1), (1, 4)), opts)
            .unwrap();
        assert_eq!(number(&book, 1, 4), 6.75);

        opts.trend = true;
        opts.kind = SeriesKind::Linear;
        book.fill_series(0, GridRange::between((2, 1), (2, 5)), opts)
            .unwrap();
        assert!((number(&book, 2, 1) - 17. / 6.).abs() < 1e-12);
        assert!((number(&book, 2, 5) - 77. / 6.).abs() < 1e-12);

        opts.kind = SeriesKind::Growth;
        book.fill_series(0, GridRange::between((3, 1), (3, 4)), opts)
            .unwrap();
        assert!((number(&book, 3, 2) - 4.).abs() < 1e-12);
        assert!((number(&book, 3, 4) - 16.).abs() < 1e-12);
    }

    #[test]
    fn dates_preserve_month_end_and_skip_weekends() {
        let mut book = blank();
        let serial = |y, m, d| calendar_serial(y, m, d).unwrap() as f64;
        book.update_cell_with_number(0, 1, 1, serial(2024, 1, 31))
            .unwrap();
        book.update_cell_with_number(0, 1, 2, serial(2024, 3, 1))
            .unwrap();
        let bounds = |column| GridRange::between((1, column), (4, column));
        book.fill_series(0, bounds(1), options(SeriesKind::Date(DateUnit::Month)))
            .unwrap();
        book.fill_series(0, bounds(2), options(SeriesKind::Date(DateUnit::Weekday)))
            .unwrap();
        assert_eq!(number(&book, 2, 1), serial(2024, 2, 29));
        assert_eq!(number(&book, 3, 1), serial(2024, 3, 31));
        assert_eq!(number(&book, 4, 1), serial(2024, 4, 30));
        assert_eq!(number(&book, 2, 2), serial(2024, 3, 4));
        assert_eq!(number(&book, 4, 2), serial(2024, 3, 6));
        assert!(book.series_starts_with_date(0, 4, 2).unwrap());
        assert_eq!(
            shift_date(serial(2024, 3, 3), -1, DateUnit::Weekday),
            Some(serial(2024, 3, 1))
        );
        assert_eq!(
            shift_date(serial(2024, 2, 29), 1, DateUnit::Year),
            Some(serial(2025, 2, 28))
        );
        assert_eq!(shift_date(59., 1, DateUnit::Day), Some(60.));
    }

    #[test]
    fn automatic_fill_continues_text_patterns_and_rebases_scalar_formulas() {
        let mut book = blank();
        book.paste_text(0, (1, 1), "5\t=A1+1\tNF-007\tJaneiro\n7")
            .unwrap();
        book.fill_series(
            0,
            GridRange::between((1, 1), (4, 4)),
            options(SeriesKind::Auto),
        )
        .unwrap();
        assert_eq!(number(&book, 4, 1), 11.);
        assert_eq!(number(&book, 4, 2), 12.);
        assert_eq!(book.get_localized_cell_content(0, 4, 2).unwrap(), "=A4+1");
        assert_eq!(book.get_formatted_cell_value(0, 4, 3).unwrap(), "NF-010");
        assert_eq!(book.get_formatted_cell_value(0, 4, 4).unwrap(), "Abril");
    }

    #[test]
    fn an_invalid_series_leaves_the_original_selection_intact() {
        let mut book = blank();
        book.update_cell_with_number(0, 1, 1, calendar_serial(9999, 12, 30).unwrap() as f64)
            .unwrap();
        book.update_cell_with_text(0, 2, 1, "Manter").unwrap();
        let result = book.fill_series(
            0,
            GridRange::between((1, 1), (3, 1)),
            options(SeriesKind::Date(DateUnit::Day)),
        );
        assert!(result.is_err());
        assert_eq!(book.get_formatted_cell_value(0, 2, 1).unwrap(), "Manter");
    }
}
