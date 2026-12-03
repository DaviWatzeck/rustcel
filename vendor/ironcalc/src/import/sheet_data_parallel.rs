use super::{new_reader, SharedFormulaIds, SheetDataXml};
use crate::error::XlsxError;
use crate::import::shared_strings::SharedStringTable;
use crate::import::xml::XmlNode;

use ironcalc_base::{
    expressions::parser::Parser,
    types::{Row, SheetData},
};
use quick_xml::events::Event;
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

struct ParsedRows {
    cells: SheetData,
    rows: Vec<Row>,
    outline_rows: Vec<(i32, i32, u8, bool)>,
    formulas: Vec<String>,
    ids: SharedFormulaIds,
    cache_complete: bool,
}

fn through_rows(
    input: &[u8],
    name: &str,
    mut parser: Parser<'_>,
    mut strings: SharedStringTable,
    progress: &AtomicU64,
    scan_rows: bool,
) -> Result<ParsedRows, XlsxError> {
    let original_strings = strings.len();
    let mut state = new_reader(name, &mut parser, &mut strings);
    let mut remaining = input;
    let mut fast_cells = Vec::new();
    let finder = memchr::memmem::Finder::new(ROW_END);
    let generic_reader = |slice| quick_xml::Reader::from_reader(slice);
    // Row boundaries come from the conventional worksheet layout. XML with a
    // literal closing marker inside non-cell content can take the ordered path.
    let mut parsed = 0;
    while scan_rows && !remaining.is_empty() {
        let body = remaining.trim_ascii_start();
        if !body.starts_with(b"<row ") {
            break;
        }
        let Some(end) = finder.find(body).map(|end| end + ROW_END.len()) else {
            break;
        };
        let (row, after) = body.split_at(end);
        if !super::fast::common_row(row, &mut state, &mut fast_cells)? {
            let mut reader = generic_reader(row);
            loop {
                let event = reader.read_event()?;
                if matches!(event, Event::Eof) {
                    break;
                }
                state.process(&event)?;
            }
            if !state.stack.is_empty() || state.seen_array {
                return Err(XlsxError::Xml("Worksheet row requires the ordered reader".into()));
            }
        }
        remaining = after;
        let position = input.len() - remaining.len();
        if position - parsed >= 128 * 1024 {
            progress.fetch_add((position - parsed) as u64, Ordering::Relaxed);
            parsed = position;
        }
    }
    let mut reader = generic_reader(remaining);
    let mut events = 0_u32;
    let mut reported = 0;
    loop {
        let event = reader.read_event()?;
        if matches!(event, Event::Eof) {
            break;
        }
        if state.stack.is_empty() {
            let row_or_space = match &event {
                Event::Start(tag) | Event::Empty(tag) => tag.name().as_ref() == "row",
                Event::Text(text) => text.as_ref().bytes().all(|byte| byte.is_ascii_whitespace()),
                Event::Comment(_) => true,
                _ => false,
            };
            if !row_or_space {
                return Err(XlsxError::Xml(
                    "Unexpected item between worksheet rows".into(),
                ));
            }
        }
        state.process(&event)?;
        if state.seen_array {
            return Err(XlsxError::Xml(
                "Array formula requires an ordered worksheet stream".into(),
            ));
        }
        events = events.wrapping_add(1);
        if events & 8191 == 0 {
            let position = reader.buffer_position();
            progress.fetch_add(position - reported, Ordering::Relaxed);
            reported = position;
        }
    }
    if !state.stack.is_empty() || state.shared_strings.len() != original_strings {
        return Err(XlsxError::Xml(
            "Worksheet rows require shared import state".into(),
        ));
    }
    progress.fetch_add((input.len() - parsed) as u64 - reported, Ordering::Relaxed);
    Ok(ParsedRows {
        cells: state.sheet_data,
        rows: state.rows,
        outline_rows: state.outline_rows,
        formulas: state.shared_formulas,
        ids: state.index_map,
        cache_complete: state.formula_cache_complete,
    })
}

fn shared_ids(ids: &SharedFormulaIds) -> impl Iterator<Item = (i32, usize)> + '_ {
    ids.dense
        .iter()
        .enumerate()
        .filter_map(|(id, &index)| (index >= 0).then_some((id as i32, index as usize)))
        .chain(ids.sparse.iter().map(|(&id, &index)| (id, index as usize)))
}

