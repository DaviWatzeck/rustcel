use super::SheetDataReader;
use crate::error::XlsxError;
use crate::import::worksheets::parse_plain_cell_reference;

use ironcalc_base::types::{Cell, FormulaValue};
use quick_xml::{events::Event, Reader};

fn quoted<'a>(input: &mut &'a [u8], prefix: &[u8]) -> Option<&'a str> {
    let after = input.strip_prefix(prefix)?;
    let end = memchr::memchr(b'"', after)?;
    *input = &after[end + 1..];
    std::str::from_utf8(&after[..end]).ok()
}

fn common_cell(
    input: &mut &[u8],
    state: &SheetDataReader<'_, '_>,
) -> Option<(i32, i32, Cell)> {
    let reference = quoted(input, b"<c r=\"")?;
    let (row, column) = parse_plain_cell_reference(reference)?;
    let style = if input.starts_with(b" s=\"") {
        quoted(input, b" s=\"")?.parse().ok()?
    } else {
        0
    };
    let string = input.starts_with(b" t=\"s\"");
    if string {
        *input = &input[b" t=\"s\"".len()..];
    }
    if let Some(rest) = input.strip_prefix(b"/>") {
        *input = rest;
        let cell = if string {
            Cell::SharedString { si: 0, s: style }
        } else {
            Cell::EmptyCell { s: style }
        };
        return Some((row, column, cell));
    }
    *input = input.strip_prefix(b">")?;
    let formula = if input.starts_with(b"<f t=\"shared\" si=\"") {
        if string {
            return None;
        }
        let index = quoted(input, b"<f t=\"shared\" si=\"")?.parse().ok()?;
        *input = input.strip_prefix(b"/>")?;
        Some(state.index_map.get(index)?)
    } else {
        None
    };

    let value = input.strip_prefix(b"<v>")?;
    let end = memchr::memchr(b'<', value)?;
    *input = value[end..].strip_prefix(b"</v></c>")?;
    let value = std::str::from_utf8(&value[..end]).ok()?;
    // The generic parser handles XML entities and other text when the
    // value isn't a plain number or an index in the shared strings table.
    let cell = if string {
        Cell::SharedString {
            si: value.parse().ok()?,
            s: style,
        }
    } else {
        let v: f64 = value.parse().ok()?;
        let v = if v.is_finite() { v } else { 0.0 };
        match formula {
            Some(index) => Cell::CellFormula {
                f: index,
                s: style,
                v: FormulaValue::Number(v),
            },
            None => Cell::NumberCell { v, s: style },
        }
    };
    Some((row, column, cell))
}

/// Read the regular form written by Excel without producing XML events for
/// each scalar cell. Any different element goes through the general reader.
pub(super) fn common_row(
    fragment: &[u8],
    state: &mut SheetDataReader<'_, '_>,
    cells: &mut Vec<(i32, Cell)>,
) -> Result<bool, XlsxError> {
    if state.seen_array || !fragment.starts_with(b"<row ") {
        return Ok(false);
    }
    let mut header = Reader::from_reader(fragment);
    let Event::Start(tag) = header.read_event()? else {
        return Ok(false);
    };
    let Some(mut remaining) = fragment[header.buffer_position() as usize..].strip_suffix(b"</row>") else {
        return Ok(false);
    };
    cells.clear();
    let mut first_cell_row = None;
    while !remaining.is_empty() {
        let Some((row, column, cell)) = common_cell(&mut remaining, state) else {
            return Ok(false);
        };
        first_cell_row.get_or_insert(row);
        cells.push((column, cell));
    }

    // All cells are now valid. Let the regular row routine interpret styles,
    // height and hidden state, including files with an implicit row index.
    state.start_row(&tag)?;
    if let Some(target) = state.row.as_mut() {
        target.index = target.index.or(first_cell_row);
        std::mem::swap(&mut target.cells, cells);
    }
    state.end_row()?;
    Ok(true)
}
