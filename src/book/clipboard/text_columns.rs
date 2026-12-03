use super::{
    BlockEdit, Book, GridRange, MAX_COLUMN, MAX_ROW, Result, WriteValue, series::SeriesValue,
};
use crate::book::text_import::calendar_serial;
use chrono::NaiveDate;
use ironcalc::base::{cell::CellValue, types::Cell};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitColumnFormat {
    #[default]
    General,
    Text,
    Date(SplitDateOrder),
    Skip,
}

impl SplitColumnFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "Geral",
            Self::Text => "Texto",
            Self::Date(order) => order.label(),
            Self::Skip => "Pular",
        }
    }

    fn write(self, text: String) -> WriteValue<'static> {
        match self {
            Self::Date(order) => match order.parse(&text) {
                Some(serial) => WriteValue::Series(SeriesValue::Number(serial, Some("dd/mm/yyyy"))),
                None => WriteValue::Series(SeriesValue::Text(text)),
            },
            Self::Text => WriteValue::Series(SeriesValue::Text(text)),
            Self::General if text.starts_with(['=', '\'']) => {
                WriteValue::Series(SeriesValue::Text(text))
            }
            Self::General => WriteValue::Input(text),
            Self::Skip => unreachable!("skipped fields are removed during planning"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDateOrder {
    Dmy,
    Mdy,
    Ymd,
    Dym,
    Myd,
    Ydm,
}

impl SplitDateOrder {
    pub const ALL: [Self; 6] = [
        Self::Dmy,
        Self::Mdy,
        Self::Ymd,
        Self::Dym,
        Self::Myd,
        Self::Ydm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dmy => "Data DMA",
            Self::Mdy => "Data MDA",
            Self::Ymd => "Data AMD",
            Self::Dym => "Data DAM",
            Self::Myd => "Data MAD",
            Self::Ydm => "Data ADM",
        }
    }

    fn parse(self, text: &str) -> Option<f64> {
        let (day, month, year) = match self {
            Self::Dmy => (0, 1, 2),
            Self::Mdy => (1, 0, 2),
            Self::Ymd => (2, 1, 0),
            Self::Dym => (0, 2, 1),
            Self::Myd => (2, 0, 1),
            Self::Ydm => (1, 2, 0),
        };
        let text = text.trim();
        let mut values = [""; 3];
        if matches!(text.len(), 6 | 8) && text.bytes().all(|byte| byte.is_ascii_digit()) {
            let mut rest = text;
            for (index, value) in values.iter_mut().enumerate() {
                (*value, rest) = rest.split_at(if index == year && text.len() == 8 {
                    4
                } else {
                    2
                });
            }
        } else {
            let mut parts = text.split(['/', '-', '.']);
            for value in &mut values {
                *value = parts.next()?.trim();
            }
            if parts.next().is_some() {
                return None;
            }
        }
        if !values
            .iter()
            .all(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return None;
        }
        let year_text = values[year];
        let year_value: i32 = year_text.parse().ok()?;
        let year = match year_text.len() {
            2 if year_value <= 29 => 2000 + year_value,
            2 => 1900 + year_value,
            4 => year_value,
            _ => return None,
        };
        calendar_serial(NaiveDate::from_ymd_opt(
            year,
            values[month].parse().ok()?,
            values[day].parse().ok()?,
        )?)
    }
}

#[derive(Clone)]
pub enum TextSplit {
    Delimited {
        delimiters: Vec<char>,
        qualifier: Option<char>,
        combine: bool,
    },
    Fixed(Vec<usize>),
}

impl TextSplit {
    pub fn split(&self, text: &str) -> Result<Vec<String>> {
        match self {
            Self::Delimited {
                delimiters,
                qualifier,
                combine,
            } => {
                if delimiters.is_empty()
                    || qualifier.is_some_and(|quote| delimiters.contains(&quote))
                {
                    return Err("Escolha um separador diferente do qualificador de texto.".into());
                }
                let mut fields = Vec::new();
                let mut field = String::new();
                let mut chars = text.chars().peekable();
                let mut quoted = false;
                let mut start = true;
                while let Some(ch) = chars.next() {
                    if quoted {
                        if *qualifier == Some(ch) {
                            if chars.next_if_eq(&ch).is_some() {
                                field.push(ch);
                            } else {
                                quoted = false;
                            }
                        } else {
                            field.push(ch);
                        }
                    } else if delimiters.contains(&ch) {
                        fields.push(std::mem::take(&mut field));
                        if *combine {
                            while chars.next_if(|next| delimiters.contains(next)).is_some() {}
                        }
                        start = true;
                        continue;
                    } else if start && *qualifier == Some(ch) {
                        quoted = true;
                    } else {
                        field.push(ch);
                    }
                    start = false;
                }
                if quoted {
                    return Err("Há um campo com aspas sem fechamento.".into());
                }
                fields.push(field);
                Ok(fields)
            }
            Self::Fixed(breaks) => {
                if breaks.is_empty()
                    || breaks[0] == 0
                    || breaks.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err("Informe posições crescentes a partir de 1, como 5 12.".into());
                }
                let mut fields = Vec::with_capacity(breaks.len() + 1);
                let mut offsets = text
                    .char_indices()
                    .map(|(index, _)| index)
                    .chain([text.len()]);
                let mut before = 0;
                let mut start = 0;
                for &position in breaks {
                    let end = offsets.nth(position - before).unwrap_or(text.len());
                    fields.push(text[start..end].trim().to_owned());
                    before = position.saturating_add(1);
                    start = end;
                }
                fields.push(text[start..].trim().to_owned());
                Ok(fields)
            }
        }
    }
}