fn combine_templates(parts: &[ParsedRows]) -> Option<(Vec<String>, Vec<Vec<i32>>)> {
    let mut shared = HashMap::<i32, &str>::new();
    for part in parts {
        for (id, position) in shared_ids(&part.ids) {
            let formula = part.formulas.get(position)?;
            if !formula.is_empty() {
                if let Some(existing) = shared.insert(id, formula) {
                    if existing != formula {
                        return None;
                    }
                }
            }
        }
    }
    let mut templates = Vec::new();
    let mut known = HashMap::<&str, i32>::new();
    let mut remaps = Vec::with_capacity(parts.len());
    for part in parts {
        let mut remap = Vec::with_capacity(part.formulas.len());
        let missing: HashMap<_, _> = shared_ids(&part.ids)
            .filter_map(|(id, position)| Some((position, *shared.get(&id)?)))
            .collect();
        for (position, formula) in part.formulas.iter().enumerate() {
            let formula = if formula.is_empty() {
                *missing.get(&position)?
            } else {
                formula.as_str()
            };
            let index = *known.entry(formula).or_insert_with(|| {
                let index = templates.len() as i32;
                templates.push(formula.to_owned());
                index
            });
            remap.push(index);
        }
        remaps.push(remap);
    }
    Some((templates, remaps))
}

const MIB: usize = 1024 * 1024;
const METADATA_LIMIT: usize = 2 * MIB;
const DATA_END: &[u8] = b"</sheetData>";
const ROW_END: &[u8] = b"</row>";

/// Inflate and parse bounded pieces concurrently. If the XML requires ordered
/// import state, the caller can reopen the ZIP entry and use the ordered reader.
pub(in crate::import) fn read_large_sheet(
    source: impl Read,
    size: u64,
    name: &str,
    parser: &Parser<'_>,
    strings: &SharedStringTable,
    report: impl FnMut(u64),
) -> Result<Option<(SheetDataXml, Vec<u8>)>, XlsxError> {
    let available = thread::available_parallelism().map_or(1, |count| count.get());
    if size < 256 * MIB as u64 || available < 4 {
        return Ok(None);
    }
    let workers = match (available, size / MIB as u64) {
        (12.., 640..) => 6,
        (12.., 448..) => 4,
        (8.., 640..) => 3,
        _ => 2,
    };
    read_split_sheet(source, name, parser, strings, workers, 32 * MIB, report)
}

fn after_sheet_data_opening(prefix: &[u8]) -> Option<usize> {
    let mut reader = quick_xml::Reader::from_reader(prefix);
    let mut depth = 0_u32;
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                if depth == 1 && tag.name().as_ref() == "sheetData" {
                    let end = reader.buffer_position() as usize;
                    return prefix[..end].ends_with(b"<sheetData>").then_some(end);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.checked_sub(1)?,
            Event::Eof => return None,
            _ => {}
        }
    }
}

struct RowChunk {
    index: usize,
    bytes: Vec<u8>,
    start: usize,
    end: usize,
}

