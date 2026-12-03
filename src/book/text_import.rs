use super::{Book, CreateTableEdit, FileRevision, GridRange, LAST_COLUMN, LAST_ROW, Result};
use chrono::{Datelike, NaiveDate};
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, WINDOWS_1252};
use encoding_rs_io::DecodeReaderBytesBuilder;
use ironcalc::base::{
    formatter::dates::date_to_serial_number,
    types::{Cell, SheetData, Style, Worksheet},
};
use std::{
    cell::Cell as Counter,
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    rc::Rc,
};

const SAMPLE_ROWS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delimiter {
    Semicolon,
    Comma,
    Tab,
    Pipe,
}

impl Delimiter {
    pub const ALL: [Self; 4] = [Self::Semicolon, Self::Comma, Self::Tab, Self::Pipe];

    pub(super) fn byte(self) -> u8 {
        match self {
            Self::Semicolon => b';',
            Self::Comma => b',',
            Self::Tab => b'\t',
            Self::Pipe => b'|',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Semicolon => "Ponto e vírgula",
            Self::Comma => "Vírgula",
            Self::Tab => "Tabulação",
            Self::Pipe => "Barra vertical",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Windows1252,
    Utf16Le,
    Utf16Be,
}

impl TextEncoding {
    pub const ALL: [Self; 4] = [Self::Utf8, Self::Windows1252, Self::Utf16Le, Self::Utf16Be];

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Windows1252 => "Windows-1252",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    fn decoder(self) -> Option<&'static Encoding> {
        match self {
            Self::Utf8 => None,
            Self::Windows1252 => Some(WINDOWS_1252),
            Self::Utf16Le => Some(UTF_16LE),
            Self::Utf16Be => Some(UTF_16BE),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextColumn {
    #[default]
    Automatic,
    Text,
    Number,
    Date,
}

impl TextColumn {
    pub const ALL: [Self; 4] = [Self::Automatic, Self::Text, Self::Number, Self::Date];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automático",
            Self::Text => "Texto",
            Self::Number => "Número",
            Self::Date => "Data",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextLocale {
    #[default]
    Brazil,
    UnitedStates,
}

#[derive(Clone)]
pub struct TextImportOptions {
    pub delimiter: Delimiter,
    pub encoding: TextEncoding,
    pub has_headers: bool,
    pub locale: TextLocale,
    pub default_kind: TextColumn,
    pub columns: HashMap<usize, TextColumn>,
}

pub struct TextPreview {
    pub rows: Vec<Vec<String>>,
    pub width: usize,
}

#[derive(Clone)]
pub struct DelimitedSource {
    path: PathBuf,
    revision: FileRevision,
    length: u64,
}

struct CountingReader<R> {
    inner: R,
    read: Rc<Counter<u64>>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, target: &mut [u8]) -> std::io::Result<usize> {
        let count = self.inner.read(target)?;
        self.read.set(self.read.get() + count as u64);
        Ok(count)
    }
}

fn reader<R: Read>(
    input: R,
    encoding: TextEncoding,
    delimiter: Delimiter,
) -> Result<csv::Reader<impl Read>> {
    let decoded = DecodeReaderBytesBuilder::new()
        .encoding(encoding.decoder())
        .bom_sniffing(false)
        .strip_bom(true)
        .build(input);
    let mut decoded = BufReader::with_capacity(64 * 1024, decoded);
    let bytes = decoded.fill_buf().map_err(|error| error.to_string())?;
    if let Some((_, length)) = separator_hint(bytes) {
        decoded.consume(length);
    }
    Ok(csv::ReaderBuilder::new()
        .delimiter(delimiter.byte())
        .has_headers(false)
        .flexible(true)
        .from_reader(decoded))
}

fn separator_hint(bytes: &[u8]) -> Option<(Delimiter, usize)> {
    let rest = bytes.strip_prefix(b"sep=")?;
    let delimiter = Delimiter::ALL
        .into_iter()
        .find(|d| rest.first() == Some(&d.byte()))?;
    let length = match rest.get(1..) {
        Some(b"") => 5,
        Some([b'\r', b'\n', ..]) => 7,
        Some([b'\n' | b'\r', ..]) => 6,
        _ => return None,
    };
    Some((delimiter, length))
}

impl DelimitedSource {
    pub fn open(path: PathBuf) -> Result<(Self, TextImportOptions, TextPreview)> {
        let revision = FileRevision::read(&path).map_err(|error| error.to_string())?;
        let mut file = File::open(&path).map_err(|error| error.to_string())?;
        let length = file.metadata().map_err(|error| error.to_string())?.len();
        let mut prefix = Vec::new();
        file.by_ref()
            .take(64 * 1024)
            .read_to_end(&mut prefix)
            .map_err(|error| error.to_string())?;
        let encoding = if prefix.starts_with(b"\xff\xfe") {
            TextEncoding::Utf16Le
        } else if prefix.starts_with(b"\xfe\xff") {
            TextEncoding::Utf16Be
        } else if prefix.starts_with(b"\xef\xbb\xbf")
            || std::str::from_utf8(&prefix).is_ok()
            || std::str::from_utf8(&prefix)
                .is_err_and(|error| length > prefix.len() as u64 && error.error_len().is_none())
        {
            TextEncoding::Utf8
        } else {
            TextEncoding::Windows1252
        };
        let source = Self {
            path,
            revision,
            length,
        };
        let mut decoded_prefix = Vec::new();
        DecodeReaderBytesBuilder::new()
            .encoding(encoding.decoder())
            .bom_sniffing(false)
            .strip_bom(true)
            .build(prefix.as_slice())
            .take(16)
            .read_to_end(&mut decoded_prefix)
            .map_err(|error| error.to_string())?;
        let delimiter = if let Some((hint, _)) = separator_hint(&decoded_prefix) {
            hint
        } else {
            let preferred = if source.path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("tsv") || ext.eq_ignore_ascii_case("txt")
            }) {
                Delimiter::Tab
            } else {
                Delimiter::Semicolon
            };
            let mut best = (0, 0, 0, false);
            let mut delimiter = preferred;
            for candidate in Delimiter::ALL {
                let options = source.options(encoding, candidate);
                if let Ok(sample) = source.preview(&options) {
                    let mut counts = HashMap::new();
                    for row in &sample.rows {
                        *counts.entry(row.len()).or_insert(0) += 1;
                    }
                    for (width, occurrences) in counts {
                        if width < 2 {
                            continue;
                        }
                        let score = (
                            occurrences * 100 / sample.rows.len(),
                            occurrences,
                            width,
                            candidate == preferred,
                        );
                        if score > best {
                            best = score;
                            delimiter = candidate;
                        }
                    }
                }
            }
            delimiter
        };
        let options = source.options(encoding, delimiter);
        let preview = source.preview(&options)?;
        Ok((source, options, preview))
    }

    fn options(&self, encoding: TextEncoding, delimiter: Delimiter) -> TextImportOptions {
        TextImportOptions {
            delimiter,
            encoding,
            has_headers: true,
            locale: TextLocale::Brazil,
            default_kind: TextColumn::Automatic,
            columns: HashMap::new(),
        }
    }

    pub fn filename(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    fn input(&self) -> Result<File> {
        self.check_revision()?;
        File::open(&self.path).map_err(|error| error.to_string())
    }

    fn check_revision(&self) -> Result<()> {
        if FileRevision::read(&self.path).ok() == Some(self.revision) {
            Ok(())
        } else {
            Err("O arquivo de texto mudou. Selecione-o novamente para conferir a prévia.".into())
        }
    }

    pub fn preview(&self, options: &TextImportOptions) -> Result<TextPreview> {
        let mut rows = Vec::new();
        let mut width = 0;
        for record in reader(self.input()?, options.encoding, options.delimiter)?
            .records()
            .take(SAMPLE_ROWS)
        {
            let record = record.map_err(read_error)?;
            width = width.max(record.len());
            validate_width(width)?;
            rows.push(
                record
                    .iter()
                    .map(|field| {
                        let end = field.floor_char_boundary(192);
                        if end == field.len() {
                            field.to_owned()
                        } else {
                            format!("{}…", &field[..end])
                        }
                    })
                    .collect(),
            );
        }
        if rows.is_empty() {
            return Err("O arquivo não contém registros.".into());
        }
        self.check_revision()?;
        Ok(TextPreview { rows, width })
    }

    fn read_data(
        &self,
        options: &TextImportOptions,
        mut progress: impl FnMut(u8),
    ) -> Result<ImportData> {
        let consumed = Rc::new(Counter::new(0));
        let input = CountingReader {
            inner: self.input()?,
            read: Rc::clone(&consumed),
        };
        let mut csv = reader(input, options.encoding, options.delimiter)?;
        let mut record = csv::StringRecord::new();
        let mut data = ImportData::default();
        let mut row = if options.has_headers { 1 } else { 2 };
        let mut cells = Vec::new();
        while csv.read_record(&mut record).map_err(read_error)? {
            if row > LAST_ROW {
                return Err(
                    "O arquivo tem mais linhas do que cabem na planilha com o cabeçalho.".into(),
                );
            }
            data.width = data.width.max(record.len());
            validate_width(data.width)?;
            data.column_widths.resize(data.width, 0.);
            let record_number = row - i32::from(!options.has_headers);
            cells.clear();
            for (index, value) in record.iter().enumerate() {
                if value.is_empty() {
                    continue;
                }
                let size = value.encode_utf16().count();
                if size > 32_767
                    || (row == 1 && value.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n')))
                    || value.chars().any(|c| !matches!(c, '\t' | '\r' | '\n' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
                {
                    return Err(format!("Registro {record_number}, coluna {} contém texto incompatível com uma célula XLSX.", index + 1));
                }
                let kind = if row == 1 {
                    TextColumn::Text
                } else {
                    options
                        .columns
                        .get(&index)
                        .copied()
                        .unwrap_or(options.default_kind)
                };
                let cell = data.cell(value, kind, options.locale);
                let width = if matches!(&cell, Cell::NumberCell { s: -1, .. }) {
                    132.
                } else if row <= 40 {
                    let padding = if row == 1 { 28. } else { 12. };
                    size.min(28) as f64 * 8. + padding
                } else {
                    0.
                };
                data.column_widths[index] = data.column_widths[index].max(width);
                cells.push((index as i32 + 1, cell));
            }
            data.sheet.set_row(row, cells.drain(..));
            row += 1;
            if row % 4096 == 0 && self.length > 0 {
                progress((consumed.get().saturating_mul(95) / self.length).min(95) as u8);
            }
        }
        if data.width == 0 {
            return Err("O arquivo não contém registros.".into());
        }
        data.last_row = row - 1;
        self.check_revision()?;
        Ok(data)
    }
}

fn validate_width(width: usize) -> Result<()> {
    if width > LAST_COLUMN as usize {
        Err("O arquivo tem mais colunas do que cabem na planilha.".into())
    } else {
        Ok(())
    }
}

fn read_error(error: csv::Error) -> String {
    format!("Falha ao ler o arquivo de texto. {error}")
}

#[derive(Default)]
struct ImportData {
    sheet: SheetData,
    strings: HashMap<String, i32>,
    has_dates: bool,
    last_row: i32,
    width: usize,
    column_widths: Vec<f64>,
    retained: usize,
}

impl ImportData {
    fn cell(&mut self, value: &str, kind: TextColumn, locale: TextLocale) -> Cell {
        if matches!(kind, TextColumn::Automatic | TextColumn::Date)
            && let Some(date) = date_value(value.trim(), locale)
        {
            self.has_dates = true;
            return Cell::NumberCell { v: date, s: -1 };
        }
        if matches!(kind, TextColumn::Automatic | TextColumn::Number)
            && let Some(number) = number_value(value.trim(), locale, kind == TextColumn::Automatic)
        {
            return Cell::NumberCell { v: number, s: 0 };
        }
        if matches!(kind, TextColumn::Number | TextColumn::Date) {
            self.retained += 1;
        }
        let next = self.strings.len() as i32;
        let si = self.strings.get(value).copied().unwrap_or_else(|| {
            self.strings.insert(value.to_owned(), next);
            next
        });
        Cell::SharedString { si, s: 0 }
    }
}

fn date_value(value: &str, locale: TextLocale) -> Option<f64> {
    let date = if value.len() == 10 && value.as_bytes().get(4) == Some(&b'-') {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?
    } else {
        if value.rsplit_once('/')?.1.len() != 4 {
            return None;
        }
        NaiveDate::parse_from_str(
            value,
            match locale {
                TextLocale::Brazil => "%d/%m/%Y",
                TextLocale::UnitedStates => "%m/%d/%Y",
            },
        )
        .ok()?
    };
    calendar_serial(date)
}

pub(super) fn calendar_serial(date: NaiveDate) -> Option<f64> {
    if !(1900..=9999).contains(&date.year()) {
        return None;
    }
    let serial = date_to_serial_number(date.day(), date.month(), date.year()).ok()?;
    Some(f64::from(serial) - f64::from(date.year() == 1900 && date.month() <= 2))
}

fn number_value(value: &str, locale: TextLocale, preserve_ids: bool) -> Option<f64> {
    let (decimal, group) = match locale {
        TextLocale::Brazil => (',', '.'),
        TextLocale::UnitedStates => ('.', ','),
    };
    let unsigned = value.strip_prefix(['-', '+']).unwrap_or(value);
    let (whole, fraction) = unsigned.split_once(decimal).unwrap_or((unsigned, ""));
    if whole.is_empty() || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut groups = whole.split(group);
    let first = groups.next()?;
    if first.is_empty()
        || !first.bytes().all(|c| c.is_ascii_digit())
        || (preserve_ids && first.len() > 1 && first.starts_with('0'))
        || (whole.contains(group) && first.len() > 3)
        || !groups.all(|part| part.len() == 3 && part.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    if preserve_ids && unsigned.bytes().filter(u8::is_ascii_digit).count() > 15 {
        return None;
    }
    if decimal == '.' && !whole.contains(group) {
        return value.parse::<f64>().ok().filter(|value| value.is_finite());
    }
    value
        .replace(group, "")
        .replace(decimal, ".")
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};
    use ironcalc::base::cell::CellValue;
    use std::fs;

    #[test]
    fn native_table_preserves_literals_quotes_dates_and_undo_through_xlsx() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Movimentos.csv");
        fs::write(
            &path,
            "\u{feff}sep=;\r\nCódigo;Valor;Data;Nota;Código\r\n0007;1.234,50;02/11/2026;\"Olá; \"\"Mundo\"\"\nLinha 2\";=1+1\r\n1234567890123456;2,50;2026-12-03;normal;+42\r\n",
        ).unwrap();
        let (source, mut options, preview) = DelimitedSource::open(path).unwrap();
        assert_eq!(options.delimiter, Delimiter::Semicolon);
        assert_eq!(options.encoding, TextEncoding::Utf8);
        assert_eq!(preview.rows[0][0], "Código");
        assert_eq!(preview.width, 5);
        options.columns.insert(4, TextColumn::Text);
        let mut book = blank();
        let mut progress = Vec::new();
        let mut edit = book
            .import_delimited_text(&source, &options, |value| progress.push(value))
            .unwrap();
        assert_eq!(progress.last(), Some(&100));
        assert_eq!(edit.rows, 2);
        assert_eq!(book.active_tab(), 1);
        let cell = |book: &Book, row, column| book.get_cell_value_by_index(1, row, column).unwrap();
        let verify = |book: &Book| {
            assert_eq!(cell(book, 2, 1), CellValue::String("0007".into()));
            assert_eq!(
                cell(book, 3, 1),
                CellValue::String("1234567890123456".into())
            );
            assert_eq!(cell(book, 2, 2), CellValue::Number(1234.5));
            assert_eq!(
                book.get_formatted_cell_value(1, 2, 3).unwrap(),
                "02/11/2026"
            );
            assert!(
                book.workbook
                    .worksheet(1)
                    .unwrap()
                    .get_column_width(3)
                    .unwrap()
                    >= 132.
            );
            assert_eq!(
                cell(book, 2, 4),
                CellValue::String("Olá; \"Mundo\"\nLinha 2".into())
            );
            assert_eq!(cell(book, 2, 5), CellValue::String("=1+1".into()));
            assert!(book.get_cell_formula(1, 2, 5).unwrap().is_none());
            assert_eq!(cell(book, 3, 5), CellValue::String("+42".into()));
            assert_eq!(cell(book, 1, 5), CellValue::String("Código2".into()));
            let filter = book.filter_target(1, 1, 2).unwrap();
            assert_eq!((filter.top, filter.bottom), (1, 3));
        };
        verify(&book);
        edit.swap(&mut book).unwrap();
        assert_eq!(book.workbook.worksheets.len(), 1);
        assert!(book.workbook.tables.is_empty());
        assert_eq!(book.active_tab(), 0);
        edit.swap(&mut book).unwrap();
        verify(&book);
        let xlsx = temp.path().join("Importado.xlsx");
        save(&book, &xlsx).unwrap();
        let (reopened, limits) = open(&xlsx).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(reopened.active_tab(), 1);
        verify(&reopened);
    }

    #[test]
    fn detects_legacy_encodings_and_generates_headers_when_requested() {
        let temp = tempfile::tempdir().unwrap();
        let cases: [(TextEncoding, Vec<u8>); 3] = [
            (TextEncoding::Windows1252, b"Jos\xe9\t1.25\r\n".to_vec()),
            (
                TextEncoding::Utf16Le,
                [0xFF, 0xFE]
                    .into_iter()
                    .chain("José\t1.25\r\n".encode_utf16().flat_map(u16::to_le_bytes))
                    .collect(),
            ),
            (
                TextEncoding::Utf16Be,
                [0xFE, 0xFF]
                    .into_iter()
                    .chain("José\t1.25\r\n".encode_utf16().flat_map(u16::to_be_bytes))
                    .collect(),
            ),
        ];
        for (expected, bytes) in cases {
            let path = temp.path().join("legado.tsv");
            fs::write(&path, bytes).unwrap();
            let (source, mut options, preview) = DelimitedSource::open(path.clone()).unwrap();
            assert_eq!(options.encoding, expected);
            assert_eq!(options.delimiter, Delimiter::Tab);
            assert_eq!(preview.rows[0][0], "José");
            options.has_headers = false;
            options.locale = TextLocale::UnitedStates;
            let mut book = blank();
            book.import_delimited_text(&source, &options, |_| {})
                .unwrap();
            assert_eq!(book.get_formatted_cell_value(1, 1, 1).unwrap(), "Coluna1");
            assert_eq!(
                book.get_cell_value_by_index(1, 2, 2).unwrap(),
                CellValue::Number(1.25)
            );
        }
    }

    #[test]
    fn rejects_invalid_or_changed_input_without_mutating_the_book() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("invalido.csv");
        let mut input = "Id;Nota\n".to_owned();
        input.push_str(&"0007;Texto válido\n".repeat(SAMPLE_ROWS + 1));
        input.push_str("0008;\u{1}\n");
        fs::write(&path, input).unwrap();
        let (source, options, _) = DelimitedSource::open(path.clone()).unwrap();
        let mut book = blank();
        assert!(
            book.import_delimited_text(&source, &options, |_| {})
                .is_err()
        );
        assert_eq!(book.workbook.worksheets.len(), 1);
        assert!(book.workbook.shared_strings.is_empty());
        fs::write(&path, "Id;Nota\n0009;Novo texto\n").unwrap();
        assert!(source.preview(&options).is_err());
        assert!(
            book.import_delimited_text(&source, &options, |_| {})
                .is_err()
        );
        assert_eq!(book.active_tab(), 0);
    }
}

pub struct ImportedTextEdit {
    sheet: u32,
    id: u32,
    other_active: u32,
    detached: Option<Worksheet>,
    table: CreateTableEdit,
    pub rows: usize,
    pub retained: usize,
}

impl ImportedTextEdit {
    pub fn swap(&mut self, book: &mut Book) -> Result<()> {
        let len = book.workbook.worksheets.len() as u32;
        if let Some(sheet) = &self.detached {
            if self.sheet != len {
                return Err("A posição da aba importada mudou.".into());
            }
            book.model
                .insert_sheet(&sheet.name, self.sheet, Some(self.id))?;
            book.model.workbook.worksheets[self.sheet as usize] = self.detached.take().unwrap();
            self.table.swap(book);
        } else {
            let last = book.workbook.worksheet(self.sheet)?;
            if self.sheet + 1 != len || last.sheet_id != self.id {
                return Err("A posição da aba importada mudou.".into());
            }
            self.table.swap(book);
            let detached = book.model.detach_sheet(self.sheet)?;
            book.remap_tab_parts(|index| (index != self.sheet).then_some(index));
            self.detached = Some(detached);
        }
        std::mem::swap(&mut self.other_active, &mut book.active_tab);
        Ok(())
    }
}

impl Book {
    pub fn import_delimited_text(
        &mut self,
        source: &DelimitedSource,
        options: &TextImportOptions,
        mut progress: impl FnMut(u8),
    ) -> Result<ImportedTextEdit> {
        let mut data = source.read_data(options, &mut progress)?;
        let name = self.import_tab_name(&source.path);
        let table_name = self.suggested_table_name();
        let previous = self.active_tab();
        let sheet = self.workbook.worksheets.len() as u32;
        self.model.add_sheet(&name)?;
        let date_style = if data.has_dates {
            let style = Style {
                num_fmt: "dd/mm/yyyy".into(),
                ..Style::default()
            };
            self.model
                .workbook
                .styles
                .get_style_index(&style)
                .unwrap_or_else(|| self.model.workbook.styles.create_new_style(&style))
        } else {
            0
        };
        let mut indices = vec![0; data.strings.len()];
        for (text, index) in data.strings {
            indices[index as usize] = self.model.intern_shared_text(&text);
        }
        data.sheet.remap_imported_text(&indices, date_style);
        progress(97);
        let tab = &mut self.model.workbook.worksheets[sheet as usize];
        let id = tab.sheet_id;
        tab.sheet_data = data.sheet;
        for (offset, width) in data.column_widths.into_iter().enumerate() {
            let column = offset as i32 + 1;
            if width > tab.get_column_width(column)? {
                tab.set_column_width(column, width)?;
            }
        }
        let range = GridRange::between((1, 1), (data.last_row, data.width as i32));
        let table = match self.create_table(sheet, range, &table_name, true) {
            Ok(table) => table,
            Err(error) => {
                self.model.delete_sheet(sheet)?;
                return Err(error);
            }
        };
        self.active_tab = sheet;
        progress(100);
        Ok(ImportedTextEdit {
            sheet,
            id,
            other_active: previous,
            detached: None,
            table,
            rows: (data.last_row - 1) as usize,
            retained: data.retained,
        })
    }

    fn import_tab_name(&self, path: &Path) -> String {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let cleaned = stem.replace(['\\', '/', '*', '?', ':', '[', ']', '\''], "_");
        let base = if cleaned.trim().is_empty() {
            "Importação"
        } else {
            cleaned.trim()
        };
        (1..)
            .map(|ordinal| {
                let suffix = if ordinal == 1 {
                    String::new()
                } else {
                    format!(" ({ordinal})")
                };
                let mut available = 31 - suffix.len();
                let mut name = base
                    .chars()
                    .filter(|c| !c.is_control())
                    .take_while(|c| {
                        available
                            .checked_sub(c.len_utf16())
                            .is_some_and(|remaining| {
                                available = remaining;
                                true
                            })
                    })
                    .collect::<String>();
                if name.is_empty() {
                    name.push_str("Importação");
                }
                name.push_str(&suffix);
                name
            })
            .find(|name| self.validate_tab_name(u32::MAX, name).is_ok())
            .unwrap()
    }
}