pub struct TextColumnsPlan {
    sheet: u32,
    area: GridRange,
    fields: BTreeMap<i32, Vec<String>>,
    blanks: Vec<(i32, i32)>,
    pub overwrites: usize,
    formats: Vec<SplitColumnFormat>,
}

impl Book {
    fn text_column_value(&self, sheet: u32, row: i32, col: i32) -> Result<String> {
        match self.get_cell_value_by_index(sheet, row, col)? {
            CellValue::None => Ok(String::new()),
            CellValue::String(text) => Ok(text),
            _ => self.get_formatted_cell_value(sheet, row, col),
        }
    }

    pub fn text_columns_sample(&self, sheet: u32, source: GridRange) -> Result<Vec<(i32, String)>> {
        let worksheet = self.workbook.worksheet(sheet)?;
        worksheet
            .sheet_data
            .row_indices_in_band(source.left, source.left)
            .skip_while(|&row| row < source.top)
            .take_while(|&row| row <= source.bottom)
            .filter_map(
                |row| match self.text_column_value(sheet, row, source.left) {
                    Ok(text) if text.is_empty() => None,
                    Ok(text) => Some(Ok((row, text))),
                    Err(error) => Some(Err(error)),
                },
            )
            .take(6)
            .collect()
    }

    pub fn plan_text_columns(
        &self,
        sheet: u32,
        source: GridRange,
        destination: (i32, i32),
        split: &TextSplit,
        formats: &[SplitColumnFormat],
    ) -> Result<TextColumnsPlan> {
        if source.left != source.right
            || !(1..=MAX_COLUMN).contains(&source.left)
            || !(1..=source.bottom).contains(&source.top)
            || source.bottom > MAX_ROW
        {
            return Err("Selecione os dados de uma única coluna.".into());
        }
        let worksheet = self.workbook.worksheet(sheet)?;
        let mut fields = BTreeMap::new();
        let mut width = 0;
        let height = (source.bottom - source.top + 1) as usize;
        GridRange::for_block(destination, height, 1)?;
        let format = |index| formats.get(index).copied().unwrap_or_default();
        let mut input_width = 0;
        for row in worksheet
            .sheet_data
            .row_indices_in_band(source.left, source.left)
            .skip_while(|&row| row < source.top)
            .take_while(|&row| row <= source.bottom)
        {
            let text = self.text_column_value(sheet, row, source.left)?;
            if text.is_empty() {
                continue;
            }
            let mut parsed = split
                .split(&text)
                .map_err(|error| format!("Linha {row} · {error}"))?;
            input_width = input_width.max(parsed.len());
            let mut index = 0;
            parsed.retain(|_| {
                let keep = format(index) != SplitColumnFormat::Skip;
                index += 1;
                keep
            });
            width = width.max(parsed.len());
            fields.insert(destination.0 + row - source.top, parsed);
        }
        if fields.is_empty() {
            return Err("A seleção está vazia.".into());
        }
        if width == 0 {
            return Err("Escolha pelo menos um campo para gravar no destino.".into());
        }
        let area = GridRange::for_block(destination, height, width)?;
        let in_place = destination == (source.top, source.left);
        let mut blanks = Vec::new();
        let mut overwrites = 0;
        let data = &worksheet.sheet_data;
        for row in data
            .row_indices_in_band(area.left, area.right)
            .skip_while(|&row| row < area.top)
            .take_while(|&row| row <= area.bottom)
        {
            for (col, cell) in data.cells_in_row_between(row, area.left, area.right) {
                if matches!(cell.as_ref(), Cell::EmptyCell { .. })
                    && !worksheet.links.contains_key(&(row, col))
                {
                    continue;
                }
                let has_output = fields
                    .get(&row)
                    .and_then(|values| values.get((col - area.left) as usize))
                    .is_some_and(|field| !field.is_empty());
                if !has_output {
                    blanks.push((row, col));
                }
                if !in_place || col != source.left || cell.has_formula() {
                    overwrites += 1;
                }
            }
        }
        for &(row, col) in worksheet
            .links
            .keys()
            .filter(|&&(row, col)| area.contains(row, col))
        {
            if worksheet.cell(row, col).is_some() {
                continue;
            }
            if !fields
                .get(&row)
                .and_then(|values| values.get((col - area.left) as usize))
                .is_some_and(|field| !field.is_empty())
            {
                blanks.push((row, col));
            }
            if !in_place || col != source.left {
                overwrites += 1;
            }
        }
        Ok(TextColumnsPlan {
            sheet,
            area,
            fields,
            blanks,
            overwrites,
            formats: (0..input_width)
                .map(format)
                .filter(|format| *format != SplitColumnFormat::Skip)
                .collect(),
        })
    }