fn fill_buffer(source: &mut impl Read, output: &mut [u8]) -> io::Result<usize> {
    let mut length = 0;
    while length < output.len() {
        match source.read(&mut output[length..]) {
            Ok(0) => break,
            Ok(read) => length += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(length)
}

fn dispatch_rows(
    mut source: impl Read,
    capacity: usize,
    ready: &mpsc::Receiver<Vec<u8>>,
    work: &mpsc::Sender<RowChunk>,
    buffer_wait: Option<&AtomicU64>,
    mut report: impl FnMut(),
) -> io::Result<Option<Vec<u8>>> {
    let Ok(mut buffer) = ready.recv() else {
        return Ok(None);
    };
    let mut length = fill_buffer(&mut source, &mut buffer[..capacity])?;
    let Some(mut start) = after_sheet_data_opening(&buffer[..length.min(METADATA_LIMIT)]) else {
        return Ok(None);
    };
    let mut metadata = buffer[..start - b"<sheetData>".len()].to_vec();
    let prefix_size = metadata.len();
    let mut index = 0;
    loop {
        if let Some(relative_end) = memchr::memmem::find(&buffer[start..length], DATA_END) {
            let end = start + relative_end;
            let suffix = &buffer[end + DATA_END.len()..length];
            let remaining = (METADATA_LIMIT + 1).saturating_sub(suffix.len());
            if remaining == 0 {
                return Ok(None);
            }
            metadata.extend_from_slice(suffix);
            source.take(remaining as u64).read_to_end(&mut metadata)?;
            if metadata.len() - prefix_size > METADATA_LIMIT {
                return Ok(None);
            }
            return Ok(work
                .send(RowChunk {
                    index,
                    bytes: buffer,
                    start,
                    end,
                })
                .is_ok()
                .then_some(metadata));
        }
        if length < capacity {
            return Ok(None);
        }
        let Some(relative_end) = memchr::memmem::rfind(&buffer[start..length], ROW_END) else {
            return Ok(None);
        };
        let end = start + relative_end + ROW_END.len();
        let wait = buffer_wait.map(|total| (total, Instant::now()));
        let Ok(mut next) = ready.recv() else {
            return Ok(None);
        };
        if let Some((total, started)) = wait {
            total.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        next[..length - end].copy_from_slice(&buffer[end..length]);
        if work
            .send(RowChunk {
                index,
                bytes: buffer,
                start,
                end,
            })
            .is_err()
        {
            return Ok(None);
        }
        let tail = length - end;
        length = tail + fill_buffer(&mut source, &mut next[tail..capacity])?;
        buffer = next;
        index += 1;
        start = 0;
        report();
    }
}

fn read_split_sheet(
    source: impl Read,
    name: &str,
    parser: &Parser<'_>,
    strings: &SharedStringTable,
    workers: usize,
    capacity: usize,
    mut report: impl FnMut(u64),
) -> Result<Option<(SheetDataXml, Vec<u8>)>, XlsxError> {
    let profile = std::env::var_os("RUSTCEL_PROFILE_XLSX").is_some();
    let scan_rows = std::env::var_os("RUSTCEL_GENERIC_XLSX").is_none();
    let started = Instant::now();
    let parse_time = AtomicU64::new(0);
    let wait_time = AtomicU64::new(0);
    let progress = AtomicU64::new(0);
    let (ready_tx, ready_rx) = mpsc::channel();
    let (work_tx, work_rx) = mpsc::channel::<RowChunk>();
    let work = Mutex::new(work_rx);
    for _ in 0..=workers {
        let _ = ready_tx.send(vec![0; capacity]);
    }
    let (metadata, parts) = thread::scope(|scope| {
        let jobs: Vec<_> = (0..workers)
            .map(|_| {
                let ready = ready_tx.clone();
                let work = &work;
                let progress = &progress;
                let parse_time = &parse_time;
                scope.spawn(move || {
                    let mut parts = Vec::new();
                    while let Ok(RowChunk {
                        index,
                        bytes,
                        start,
                        end,
                    }) = {
                        let receiver = work.lock().ok()?;
                        receiver.recv()
                    } {
                        let started = profile.then(Instant::now);
                        let part = through_rows(
                            &bytes[start..end],
                            name,
                            parser.clone(),
                            strings.clone(),
                            progress,
                            scan_rows,
                        );
                        if let Some(started) = started {
                            parse_time.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        }
                        let _ = ready.send(bytes);
                        parts.push((index, part.ok()?));
                    }
                    Some(parts)
                })
            })
            .collect();
        drop(ready_tx);
        let metadata = dispatch_rows(
            source, capacity, &ready_rx, &work_tx, profile.then_some(&wait_time), || {
                report(progress.load(Ordering::Relaxed));
            },
        );
        if profile {
            eprintln!("XLSX {name}: supplied in {:.3}s", started.elapsed().as_secs_f64());
        }
        drop(work_tx);
        let mut parts = Vec::new();
        let mut valid = true;
        for job in jobs {
            match job.join().ok().flatten() {
                Some(mut parsed) => parts.append(&mut parsed),
                None => valid = false,
            }
        }
        report(progress.load(Ordering::Relaxed));
        (metadata, valid.then_some(parts))
    });
    drop(ready_rx);
    drop(work);
    let parsed = Instant::now();
    let result = metadata?.zip(parts).and_then(|(metadata, mut parts)| {
        parts.sort_unstable_by_key(|(sequence, _)| *sequence);
        let parts: Vec<_> = parts.into_iter().map(|(_, part)| part).collect();
        finish_sheet(metadata, parts, workers)
    });
    if profile {
        let parser_seconds = Duration::from_nanos(parse_time.load(Ordering::Relaxed)).as_secs_f64();
        let upstream_wait = Duration::from_nanos(wait_time.load(Ordering::Relaxed)).as_secs_f64();
        eprintln!(
            "XLSX {name}: {} workers, {:.3}s pipeline, {:.3}s parser total, {:.3}s producer waiting for a buffer, {:.3}s merge, {}",
            workers, (parsed - started).as_secs_f64(), parser_seconds, upstream_wait,
            parsed.elapsed().as_secs_f64(), if result.is_some() { "ok" } else { "ordered fallback" }
        );
    }
    Ok(result)
}

fn finish_sheet(
    metadata: Vec<u8>,
    mut parts: Vec<ParsedRows>,
    workers: usize,
) -> Option<(SheetDataXml, Vec<u8>)> {
    let worksheet = XmlNode::parse(metadata.as_slice()).ok()?;
    if worksheet
        .descendants()
        .any(|node| node.has_tag_name("sheetData"))
    {
        return None;
    }

    let (shared_formulas, remaps) = combine_templates(&parts)?;
    let per_worker = parts.len().div_ceil(workers).max(1);
    let remapped = thread::scope(|scope| {
        let jobs: Vec<_> = parts
            .chunks_mut(per_worker)
            .zip(remaps.chunks(per_worker))
            .map(|(parts, maps)| {
                scope.spawn(move || {
                    parts
                        .iter_mut()
                        .zip(maps)
                        .all(|(part, map)| part.cells.remap_imported_formulas(map))
                })
            })
            .collect();
        let mut valid = true;
        for job in jobs {
            valid &= job.join().unwrap_or(false);
        }
        valid
    });
    if !remapped {
        return None;
    }
    let mut parts = parts.into_iter();
    let mut combined = parts.next()?;
    for mut part in parts {
        if !combined.cells.append_imported_rows(part.cells) {
            return None;
        }
        combined.rows.append(&mut part.rows);
        combined.outline_rows.append(&mut part.outline_rows);
        combined.cache_complete &= part.cache_complete;
    }
    Some((
        SheetDataXml {
            worksheet,
            sheet_data: combined.cells,
            rows: combined.rows,
            outline_rows: combined.outline_rows,
            shared_formulas,
            formula_cache_complete: combined.cache_complete,
        },
        metadata,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironcalc_base::expressions::parser::new_parser_english;

    #[test]
    fn split_resolves_a_formula_shared_across_the_boundary() {
        let source = br#"<worksheet><sheetData><row r="1"><c r="A1"><f t="shared" ref="A1:A2" si="2">B1+1</f><v>2</v></c></row>  <row r="2"><c r="A2"><f t="shared" si="2"/><v>3</v></c></row></sheetData></worksheet>"#;
        let parser = new_parser_english(vec!["Planilha1".to_owned()], Vec::new(), HashMap::new());
        let (data, metadata) = read_split_sheet(
            source.as_slice(),
            "Planilha1",
            &parser,
            &SharedStringTable::new(Vec::new()),
            2,
            112,
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(metadata, b"<worksheet></worksheet>");
        assert_eq!(data.shared_formulas.len(), 1);
        assert_eq!(data.sheet_data.cell(1, 1).unwrap().get_formula(), Some(0));
        assert_eq!(data.sheet_data.cell(2, 1).unwrap().get_formula(), Some(0));
        assert!(data.formula_cache_complete);
    }

    #[test]
    fn common_rows_match_generic_cells_and_keep_shared_and_literal_values() {
        let source = br#"<row r="1"><c r="A1"><f t="shared" ref="A1:A2" si="2">B1+1</f><v>2</v></c></row>
            <row r="2" ht="20" customHeight="1" hidden="1"><c r="A2" s="3"><f t="shared" si="2"/><v>3</v></c><c r="B2" s="4"><v>-2.5e+1</v></c><c r="C2" t="s"><v>0</v></c><c r="D2" s="2"/></row>
            <row r="3"><c r="A3" t="inlineStr"><is><t>Um &amp; dois</t></is></c></row>
            <row><c r="A4"><v>50</v></c><c r="B4"><v>0</v></c></row>"#;
        let parser = new_parser_english(vec!["Planilha1".to_owned()], Vec::new(), HashMap::new());
        let strings = SharedStringTable::new(vec!["Um & dois".to_owned()]);
        let read = |scan| {
            through_rows(source, "Planilha1", parser.clone(), strings.clone(), &AtomicU64::new(0), scan)
                .unwrap()
        };
        let fast = read(true);
        let generic = read(false);
        assert_eq!(fast.cells, generic.cells);
        assert_eq!(fast.formulas, generic.formulas);
        assert_eq!(fast.rows, generic.rows);
        assert_eq!(fast.cache_complete, generic.cache_complete);
    }

    #[test]
    fn split_defers_to_ordered_import_when_a_row_adds_a_shared_string() {
        let source = br#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Novo</t></is></c></row></sheetData></worksheet>"#;
        let parser = new_parser_english(vec!["Planilha1".to_owned()], Vec::new(), HashMap::new());
        let strings = SharedStringTable::new(Vec::new());
        let result = read_split_sheet(
            source.as_slice(),
            "Planilha1",
            &parser,
            &strings,
            2,
            96,
            |_| {},
        )
        .expect("the input can be read");
        assert!(result.is_none());
        assert_eq!(strings.len(), 0);
    }
}
