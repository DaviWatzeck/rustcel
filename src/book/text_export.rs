use super::{
    Book, CellAreas, Delimiter, FileRevision, GridRange, LAST_COLUMN, LAST_ROW, Result,
    TextEncoding, lock_workbook_replacement,
};
use encoding_rs::WINDOWS_1252;
use ironcalc::base::{
    cell::CellValue,
    language::get_language,
    number_format::get_num_fmt,
    types::{Cell, CellType, Worksheet},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::Arc,
};

#[derive(Clone)]
pub enum TextExportArea {
    Sheet,
    Range(GridRange),
    Selection(Arc<CellAreas>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextExportValues {
    #[default]
    Formatted,
    Unformatted,
}

#[derive(Clone)]
pub struct TextExportOptions {
    pub area: TextExportArea,
    pub visible_only: bool,
    pub delimiter: Delimiter,
    pub encoding: TextEncoding,
    pub utf8_bom: bool,
    pub values: TextExportValues,
}

impl Default for TextExportOptions {
    fn default() -> Self {
        Self {
            area: TextExportArea::Sheet,
            visible_only: false,
            delimiter: Delimiter::Semicolon,
            encoding: TextEncoding::Utf8,
            utf8_bom: true,
            values: TextExportValues::Formatted,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextExportReport {
    pub rows: usize,
    pub columns: usize,
}

impl Book {
    pub fn text_export_filter_area(&self, sheet: u32, at: (i32, i32)) -> Option<GridRange> {
        self.active_filter_areas(sheet)
            .into_iter()
            .map(|filter| filter.range)
            .find(|area| area.contains(at.0, at.1))
            .or_else(|| {
                self.range_auto_filter(sheet)
                    .filter(|area| area.contains(at.0, at.1))
            })
            .or_else(|| {
                self.table_outlines(sheet)
                    .into_iter()
                    .map(|table| table.area)
                    .find(|area| area.contains(at.0, at.1))
            })
    }
}

struct Layout<'a> {
    range: GridRange,
    columns: Vec<i32>,
    hidden_rows: Vec<bool>,
    selection: Option<&'a CellAreas>,
}

impl<'a> Layout<'a> {
    fn new(sheet: &Worksheet, options: &'a TextExportOptions) -> Result<Self> {
        let (range, selection) = match &options.area {
            TextExportArea::Sheet => (used_data_range(sheet)?, None),
            TextExportArea::Range(range) => (*range, None),
            TextExportArea::Selection(area) => {
                if !area.has_matching_columns() {
                    return Err(
                        "A seleção precisa ter as mesmas colunas em todas as linhas.".into(),
                    );
                }
                (area.bounds(), Some(area.as_ref()))
            }
        };
        if range.top < 1
            || !(range.top..=LAST_ROW).contains(&range.bottom)
            || range.left < 1
            || !(range.left..=LAST_COLUMN).contains(&range.right)
        {
            return Err("O intervalo de exportação está fora dos limites da planilha.".into());
        }
        let mut hidden_columns = vec![false; (range.right - range.left + 1) as usize];
        let mut hidden_rows = vec![false; (range.bottom - range.top + 1) as usize];
        if options.visible_only {
            sheet.outline.rows.mark_hidden(range.top, &mut hidden_rows);
            sheet
                .outline
                .columns
                .mark_hidden(range.left, &mut hidden_columns);
            for column in sheet.cols.iter().filter(|column| column.hidden) {
                let first = column.min.max(range.left);
                let last = column.max.min(range.right);
                if first <= last {
                    hidden_columns[(first - range.left) as usize..=(last - range.left) as usize]
                        .fill(true);
                }
            }
            for row in &sheet.rows {
                if row.hidden && (range.top..=range.bottom).contains(&row.r) {
                    hidden_rows[(row.r - range.top) as usize] = true;
                }
            }
        }
        let columns: Vec<_> = (range.left..=range.right)
            .zip(hidden_columns)
            .filter_map(|(column, hidden)| {
                (!hidden && selection.is_none_or(|area| area.has_column(column))).then_some(column)
            })
            .collect();
        if columns.is_empty() {
            return Err("Não há colunas para exportar no intervalo escolhido.".into());
        }
        Ok(Self {
            range,
            columns,
            hidden_rows,
            selection,
        })
    }

    fn includes_row(&self, row: i32) -> bool {
        !self.hidden_rows[(row - self.range.top) as usize]
            && self.selection.is_none_or(|area| area.has_row(row))
    }
}

fn used_data_range(sheet: &Worksheet) -> Result<GridRange> {
    let mut last = (0, 0);
    for (row, column, cell) in sheet.sheet_data.cells() {
        if !matches!(&*cell, Cell::EmptyCell { .. }) {
            last = (row, last.1.max(column));
        }
    }
    if last.0 == 0 {
        return Err("A aba ativa está vazia.".into());
    }
    Ok(GridRange::between((1, 1), last))
}

/// Exports the selected area to a separate delimited file. An existing file
/// can only be replaced with a revision captured after choosing that file.
pub fn export_text(
    book: &Book,
    sheet: u32,
    options: &TextExportOptions,
    path: &Path,
    expected: Option<FileRevision>,
    mut progress: impl FnMut(u8),
) -> Result<TextExportReport> {
    if !path.extension().is_some_and(|ext| {
        ["csv", "tsv", "txt"]
            .into_iter()
            .any(|supported| ext.eq_ignore_ascii_case(supported))
    }) {
        return Err("Escolha um destino com extensão .csv, .tsv ou .txt.".into());
    }
    verify_destination(path, expected)?;
    let worksheet = book.workbook.worksheet(sheet)?;
    let layout = Layout::new(worksheet, options)?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    let stream = EncodedWriter::new(temporary.as_file_mut(), options.encoding, options.utf8_bom)
        .map_err(|error| error.to_string())?;
    let mut csv = csv::WriterBuilder::new()
        .delimiter(options.delimiter.byte())
        .terminator(csv::Terminator::CRLF)
        .buffer_capacity(64 * 1024)
        .from_writer(stream);
    let language = get_language(&book.get_language()).map_err(|error| error.to_string())?;
    let mut record = csv::ByteRecord::new();
    let conditional = !worksheet.conditional_formatting.is_empty();
    let mut rows = 0;
    let height = layout.range.bottom - layout.range.top + 1;
    for row in layout.range.top..=layout.range.bottom {
        if (row - layout.range.top) % 4096 == 0 {
            progress(((row - layout.range.top) * 97 / height) as u8);
        }
        if !layout.includes_row(row) {
            continue;
        }
        record.clear();
        let mut cells = worksheet
            .sheet_data
            .cells_in_row_between(row, layout.range.left, layout.range.right)
            .peekable();
        for &column in &layout.columns {
            while cells.peek().is_some_and(|(other, _)| *other < column) {
                cells.next();
            }
            let Some((_, stored)) = cells.next_if(|(other, _)| *other == column) else {
                record.push_field(b"");
                continue;
            };
            if let Cell::SharedString { si, .. } = &*stored {
                let value = book
                    .workbook
                    .shared_strings
                    .get(*si as usize)
                    .ok_or("Texto de célula ausente.")?;
                record.push_field(value.as_bytes());
                continue;
            }
            let value = match options.values {
                TextExportValues::Formatted => {
                    if conditional
                        && matches!(stored.get_type(), CellType::Number)
                        && let Some(style) =
                            book.get_conditional_style_for_cell(sheet, row, column)?
                        && let Some(base) = book
                            .workbook
                            .styles
                            .cell_xfs
                            .get(stored.get_style() as usize)
                        && !get_num_fmt(base.num_fmt_id, &book.workbook.styles.num_fmts)
                            .eq_ignore_ascii_case(&style.style.num_fmt)
                    {
                        book.get_formatted_cell_value_with_format(
                            sheet,
                            row,
                            column,
                            &style.style.num_fmt,
                        )?
                    } else {
                        book.format_cached_cell(&stored)?
                    }
                }
                TextExportValues::Unformatted => {
                    match stored.value(&book.workbook.shared_strings, language) {
                        CellValue::Number(value) => value.to_string(),
                        CellValue::Boolean(value) => if value { "TRUE" } else { "FALSE" }.into(),
                        CellValue::String(value) => value,
                        CellValue::None => String::new(),
                    }
                }
            };
            record.push_field(value.as_bytes());
        }
        csv.write_byte_record(&record)
            .map_err(|error| error.to_string())?;
        rows += 1;
    }
    if rows == 0 {
        return Err("Não há linhas para exportar no intervalo escolhido.".into());
    }
    csv.into_inner()
        .map_err(|error| error.to_string())?
        .finish()
        .map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    progress(98);
    if expected.is_some() {
        let _locked = lock_workbook_replacement(path).map_err(|error| error.to_string())?;
        verify_destination(path, expected)?;
        OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        temporary.persist(path).map_err(|error| error.to_string())?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.to_string())?;
    }
    progress(100);
    Ok(TextExportReport {
        rows,
        columns: layout.columns.len(),
    })
}

fn verify_destination(path: &Path, expected: Option<FileRevision>) -> Result<()> {
    let valid = match expected {
        Some(revision) => FileRevision::read(path).ok() == Some(revision),
        None => {
            matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        }
    };
    if valid {
        Ok(())
    } else {
        Err("O destino já existe ou mudou desde a seleção. Escolha o arquivo de exportação novamente.".into())
    }
}

struct EncodedWriter<W> {
    output: W,
    encoding: TextEncoding,
    partial: Vec<u8>,
    scratch: Vec<u8>,
}

impl<W: Write> EncodedWriter<W> {
    fn new(mut output: W, encoding: TextEncoding, utf8_bom: bool) -> io::Result<Self> {
        output.write_all(match encoding {
            TextEncoding::Utf8 if utf8_bom => b"\xef\xbb\xbf",
            TextEncoding::Utf16Le => b"\xff\xfe",
            TextEncoding::Utf16Be => b"\xfe\xff",
            _ => b"",
        })?;
        Ok(Self {
            output,
            encoding,
            partial: Vec::new(),
            scratch: Vec::new(),
        })
    }

    fn finish(&mut self) -> io::Result<()> {
        if !self.partial.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Texto UTF-8 incompleto.",
            ));
        }
        self.output.flush()
    }
}