    pub fn apply_text_columns(&mut self, plan: TextColumnsPlan) -> Result<(BlockEdit, GridRange)> {
        let TextColumnsPlan {
            sheet,
            area,
            fields,
            blanks,
            formats,
            ..
        } = plan;
        let formats = &formats;
        let writes = fields
            .into_iter()
            .flat_map(|(row, values)| {
                values
                    .into_iter()
                    .enumerate()
                    .filter_map(move |(index, text)| {
                        if text.is_empty() {
                            return None;
                        }
                        Some((row, area.left + index as i32, formats[index].write(text)))
                    })
            })
            .chain(
                blanks
                    .into_iter()
                    .map(|(row, col)| (row, col, WriteValue::Input(String::new()))),
            );
        self.write_block(sheet, writes, &[], &[])
            .map(|edit| (edit, area))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimited_conversion_matches_ragged_and_blank_rows_in_excel() {
        let mut book = crate::book::blank();
        for (row, text) in [
            (1, "001;\"Revisão; área\";1,5"),
            (2, "Unico;fim"),
            (4, "a;;c"),
        ] {
            book.update_cell_with_text(0, row, 1, text).unwrap();
        }
        for row in 1..=4 {
            for col in 3..=5 {
                book.update_cell_with_text(0, row, col, "ANTERIOR").unwrap();
            }
        }
        let split = TextSplit::Delimited {
            delimiters: vec![';'],
            qualifier: Some('"'),
            combine: false,
        };
        let source = GridRange::between((1, 1), (4, 1));
        let target = (1, 3);
        let plan = book
            .plan_text_columns(0, source, target, &split, &[])
            .unwrap();
        assert_eq!(plan.overwrites, 12);
        let (mut edit, range) = book.apply_text_columns(plan).unwrap();
        assert_eq!(range, GridRange::between((1, 3), (4, 5)));
        let value = |book: &Book, row, col| book.get_cell_value_by_index(0, row, col).unwrap();
        assert_eq!(value(&book, 1, 3), CellValue::Number(1.));
        assert_eq!(
            value(&book, 1, 4),
            CellValue::String("Revisão; área".into())
        );
        assert_eq!(value(&book, 1, 5), CellValue::Number(1.5));
        for cell in [(2, 5), (3, 3), (3, 4), (3, 5), (4, 4)] {
            assert_eq!(value(&book, cell.0, cell.1), CellValue::None);
        }
        edit.swap(&mut book);
        assert_eq!(value(&book, 3, 4), CellValue::String("ANTERIOR".into()));
        let plan = book
            .plan_text_columns(0, source, target, &split, &[SplitColumnFormat::Text; 3])
            .unwrap();
        book.apply_text_columns(plan).unwrap();
        assert_eq!(value(&book, 1, 3), CellValue::String("001".into()));
    }

    #[test]
    fn fixed_width_counts_characters_and_quotes_preserve_separators() {
        assert_eq!(
            TextSplit::Fixed(vec![3, 5, 12]).split("001ÄBCD").unwrap(),
            ["001", "ÄB", "CD", ""]
        );
        let split = TextSplit::Delimited {
            delimiters: vec![';', '|'],
            qualifier: Some('"'),
            combine: true,
        };
        assert_eq!(
            split.split("a;;|\"b;c\"\"d\";e").unwrap(),
            ["a", "b;c\"d", "e"]
        );
        assert!(split.split("a;\"sem fim").is_err());
    }

    #[test]
    fn field_formats_survive_xlsx_and_skips_do_not_expand_the_destination() {
        let mut book = crate::book::blank();
        for (row, text) in [
            (1, "001;ignorar;03/12/2026;1,5"),
            (2, "=1+2;ignorar;31/02/2026;2,5"),
            (3, "003;ignorar"),
        ] {
            book.update_cell_with_text(0, row, 1, text).unwrap();
            book.update_cell_with_text(0, row, 6, "Fora").unwrap();
        }
        let source = GridRange::between((1, 1), (3, 1));
        let split = TextSplit::Delimited {
            delimiters: vec![';'],
            qualifier: Some('"'),
            combine: false,
        };
        let plan = book
            .plan_text_columns(
                0,
                source,
                (1, 3),
                &split,
                &[
                    SplitColumnFormat::Text,
                    SplitColumnFormat::Skip,
                    SplitColumnFormat::Date(SplitDateOrder::Dmy),
                ],
            )
            .unwrap();
        assert_eq!(plan.overwrites, 0);
        let (mut edit, range) = book.apply_text_columns(plan).unwrap();
        assert_eq!(range, GridRange::between((1, 3), (3, 5)));
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("convertido.xlsx");
        crate::book::save(&book, &file).unwrap();
        let (saved, limitations) = crate::book::open(&file).unwrap();
        assert!(limitations.is_empty());
        let value = |book: &Book, row, col| book.get_cell_value_by_index(0, row, col).unwrap();
        assert_eq!(value(&saved, 1, 3), CellValue::String("001".into()));
        assert_eq!(value(&saved, 1, 4), CellValue::Number(46359.));
        assert_eq!(
            saved.get_formatted_cell_value(0, 1, 4).unwrap(),
            "03/12/2026"
        );
        assert_eq!(value(&saved, 1, 5), CellValue::Number(1.5));
        assert_eq!(value(&saved, 2, 3), CellValue::String("=1+2".into()));
        assert_eq!(value(&saved, 2, 4), CellValue::String("31/02/2026".into()));
        assert_eq!(value(&saved, 3, 4), CellValue::None);
        assert_eq!(value(&saved, 3, 6), CellValue::String("Fora".into()));
        edit.swap(&mut book);
        assert_eq!(value(&book, 1, 3), CellValue::None);
        assert_eq!(value(&book, 1, 4), CellValue::None);
        assert_eq!(value(&book, 1, 6), CellValue::String("Fora".into()));
        let all_skipped = [SplitColumnFormat::Skip; 4];
        assert!(
            book.plan_text_columns(0, source, (1, 3), &split, &all_skipped)
                .is_err()
        );
    }

    #[test]
    fn explicit_dates_handle_order_and_reject_impossible_days() {
        let expected = calendar_serial(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap());
        for (order, text) in [
            (SplitDateOrder::Dmy, "03/12/2026"),
            (SplitDateOrder::Mdy, "12/03/26"),
            (SplitDateOrder::Ymd, "20261203"),
            (SplitDateOrder::Dym, "03.2026.12"),
            (SplitDateOrder::Myd, "12-2026-03"),
            (SplitDateOrder::Ydm, "260312"),
        ] {
            assert_eq!(order.parse(text), expected);
        }
        assert_eq!(SplitDateOrder::Dmy.parse("29/02/2026"), None);
        assert_eq!(SplitDateOrder::Ymd.parse("2026-12-03-1"), None);
    }
}
