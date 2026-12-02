use super::{BlockEdit, Book, GridRange, MAX_COLUMN, MAX_ROW, Result, WriteValue};
use ironcalc::base::{cell::CellValue, types::Cell};
use std::collections::BTreeMap;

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
    as_text: bool,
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
        as_text: bool,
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
            let parsed = split
                .split(&text)
                .map_err(|error| format!("Linha {row} · {error}"))?;
            width = width.max(parsed.len());
            fields.insert(destination.0 + row - source.top, parsed);
        }
        if fields.is_empty() {
            return Err("A seleção está vazia.".into());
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
            as_text,
        })
    }

    pub fn apply_text_columns(&mut self, plan: TextColumnsPlan) -> Result<(BlockEdit, GridRange)> {
        let TextColumnsPlan {
            sheet,
            area,
            fields,
            blanks,
            as_text,
            ..
        } = plan;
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
                        let value = if as_text || text.starts_with(['=', '\'']) {
                            format!("'{text}")
                        } else {
                            text
                        };
                        Some((row, area.left + index as i32, WriteValue::Input(value)))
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
            .plan_text_columns(0, source, target, &split, false)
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
            .plan_text_columns(0, source, target, &split, true)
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
}