impl<W: Write> Write for EncodedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.encoding == TextEncoding::Utf8 {
            return self.output.write(bytes);
        }
        let mut joined = std::mem::take(&mut self.partial);
        let input = if joined.is_empty() {
            bytes
        } else {
            joined.extend_from_slice(bytes);
            &joined
        };
        let (valid, remainder) = match std::str::from_utf8(input) {
            Ok(text) => (text, &[][..]),
            Err(error) if error.error_len().is_none() => {
                let (prefix, tail) = input.split_at(error.valid_up_to());
                (std::str::from_utf8(prefix).unwrap(), tail)
            }
            Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
        };
        self.partial.extend_from_slice(remainder);
        if self.encoding == TextEncoding::Windows1252 {
            let (encoded, _, unmappable) = WINDOWS_1252.encode(valid);
            if unmappable {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Alguns caracteres não cabem em Windows-1252. Selecione UTF-8 ou UTF-16.",
                ));
            }
            self.output.write_all(&encoded)?;
        } else {
            self.scratch.clear();
            for unit in valid.encode_utf16() {
                let pair = if self.encoding == TextEncoding::Utf16Le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                };
                self.scratch.extend_from_slice(&pair);
            }
            self.output.write_all(&self.scratch)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{CellScope, DelimitedSource, blank};
    use ironcalc::base::types::Style;

    #[test]
    fn exports_filtered_records_formula_results_and_quotes_from_a_table() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Visíveis.csv");
        let mut book = blank();
        book.paste_text(0, (8, 2), "Estado\tCódigo\tNota\tValor\tExtra\nNÃO\t'0007\tNota\t=25/2\tX\nSIM\t'0008\tOutra\t8\tY\nNÃO\t'0009\tOutra\t9\tZ").unwrap();
        book.update_cell_with_text(0, 9, 4, "Olá; \"Mundo\"\nLinha 2")
            .unwrap();
        book.set_cell_style(
            0,
            9,
            5,
            &Style {
                num_fmt: "0.00".into(),
                ..Style::default()
            },
        )
        .unwrap();
        let range = GridRange::between((8, 2), (11, 6));
        book.create_table(0, range, "Registros", true).unwrap();
        let target = book.filter_target(0, 8, 2).unwrap();
        book.apply_filter_values(target, vec!["NÃO".into()])
            .unwrap();
        book.set_row_hidden(0, 11, true).unwrap();
        book.set_column_hidden(0, 6, true).unwrap();
        assert_eq!(book.text_export_filter_area(0, (8, 2)), Some(range));
        let options = TextExportOptions {
            area: TextExportArea::Range(range),
            visible_only: true,
            ..Default::default()
        };
        let mut updates = Vec::new();
        let report = export_text(&book, 0, &options, &path, None, |percent| {
            updates.push(percent)
        })
        .unwrap();
        assert_eq!(
            report,
            TextExportReport {
                rows: 2,
                columns: 4
            }
        );
        assert_eq!(updates.last(), Some(&100));
        let contents = fs::read(&path).unwrap();
        assert!(contents.starts_with(b"\xef\xbb\xbf"));
        assert!(
            String::from_utf8(contents)
                .unwrap()
                .contains("\"Olá; \"\"Mundo\"\"\nLinha 2\"")
        );
        let (_, _, preview) = DelimitedSource::open(path).unwrap();
        assert_eq!(preview.rows[0], ["Estado", "Código", "Nota", "Valor"]);
        assert_eq!(
            preview.rows[1],
            ["NÃO", "0007", "Olá; \"Mundo\"\nLinha 2", "12,50"]
        );
        assert_eq!(
            book.get_cell_formula(0, 9, 5).unwrap().as_deref(),
            Some("=25/2")
        );
        assert_eq!(book.workbook.worksheets.len(), 1);

        let selection = Arc::new(
            book.select_visible_cells(0, CellScope::Range(range))
                .unwrap(),
        );
        let selected = directory.path().join("Seleção.tsv");
        let options = TextExportOptions {
            area: TextExportArea::Selection(selection),
            delimiter: Delimiter::Tab,
            encoding: TextEncoding::Utf16Le,
            values: TextExportValues::Unformatted,
            ..Default::default()
        };
        assert_eq!(
            export_text(&book, 0, &options, &selected, None, |_| {}).unwrap(),
            report
        );
        let (_, detected, preview) = DelimitedSource::open(selected).unwrap();
        assert_eq!(detected.encoding, TextEncoding::Utf16Le);
        assert_eq!(detected.delimiter, Delimiter::Tab);
        assert_eq!(preview.rows[1][3], "12.5");
    }

    #[test]
    fn encodes_text_strictly_and_never_clobbers_an_unverified_destination() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dados.csv");
        let mut book = blank();
        book.update_cell_with_text(0, 1, 1, "São Paulo").unwrap();
        let options = TextExportOptions {
            encoding: TextEncoding::Windows1252,
            ..Default::default()
        };
        export_text(&book, 0, &options, &path, None, |_| {}).unwrap();
        let saved = b"S\xe3o Paulo\r\n";
        assert_eq!(fs::read(&path).unwrap(), saved);
        let revision = FileRevision::read(&path).unwrap();
        book.update_cell_with_text(0, 1, 1, "🙂").unwrap();
        assert!(
            export_text(&book, 0, &options, &path, Some(revision), |_| {})
                .unwrap_err()
                .contains("Windows-1252")
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(export_text(&book, 0, &options, &path, None, |_| {}).is_err());
        let mut utf16 = Vec::new();
        let mut writer = EncodedWriter::new(&mut utf16, TextEncoding::Utf16Be, false).unwrap();
        let emoji = "🙂".as_bytes();
        writer.write_all(&emoji[..2]).unwrap();
        writer.write_all(&emoji[2..]).unwrap();
        writer.finish().unwrap();
        assert_eq!(utf16, [0xfe, 0xff, 0xd8, 0x3d, 0xde, 0x42]);
        fs::write(&path, b"alterado por outro programa").unwrap();
        assert!(export_text(&book, 0, &options, &path, Some(revision), |_| {}).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"alterado por outro programa");
        let current = FileRevision::read(&path).unwrap();
        let options = TextExportOptions {
            utf8_bom: false,
            ..Default::default()
        };
        export_text(&book, 0, &options, &path, Some(current), |_| {}).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "🙂\r\n");
    }

    #[test]
    fn preserves_sparse_coordinates_for_the_active_sheet_and_excludes_other_tabs() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Aba.csv");
        let mut book = blank();
        book.add_sheet("Dados").unwrap();
        book.update_cell_with_text(0, 1, 1, "Fora da aba").unwrap();
        book.update_cell_with_text(1, 3, 2, "Dentro da aba")
            .unwrap();
        let options = TextExportOptions {
            delimiter: Delimiter::Comma,
            utf8_bom: false,
            ..Default::default()
        };
        let report = export_text(&book, 1, &options, &path, None, |_| {}).unwrap();
        assert_eq!(
            report,
            TextExportReport {
                rows: 3,
                columns: 2
            }
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            ",\r\n,\r\n,Dentro da aba\r\n"
        );
    }
}
