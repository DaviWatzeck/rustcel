use ironcalc::base::{
    cell::CellValue,
    cf_types::ExcelIconSet,
    expressions::types::CellReferenceIndex,
    sheet_data::SheetData,
    types::{Cell, FormulaValue},
};
use rustcel::{
    book::{
        self, CellKinds, CellScope, FillDirection, Filter, FormatPatch, GridRange, Scope,
        SearchAddress, SearchQuery, SearchScope, SortKey, SpecialCriteria, SpecialSelection,
        TabAction, TotalFunction,
    },
    filter::{
        ColorFilterKind, DateGroup, DynamicFilter, FilterCondition, FilterData, FilterOperator,
        FilterSelection, IconFilter, RankFilter, TextCondition, TextFilterOperator,
    },
    filter_picker::FilterPicker,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::Path, time::Instant};

#[cfg(windows)]
#[path = "rustcel-case/benchmark.rs"]
mod benchmark;

#[derive(Deserialize)]
struct Case {
    path: String,
    filter: Filter,
    scope: Scope,
}

#[derive(Deserialize)]
struct ValueCase {
    row: i32,
    column: i32,
    choices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FilterStep {
    Comparison {
        column: i32,
        data: FilterData,
        operator: FilterOperator,
        first: String,
        #[serde(default)]
        second: String,
    },
    Text {
        column: i32,
        operator: TextFilterOperator,
        first: String,
        second: Option<(TextFilterOperator, String)>,
        and: Option<bool>,
    },
    Values {
        column: i32,
        choices: Vec<String>,
    },
    Search {
        column: i32,
        query: String,
        #[serde(default)]
        add_to_filter: bool,
    },
    Cell {
        column: i32,
    },
    Reapply {
        column: i32,
        as_of: Option<String>,
    },
    Dynamic {
        column: i32,
        preset: String,
        as_of: Option<String>,
    },
    Icon {
        column: i32,
        set: String,
        index: Option<u8>,
    },
    Color {
        column: i32,
        by: ColorFilterKind,
        rgb: Option<String>,
    },
    Rank {
        column: i32,
        top: bool,
        percent: bool,
        amount: f64,
    },
    Dates {
        column: i32,
        groups: Vec<DateCase>,
        #[serde(default)]
        choices: Vec<String>,
    },
}

#[derive(Deserialize)]
struct DateCase {
    year: i32,
    month: Option<u32>,
    day: Option<u32>,
}

#[derive(Deserialize)]
struct ConditionCase {
    row: i32,
    steps: Vec<FilterStep>,
}

#[derive(Deserialize)]
struct SortCase {
    row: i32,
    column: i32,
    selection: Option<[i32; 4]>,
    header: Option<bool>,
    primary: SortKey,
    secondary: Option<SortKey>,
}

#[derive(Deserialize)]
struct FormatStep {
    range: [i32; 4],
    patch: FormatPatch,
}

#[derive(Deserialize)]
struct FormatInput {
    row: i32,
    column: i32,
    text: String,
}

#[derive(Deserialize)]
struct FormatCase {
    steps: Vec<FormatStep>,
    #[serde(default)]
    inputs: Vec<FormatInput>,
    #[serde(default)]
    display_cells: Vec<[i32; 2]>,
}

#[derive(Deserialize)]
struct SearchArea {
    sheet: Option<u32>,
    range: Option<[i32; 4]>,
}

impl SearchArea {
    fn scope(&self) -> SearchScope {
        match (self.sheet, self.range) {
            (None, None) => SearchScope::Workbook,
            (sheet, Some([top, left, bottom, right])) => SearchScope::Selection(
                sheet.unwrap_or(0),
                GridRange::between((top, left), (bottom, right)),
            ),
            (Some(sheet), None) => SearchScope::Sheet(sheet),
        }
    }
}

#[derive(Deserialize)]
struct SearchStep {
    area: SearchArea,
    query: SearchQuery,
    replacement: Option<String>,
    only: Option<SearchAddress>,
}

#[derive(Deserialize)]
struct TableCase {
    sheet: u32,
    range: [i32; 4],
    name: String,
    has_headers: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TotalsStep {
    Edit {
        sheet: u32,
        row: i32,
        column: i32,
        visible: bool,
        function: Option<TotalFunction>,
    },
    Input {
        sheet: u32,
        row: i32,
        column: i32,
        text: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RowCommand {
    Insert,
    Delete,
}

#[derive(Deserialize)]
struct SheetRowsCase {
    sheet: u32,
    first: i32,
    last: i32,
    command: RowCommand,
}

#[derive(Deserialize)]
struct ClipboardCase {
    destination_sheet: u32,
    row: i32,
    column: i32,
    #[serde(default)]
    source_sheet: u32,
    source: Option<[i32; 4]>,
    text: Option<String>,
    #[serde(default)]
    typed: bool,
}

#[derive(Deserialize)]
struct PasteReplayCase {
    inputs: Vec<String>,
    destination_number_format: String,
    destination_row: Option<i32>,
    #[serde(default)]
    additional_cells: Vec<(i32, i32, String)>,
}

fn replay_paste(formulas: bool) -> book::Result<()> {
    let case: PasteReplayCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let last = i32::try_from(case.inputs.len()).map_err(|error| error.to_string())?;
    if last == 0 {
        return Err("Informe dados para copiar.".into());
    }
    let destination = case.destination_row.unwrap_or(1);
    let last_destination = destination
        .checked_add(last - 1)
        .filter(|&row| destination > 0 && row <= 1_048_576)
        .ok_or("O destino ultrapassa os limites da planilha.")?;
    let rows = destination..=last_destination;
    let mut book = book::blank();
    for (row, column, input) in case.additional_cells {
        book.set_user_input(0, row, column, input)?;
    }
    for ((row, input), target) in (1..=last).zip(case.inputs).zip(rows.clone()) {
        book.set_user_input(0, row, 1, input)?;
        book.update_cell_with_number(0, target, 3, 42.)?;
        let mut style = book.get_style_for_cell(0, target, 3)?;
        style.num_fmt.clone_from(&case.destination_number_format);
        book.set_cell_style(0, target, 3, &style)?;
    }
    book.evaluate();
    let copy = book.copy_grid(0, GridRange::between((1, 1), (last, 1)))?;
    let styles = |book: &book::Book| {
        rows.clone()
            .map(|row| book.get_cell_style_index(0, row, 3))
            .collect::<Result<Vec<_>, _>>()
    };
    let formats_before = styles(&book)?;
    let snapshot = |book: &book::Book| {
        rows.clone()
            .map(|row| cell(book, 0, row, 3))
            .collect::<Vec<_>>()
    };
    let snapshot_formulas = |book: &book::Book| {
        rows.clone()
            .map(|row| book.get_cell_formula(0, row, 3))
            .collect::<Result<Vec<_>, _>>()
    };
    let before = snapshot(&book);
    let before_formulas = snapshot_formulas(&book)?;
    let (mut edit, _) = if formulas {
        book.paste_formulas(0, (destination, 3), &copy)?
    } else {
        book.paste_values(0, (destination, 3), &copy)?
    };
    let values = snapshot(&book);
    let pasted_formulas = snapshot_formulas(&book)?;
    let formats_preserved = styles(&book)? == formats_before;
    edit.swap(&mut book);
    let restored = snapshot(&book) == before && snapshot_formulas(&book)? == before_formulas;
    edit.swap(&mut book);
    let undo_redo =
        restored && snapshot(&book) == values && snapshot_formulas(&book)? == pasted_formulas;
    let mut result =
        json!({"formats_preserved": formats_preserved, "undo_redo": undo_redo, "values": values});
    if formulas {
        result["formulas"] = json!(pasted_formulas);
    } else {
        result["formulas_absent"] = json!(pasted_formulas.iter().all(Option::is_none));
    }
    println!("{result}");
    Ok(())
}

#[derive(Deserialize)]
struct FormatPasteCase {
    source_formats: [String; 2],
    destination_inputs: [String; 2],
}

fn replay_paste_formats() -> book::Result<()> {
    let case: FormatPasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    let rows = [1, 2];
    for ((row, format), input) in rows
        .into_iter()
        .zip(case.source_formats)
        .zip(case.destination_inputs)
    {
        book.update_cell_with_number(0, row, 1, 0.75)?;
        let mut style = book.get_style_for_cell(0, row, 1)?;
        style.num_fmt = format;
        style.font.b = true;
        book.set_cell_style(0, row, 1, &style)?;
        book.set_user_input(0, row, 3, input)?;
    }
    book.evaluate();
    let copy = book.copy_grid(0, GridRange::between((1, 1), (2, 1)))?;
    let styles = |book: &book::Book| rows.map(|row| book.get_style_for_cell(0, row, 3));
    let contents = |book: &book::Book| -> book::Result<_> {
        Ok((
            rows.map(|row| cell(book, 0, row, 3)),
            [
                book.get_cell_formula(0, 1, 3)?,
                book.get_cell_formula(0, 2, 3)?,
            ],
        ))
    };
    let before_styles = styles(&book);
    let before = contents(&book)?;
    let (mut edit, _) = book.paste_formats(0, (1, 3), &copy)?;
    let [first, second] = styles(&book);
    let pasted_styles = [first?, second?];
    let cells_unchanged = contents(&book)? == before;
    edit.swap(&mut book);
    let restored = styles(&book) == before_styles && contents(&book)? == before;
    edit.swap(&mut book);
    let undo_redo =
        restored && styles(&book) == pasted_styles.clone().map(Ok) && contents(&book)? == before;
    println!(
        "{}",
        json!({
            "bold": pasted_styles.iter().all(|style| style.font.b),
            "cells_unchanged": cells_unchanged,
            "formats": pasted_styles.each_ref().map(|style| &style.num_fmt),
            "undo_redo": undo_redo,
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct ValidationPasteCase {
    options: Vec<String>,
    destination_inputs: [String; 2],
}

fn replay_paste_validation() -> book::Result<()> {
    use book::{ListAlert, ListOrigin, ListSettings};

    let case: ValidationPasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    let source = GridRange::between((1, 1), (1, 1));
    let target = GridRange::between((3, 3), (4, 3));
    book.edit_validation_list(
        0,
        source,
        Some(ListSettings {
            origin: ListOrigin::Values(case.options),
            allow_blank: true,
            show_dropdown: true,
            alert: ListAlert::Stop,
        }),
    )?;
    for (row, input) in [3, 4].into_iter().zip(case.destination_inputs) {
        book.set_user_input(0, row, 3, input)?;
    }
    book.evaluate();
    let before = [3, 4].map(|row| cell(&book, 0, row, 3));
    let formula = book.get_cell_formula(0, 3, 3)?;
    let copy = book.copy_grid(0, source)?;
    let (edit, selection) = book.paste_validation(0, target, &copy)?;
    let mut edit = edit.ok_or("Nenhuma regra de lista foi colada.")?;
    let choices = |book: &book::Book, row| -> book::Result<Vec<_>> {
        Ok(book
            .list_choices(0, row, 3)?
            .items
            .into_iter()
            .map(|(label, _)| label)
            .collect())
    };
    let lists = [choices(&book, 3)?, choices(&book, 4)?];
    edit.swap(&mut book);
    let restored = [3, 4]
        .into_iter()
        .all(|row| !book.has_list_choices(0, row, 3));
    edit.swap(&mut book);
    let contents_preserved = [3, 4].map(|row| cell(&book, 0, row, 3)) == before
        && book.get_cell_formula(0, 3, 3)? == formula;
    let undo_redo = restored && [choices(&book, 3)?, choices(&book, 4)?] == lists;
    println!(
        "{}",
        json!({
            "contents_preserved": contents_preserved,
            "lists": lists,
            "selected_range": [selection.top, selection.left, selection.bottom, selection.right],
            "undo_redo": undo_redo,
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct LinkPasteCase {
    source_values: [f64; 3],
    new_first_value: f64,
}

fn replay_paste_link() -> book::Result<()> {
    let case: LinkPasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Origem")?;
    for (row, value) in (1..=3).zip(case.source_values) {
        book.update_cell_with_number(1, row, 2, value)?;
    }
    book.set_row_hidden(1, 2, true)?;
    let copy = book.copy_visible_grid(1, GridRange::between((1, 2), (3, 2)))?;
    book.update_cell_with_text(0, 5, 4, "Anterior")?;
    let values = |book: &book::Book| [5, 6].map(|row| cell(book, 0, row, 4));
    let before = values(&book);
    let (mut edit, _) = book.paste_link(0, (5, 4), &copy)?;
    let pasted = values(&book);
    let formulas = [
        book.get_cell_formula(0, 5, 4)?,
        book.get_cell_formula(0, 6, 4)?,
    ];
    edit.swap(&mut book);
    let restored = values(&book) == before && book.get_cell_formula(0, 5, 4)?.is_none();
    edit.swap(&mut book);
    let undo_redo = restored && values(&book) == pasted;
    book.update_cell_with_number(1, 1, 2, case.new_first_value)?;
    book.evaluate();
    println!(
        "{}",
        json!({
            "formulas": formulas,
            "initial_values": pasted,
            "undo_redo": undo_redo,
            "updated_values": values(&book),
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct WidthPasteCase {
    source_pixels: [f64; 2],
    destination_pixels: f64,
}

fn replay_paste_column_widths() -> book::Result<()> {
    let case: WidthPasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Destino")?;
    for (column, width) in (1..=2).zip(case.source_pixels) {
        book.set_column_width(0, column, width)?;
    }
    for column in 4..=7 {
        book.set_column_width(1, column, case.destination_pixels)?;
    }
    book.set_user_input(1, 3, 4, "=2+3".into())?;
    book.evaluate();
    let copy = book.copy_grid(0, GridRange::between((1, 1), (1, 2)))?;
    let widths = |book: &book::Book| {
        (4..=7)
            .map(|col| book.get_column_width(1, col))
            .collect::<book::Result<Vec<_>>>()
    };
    let before = widths(&book)?;
    let target = GridRange::between((3, 4), (3, 7));
    let mut edit = book
        .paste_column_widths(1, target, &copy)?
        .ok_or("Larguras de teste inalteradas.")?;
    let pasted = widths(&book)?;
    edit.swap(&mut book)?;
    let restored = widths(&book)? == before;
    edit.swap(&mut book)?;
    let formula = book.get_cell_formula(1, 3, 4)?;
    let undo_redo = restored && widths(&book)? == pasted;
    println!(
        "{}",
        json!({
            "formula": formula,
            "undo_redo": undo_redo,
            "widths_px": pasted,
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct NumberFormatPasteCase {
    number_format: String,
    source_value: f64,
    rebased_value: f64,
}

fn replay_paste_number_formats() -> book::Result<()> {
    let case: NumberFormatPasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.update_cell_with_number(0, 1, 1, case.source_value)?;
    book.update_cell_with_number(0, 4, 4, case.rebased_value)?;
    book.set_user_input(0, 2, 2, "=A1/2".into())?;
    let mut style = book.get_style_for_cell(0, 2, 2)?;
    style.num_fmt = case.number_format;
    style.font.i = true;
    book.set_cell_style(0, 2, 2, &style)?;
    for column in [4, 5] {
        book.update_cell_with_number(0, 5, column, 99.)?;
        let mut style = book.get_style_for_cell(0, 5, column)?;
        style.font.b = true;
        book.set_cell_style(0, 5, column, &style)?;
    }
    book.evaluate();
    let data = book.copy_grid(0, GridRange::between((2, 2), (2, 2)))?;
    let (mut values_edit, _) = book.paste_values_and_number_formats(0, (5, 4), &data)?;
    let (mut formulas_edit, _) = book.paste_formulas_and_number_formats(0, (5, 5), &data)?;
    let contents = |book: &book::Book| [4, 5].map(|column| cell(book, 0, 5, column));
    let pasted = contents(&book);
    let formats = [
        book.get_style_for_cell(0, 5, 4)?,
        book.get_style_for_cell(0, 5, 5)?,
    ];
    formulas_edit.swap(&mut book);
    values_edit.swap(&mut book);
    let restored = contents(&book) == [json!(99), json!(99)];
    values_edit.swap(&mut book);
    formulas_edit.swap(&mut book);
    let undo_redo = restored
        && contents(&book) == pasted
        && book.get_style_for_cell(0, 5, 4)? == formats[0]
        && book.get_style_for_cell(0, 5, 5)? == formats[1];
    let formulas = [
        book.get_cell_formula(0, 5, 4)?,
        book.get_cell_formula(0, 5, 5)?,
    ];
    println!(
        "{}",
        json!({
            "destination_style_preserved": formats.iter().all(|style| style.font.b && !style.font.i),
            "formats": formats.each_ref().map(|style| &style.num_fmt),
            "formulas": formulas,
            "undo_redo": undo_redo,
            "values": pasted,
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct SkipBlanksCase {
    source_inputs: [Option<String>; 3],
    destination_inputs: [String; 3],
}

fn replay_paste_skip_blanks() -> book::Result<()> {
    let case: SkipBlanksCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    for (column, (source, target)) in
        (1..=3).zip(case.source_inputs.into_iter().zip(case.destination_inputs))
    {
        if let Some(input) = source {
            book.set_user_input(0, 1, column, input)?;
        }
        book.set_user_input(0, 4, column, target)?;
    }
    book.evaluate();
    let copy = book.copy_grid(0, GridRange::between((1, 1), (1, 3)))?;
    let snapshot = |book: &book::Book| [1, 2, 3].map(|column| cell(book, 0, 4, column));
    let original = snapshot(&book);
    let (mut edit, _) =
        book.paste_cell_contents(0, (4, 1), &copy, book::PasteContent::Values, true)?;
    let updated = snapshot(&book);
    let changed = edit.len();
    edit.swap(&mut book);
    let restored = snapshot(&book) == original;
    edit.swap(&mut book);
    let undo_redo = restored && snapshot(&book) == updated;
    println!(
        "{}",
        json!({"cells_written": changed, "undo_redo": undo_redo, "values": updated})
    );
    Ok(())
}

#[derive(Deserialize)]
struct TransposePasteCase {
    source_values: [[Option<f64>; 3]; 2],
    existing_value: String,
}

fn replay_paste_transposed() -> book::Result<()> {
    let case: TransposePasteCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    for (row, cells) in (1..=2).zip(case.source_values) {
        for (col, value) in (1..=3).zip(cells) {
            if let Some(value) = value {
                book.update_cell_with_number(0, row, col, value)?;
            }
        }
    }
    book.update_cell_with_text(0, 6, 4, &case.existing_value)?;
    let copy = book.copy_grid(0, GridRange::between((1, 1), (2, 3)))?;
    let snapshot =
        |book: &book::Book| [5, 6, 7].map(|row| [4, 5].map(|col| cell(book, 0, row, col)));
    let before = snapshot(&book);
    let options = book::PasteOptions {
        transpose: true,
        skip_blanks: true,
    };
    let (mut edit, target) =
        book.paste_cell_contents(0, (5, 4), &copy, book::PasteContent::All, options)?;
    let values = snapshot(&book);
    edit.swap(&mut book);
    let restored = snapshot(&book) == before;
    edit.swap(&mut book);
    let undo_redo = restored && snapshot(&book) == values;
    println!(
        "{}",
        json!({
            "selected_range": [target.top, target.left, target.bottom, target.right],
            "undo_redo": undo_redo,
            "values": values,
        })
    );
    Ok(())
}

#[derive(Deserialize)]
struct PasteArithmeticCase {
    operand: f64,
    destination: [f64; 2],
}

fn replay_paste_arithmetic() -> book::Result<()> {
    use book::{PasteContent, PasteOperation, PasteOptions};
    let case: PasteArithmeticCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.update_cell_with_number(0, 1, 1, case.operand)?;
    for (row, value) in (4..=5).zip(case.destination) {
        book.update_cell_with_number(0, row, 3, value)?;
    }
    let copy = book.copy_grid(0, GridRange::between((1, 1), (1, 1)))?;
    let area = GridRange::between((4, 3), (5, 3));
    let values = |book: &book::Book| [4, 5].map(|row| cell(book, 0, row, 3));
    let original = values(&book);
    let mut scenario = serde_json::Map::new();
    let mut undo_redo = true;
    for (label, operation) in [
        ("add", PasteOperation::Add),
        ("subtract", PasteOperation::Subtract),
        ("multiply", PasteOperation::Multiply),
        ("divide", PasteOperation::Divide),
    ] {
        let (mut edit, _) = book.paste_arithmetic(
            0,
            area,
            &copy,
            PasteContent::Values,
            PasteOptions::default(),
            operation,
        )?;
        let result = values(&book);
        edit.swap(&mut book);
        let undo = values(&book) == original;
        edit.swap(&mut book);
        undo_redo &= undo && values(&book) == result;
        edit.swap(&mut book);
        scenario.insert(label.into(), json!(result));
    }
    scenario.insert("undo_redo".into(), json!(undo_redo));
    println!("{}", Value::Object(scenario));
    Ok(())
}

#[derive(Deserialize)]
struct PasteExceptBordersCase {
    source_value: f64,
    destination_value: f64,
}

fn replay_paste_except_borders() -> book::Result<()> {
    use ironcalc::base::types::{BorderItem, BorderStyle, Color};

    let case: PasteExceptBordersCase =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.update_cell_with_number(0, 1, 1, case.source_value)?;
    book.update_cell_with_number(0, 4, 3, case.destination_value)?;
    let mut source = book.get_style_for_cell(0, 1, 1)?;
    source.font.b = true;
    source.border.left = Some(BorderItem {
        style: BorderStyle::Double,
        color: Color::None,
    });
    book.set_cell_style(0, 1, 1, &source)?;
    let mut destination = book.get_style_for_cell(0, 4, 3)?;
    destination.border.bottom = Some(BorderItem {
        style: BorderStyle::Thick,
        color: Color::None,
    });
    book.set_cell_style(0, 4, 3, &destination)?;
    let copy = book.copy_grid(0, GridRange::between((1, 1), (1, 1)))?;
    let previous = cell(&book, 0, 4, 3);
    let (mut edit, _) = book.paste_cell_contents(
        0,
        (4, 3),
        &copy,
        book::PasteContent::AllExceptBorders,
        false,
    )?;
    let pasted = book.get_style_for_cell(0, 4, 3)?;
    let value = cell(&book, 0, 4, 3);
    edit.swap(&mut book);
    let restored =
        book.get_style_for_cell(0, 4, 3)? == destination && cell(&book, 0, 4, 3) == previous;
    edit.swap(&mut book);
    let undo_redo =
        restored && book.get_style_for_cell(0, 4, 3)? == pasted && cell(&book, 0, 4, 3) == value;
    println!(
        "{}",
        json!({
            "border_preserved": pasted.border == destination.border,
            "font_copied": pasted.font.b,
            "undo_redo": undo_redo,
            "value": value,
        })
    );
    Ok(())
}

fn replay_go_to_special() -> book::Result<()> {
    let [row, column]: [i32; 2] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (2, 2), "Produto\tValor\nItem\t9")?;
    book.set_language("en")?;
    book.set_user_input(0, 6, 2, "=SEQUENCE(3)".to_owned())?;
    book.evaluate();
    book.format_grid(
        0,
        GridRange::between((row, column), (row, column)),
        &FormatPatch {
            bold: Some(true),
            ..Default::default()
        },
    )?;
    let selection = |active, kind| -> book::Result<[i32; 4]> {
        let GridRange {
            top,
            left,
            bottom,
            right,
        } = book.special_selection(0, active, kind)?;
        Ok([top, left, bottom, right])
    };
    println!(
        "{}",
        json!({
            "array": selection((7, 2), SpecialSelection::CurrentArray)?,
            "last_cell": selection((3, 3), SpecialSelection::LastCell)?,
            "region": selection((3, 3), SpecialSelection::CurrentRegion)?,
        })
    );
    Ok(())
}

fn replay_special_cell_types() -> book::Result<()> {
    let grid: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &grid)?;
    let number = CellKinds {
        numbers: true,
        text: false,
        logical: false,
        errors: false,
    };
    let formulas = book.select_by_type(0, CellScope::Sheet, SpecialCriteria::Formulas, number)?;
    let constants = book.select_by_type(0, CellScope::Sheet, SpecialCriteria::Constants, number)?;
    let copied = book.copy_cell_areas(0, &formulas, false)?.text;
    let mut style = book.format_cell_areas(
        0,
        &formulas,
        &FormatPatch {
            bold: Some(true),
            ..Default::default()
        },
    )?;
    let styled = style.len();
    let mut clear = book.clear_cell_areas(0, &formulas)?;
    let cleared = clear.len();
    let untouched = cell(&book, 0, 1, 2);
    clear.swap(&mut book);
    style.swap(&mut book);
    println!(
        "{}",
        json!({
            "cleared": cleared,
            "constants": constants.coordinates().collect::<Vec<_>>(),
            "copied": copied,
            "formulas": formulas.coordinates().collect::<Vec<_>>(),
            "restored": cell(&book, 0, 1, 1),
            "styled": styled,
            "untouched": untouched,
        })
    );
    Ok(())
}

fn replay_visible_special_cells() -> book::Result<()> {
    let grid: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &grid)?;
    let target = book.filter_target(0, 1, 2)?;
    book.apply_filter_values(target, vec!["NAO".into()])?;
    book.set_column_hidden(0, 2, true)?;
    let rect = GridRange::between((2, 1), (6, 3));
    let visible = book.select_visible_cells(0, CellScope::Range(rect))?;
    let copied = book.copy_cell_areas(0, &visible, false)?.text;
    let marked = book.select_by_type(
        0,
        CellScope::Range(GridRange::between((2, 3), (6, 3))),
        SpecialCriteria::Constants,
        CellKinds {
            numbers: false,
            text: true,
            logical: false,
            errors: false,
        },
    )?;
    let marked_visible = book.select_visible_cells(0, CellScope::Areas(&marked))?;
    let (filter, rows) = book.saved_view_at(0, 1, 2).ok_or("Filtro ausente.")?;
    let selected = book.visible_filter_rows_in_areas(&filter, &rows, &marked_visible);
    let mut edit = book::deletion_with_filter(&book, &filter, &selected, Scope::Sheet, true)?;
    edit.swap(&mut book)?;
    let survivors: Vec<_> = (2..=4).map(|row| cell(&book, 0, row, 1)).collect();
    edit.swap(&mut book)?;
    let restored: Vec<_> = (2..=6).map(|row| cell(&book, 0, row, 1)).collect();
    println!(
        "{}",
        json!({
            "copied": copied,
            "removed_rows": selected,
            "restored": restored,
            "survivors": survivors,
            "visible_count": visible.count(),
        })
    );
    Ok(())
}

fn replay_blank_special_cells() -> book::Result<()> {
    let grid: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &grid)?;
    book.format_grid(
        0,
        GridRange::between((3, 4), (3, 4)),
        &FormatPatch {
            italic: Some(true),
            ..Default::default()
        },
    )?;
    let blanks = book.select_blank_cells(0, CellScope::Sheet)?;
    let mut format = book.format_cell_areas(
        0,
        &blanks,
        &FormatPatch {
            bold: Some(true),
            ..Default::default()
        },
    )?;
    let styled = format.len();
    let preserved = book.get_style_for_cell(0, 3, 4)?.font.i
        && !book.get_style_for_cell(0, 2, 2)?.font.b
        && book.get_cell_formula(0, 2, 2)?.is_some()
        && cell(&book, 0, 2, 3) == json!(0);
    format.swap(&mut book);
    let restored =
        book.get_style_for_cell(0, 3, 4)?.font.i && !book.get_style_for_cell(0, 3, 4)?.font.b;
    println!(
        "{}",
        json!({
            "blanks": blanks.coordinates().collect::<Vec<_>>(),
            "preserved": preserved,
            "styled": styled,
            "undo": restored,
        })
    );
    Ok(())
}

fn replay_special_differences() -> book::Result<()> {
    let grid: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &grid)?;
    let range = GridRange::between((1, 1), (3, 3));
    let rows = book.select_differences(
        0,
        CellScope::Range(range),
        (2, 2),
        book::DifferenceAxis::Rows,
    )?;
    let columns = book.select_differences(
        0,
        CellScope::Range(range),
        (2, 2),
        book::DifferenceAxis::Columns,
    )?;
    let mut edit = book.format_cell_areas(
        0,
        &columns,
        &FormatPatch {
            bold: Some(true),
            ..Default::default()
        },
    )?;
    let styled = edit.len();
    let reference_preserved = !book.get_style_for_cell(0, 2, 2)?.font.b;
    edit.swap(&mut book);
    println!(
        "{}",
        json!({
            "column_differences": columns.coordinates().collect::<Vec<_>>(),
            "reference_preserved": reference_preserved,
            "row_differences": rows.coordinates().collect::<Vec<_>>(),
            "styled": styled,
            "undo": !book.get_style_for_cell(0, 3, 1)?.font.b,
        })
    );
    Ok(())
}

fn replay_ctrl_enter() -> book::Result<()> {
    let grid: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &grid)?;
    let range = GridRange::between((1, 2), (4, 2));
    let blanks = book.select_blank_cells(0, CellScope::Range(range))?;
    let book::ValueEntry::Applied(Some(mut edit)) =
        book.prepare_selection_entry(0, (1, 2), CellScope::Areas(&blanks), "=A1+$D$1")?
    else {
        return Err("Entrada em bloco ausente.".into());
    };
    let column = |book: &book::Book| (1..=4).map(|row| cell(book, 0, row, 2)).collect::<Vec<_>>();
    let filled = column(&book);
    let formula_last = book.get_localized_cell_content(0, 4, 2)?;
    let count = edit.len();
    edit.swap(&mut book);
    println!(
        "{}",
        json!({"cells":count,"filled":filled,"formula_last":formula_last,"undo":column(&book)})
    );
    Ok(())
}

fn replay_remove_duplicates() -> book::Result<()> {
    let input: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &input)?;
    let area = GridRange::between((1, 1), (6, 3));
    let mut target = book.sort_target(0, area, (1, 1))?;
    target.has_header = true;
    let result = book.remove_duplicates(target, &[2, 3])?;
    let mut edit = result.edit.ok_or("Remoção de duplicatas ausente.")?;
    let ids = |book: &book::Book| (2..=7).map(|row| cell(book, 0, row, 1)).collect::<Vec<_>>();
    let neighbor = |book: &book::Book| (2..=6).map(|row| cell(book, 0, row, 4)).collect::<Vec<_>>();
    let retained = ids(&book);
    let outside = neighbor(&book);
    edit.swap(&mut book)?;
    println!(
        "{}",
        json!({
            "kept": result.remaining,
            "outside": outside,
            "removed": result.removed,
            "retained": retained,
            "undo": ids(&book),
        })
    );
    Ok(())
}

fn replay_fill_series() -> book::Result<()> {
    let input: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &input)?;
    let options = book::SeriesOptions {
        layout: book::SeriesLayout::Columns,
        kind: book::SeriesKind::Growth,
        step: 2.,
        stop: None,
        trend: false,
    };
    let col = |column| GridRange::between((1, column), (4, column));
    book.fill_series(0, col(1), options)?;
    let (mut dates, _) = book.fill_series(
        0,
        col(2),
        book::SeriesOptions {
            kind: book::SeriesKind::Date(book::DateUnit::Month),
            step: 1.,
            ..options
        },
    )?;
    book.fill_series(
        0,
        col(3),
        book::SeriesOptions {
            kind: book::SeriesKind::Auto,
            ..options
        },
    )?;
    let snapshot = (1..=4)
        .map(|r| (1..=3).map(|c| cell(&book, 0, r, c)).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let date_format = book.series_starts_with_date(0, 4, 2)?;
    dates.swap(&mut book);
    println!(
        "{}",
        json!({
            "date_format": date_format,
            "series": snapshot,
            "undo_dates": (1..=4).map(|r| cell(&book, 0, r, 2)).collect::<Vec<_>>()
        })
    );
    Ok(())
}

fn replay_conditional_highlight() -> book::Result<()> {
    use book::{HighlightCondition, HighlightRule};
    use ironcalc::base::types::Color;

    let input: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &input)?;
    let color = Color::from_rgb("#E0F0E6")?;
    let palette = (color.clone(), Color::from_rgb("#204D35")?);
    book.add_highlight_rule(
        0,
        HighlightRule {
            range: "A1:A4".into(),
            condition: HighlightCondition::Duplicate,
            stop_if_true: false,
        },
        palette.clone(),
    )?;
    book.add_highlight_rule(
        0,
        HighlightRule {
            range: "C1:C4".into(),
            condition: HighlightCondition::Formula("=$B1>=20".into()),
            stop_if_true: true,
        },
        palette,
    )?;
    let marked = |book: &book::Book, col| -> book::Result<Vec<_>> {
        (1..=4)
            .map(|row| {
                let style = book.get_extended_style_for_cell(0, row, col)?.style;
                Ok(style.fill.color == color)
            })
            .collect()
    };
    let duplicates = marked(&book, 1)?;
    let mut rule = book
        .highlight_rule(0, 0)
        .ok_or("A regra de realce não foi criada.")?;
    rule.condition = HighlightCondition::Unique;
    let mut edit = book
        .edit_highlight_rule(0, 0, rule, None)?
        .ok_or("A regra não foi editada.")?;
    let unique = marked(&book, 1)?;
    edit.swap(&mut book)?;
    println!(
        "{}",
        json!({
            "duplicates": duplicates,
            "formula": marked(&book, 3)?,
            "undo": marked(&book, 1)?,
            "unique": unique,
        })
    );
    Ok(())
}

fn replay_sort_appearance() -> book::Result<()> {
    use book::{SortDirection, SortLevel, SortOrder};
    use rustcel::filter::ColorFilterKind;

    let input: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), &input)?;
    for (row, fill) in [(2, "#00A0A0"), (4, "#E00000"), (5, "#E00000")] {
        book.format_grid(
            0,
            GridRange::between((row, 1), (row, 1)),
            &FormatPatch {
                fill: Some(fill.into()),
                ..Default::default()
            },
        )?;
    }
    let location = GridRange::between((1, 1), (1, 1));
    let target = book.sort_target(0, location, (1, 1))?;
    let color = |rgb, last| SortLevel {
        column: 1,
        order: SortOrder::Color {
            kind: ColorFilterKind::Fill,
            rgb: Some(rgb),
            last,
        },
    };
    let levels = [
        color(0xE00000, false),
        color(0x00A0A0, true),
        SortLevel {
            column: 2,
            order: SortOrder::Value(SortDirection::Ascending),
        },
    ];
    let mut edit = book.plan_sort_levels(target, &levels)?;
    edit.swap(&mut book)?;
    let rows = |book: &book::Book| (2..=5).map(|row| cell(book, 0, row, 1)).collect::<Vec<_>>();
    let sorted = rows(&book);
    let mut target = book.sort_target(0, location, (1, 1))?;
    let saved = book.saved_sort_levels(&mut target).as_deref() == Some(&levels[..]);
    edit.swap(&mut book)?;
    println!(
        "{}",
        json!({
            "levels_saved": saved,
            "sorted": sorted,
            "undo": rows(&book),
        })
    );
    Ok(())
}

fn replay_advanced_filter() -> book::Result<()> {
    let input: String =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (5, 1), &input)?;
    book.paste_text(
        0,
        (1, 5),
        "Frente\tValor\tValor\nNAO\t>=100\t<300\nSIM\t>=300",
    )?;
    let options = book::AdvancedFilterOptions {
        source: GridRange::between((5, 1), (10, 3)),
        criteria: Some(GridRange::between((1, 5), (3, 7))),
        unique: true,
    };
    let plan = book.plan_advanced_filter(0, options)?;
    let (view, undo) = book.apply_advanced_filter(plan)?;
    let hidden = (6..=10)
        .map(|row| book.is_row_hidden(0, row))
        .collect::<Result<Vec<_>, _>>()?;
    undo.ok_or("Filtro sem histórico")?.swap(&mut book);
    let plan = book.plan_advanced_filter(0, options)?;
    book.copy_advanced_filter(plan, GridRange::between((1, 10), (1, 10)))?;
    println!(
        "{}",
        json!({
            "cleared": book.saved_view(0).is_none(),
            "copied": [cell(&book, 0, 2, 10), cell(&book, 0, 3, 10)],
            "hidden": hidden,
            "rows": view.ok_or("Filtro sem linhas")?.1,
        })
    );
    Ok(())
}

fn replay_consolidation() -> book::Result<()> {
    let input: [String; 2] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Equipe d'abril")?;
    book.add_sheet("Maio")?;
    book.paste_text(1, (1, 1), &input[0])?;
    book.paste_text(2, (1, 1), &input[1])?;
    let sources = [1, 2].map(|sheet| book::ConsolidationSource {
        sheet,
        range: GridRange::between((1, 1), (3, 2)),
    });
    let options = book::ConsolidationOptions {
        top_labels: true,
        left_labels: true,
        link_sources: true,
        ..Default::default()
    };
    let plan = book.plan_consolidation(0, (1, 1), &sources, options)?;
    let (mut edit, _) = book.apply_consolidation(plan, false)?;
    let values = [cell(&book, 0, 2, 2), cell(&book, 0, 3, 2)];
    book.paste_text(2, (3, 2), "9")?;
    let updated = cell(&book, 0, 2, 2);
    let labels = [cell(&book, 0, 2, 1), cell(&book, 0, 3, 1)];
    edit.swap(&mut book);
    println!(
        "{}",
        json!({ "labels": labels, "updated": updated, "values": values, "undo": cell(&book, 0, 2, 2) })
    );
    Ok(())
}

fn replay_goal_seek() -> book::Result<()> {
    let target: f64 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), "2\t=A1*A1\t=B1+1")?;
    let plan = book.plan_goal_seek(book::GoalSeekRequest {
        sheet: 0,
        input: (1, 1),
        formula: (1, 3),
        target,
    })?;
    let found = plan.estimate.ok_or("Meta sem proposta")?;
    let before = cell(&book, 0, 1, 1);
    let (mut edit, _) = book.apply_goal_seek(plan)?;
    let CellValue::Number(result) = book.get_cell_value_by_index(0, 1, 3)? else {
        return Err("A fórmula não retornou um número".into());
    };
    let on_target = (result - target).abs() < 1e-7 && found.reached;
    let CellValue::Number(applied) = book.get_cell_value_by_index(0, 1, 1)? else {
        return Err("A entrada não recebeu um número".into());
    };
    edit.swap(&mut book);
    println!(
        "{}",
        json!({ "before": before, "input": applied.round() as i64, "on_target": on_target, "undo": cell(&book, 0, 1, 1) })
    );
    Ok(())
}

fn replay_scenarios() -> book::Result<()> {
    let input: [f64; 2] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (2, 2), "100\n30\n=B2-B3")?;
    for (name, entry, value) in [("Receita", (2, 2), input[0]), ("Custos", (3, 2), input[1])] {
        book.edit_scenario(
            0,
            None,
            book::Scenario::new(
                name.into(),
                vec![book::ScenarioInput::new(
                    entry,
                    book::ScenarioValue::Number(value),
                )],
            ),
        )?;
    }
    let mut edit = book.show_scenario(0, 0)?;
    let shown = cell(&book, 0, 4, 2);
    edit.swap(&mut book);
    book.edit_scenario_summary(0, &[(4, 2)])?;
    let summary = (2..=4)
        .map(|col| cell(&book, 1, 7, col))
        .collect::<Vec<_>>();
    println!(
        "{}",
        json!({ "shown": shown, "summary": summary, "undo": cell(&book, 0, 4, 2) })
    );
    Ok(())
}

fn replay_data_table() -> book::Result<()> {
    let [x, y, a, b]: [i32; 4] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), "100\t200\t1")?;
    book.paste_text(0, (2, 4), &format!("=A1*B1+C1\t{x}\t{y}\n{a}\n{b}"))?;
    let plan = book.plan_data_table(
        0,
        book::DataTableOptions {
            range: GridRange::between((2, 4), (4, 6)),
            row_input: Some((1, 1)),
            column_input: Some((1, 2)),
        },
    )?;
    let (mut edit, _) = book.apply_data_table(plan, false)?;
    let read = |book: &book::Book| {
        (3..=4)
            .map(|row| [cell(book, 0, row, 5), cell(book, 0, row, 6)])
            .collect::<Vec<_>>()
    };
    let before = read(&book);
    book.paste_text(0, (1, 3), "10")?;
    let updated = read(&book);
    edit.swap(&mut book);
    println!(
        "{}",
        json!({ "original": before, "recalculated": updated, "undo": cell(&book, 0, 3, 5) })
    );
    Ok(())
}

fn replay_formula_audit() -> book::Result<()> {
    use book::{AuditDirection, FormulaAudit};
    let base: i32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.set_language("en")?;
    book.add_sheet("Resumo")?;
    book.paste_text(0, (2, 1), &format!("{base}\t=A2*2\t=SUM(A2:B2)"))?;
    book.paste_text(1, (1, 1), "=Planilha1!C2*3")?;
    let mut precedents = FormulaAudit::new(
        SearchAddress {
            sheet: 1,
            row: 1,
            column: 1,
        },
        AuditDirection::Precedents,
    );
    let mut dependents = FormulaAudit::new(
        SearchAddress {
            sheet: 0,
            row: 2,
            column: 2,
        },
        AuditDirection::Dependents,
    );
    let collect = |trace: &FormulaAudit| {
        trace
            .levels()
            .iter()
            .map(|level| {
                level
                    .iter()
                    .map(|edge| {
                        let area = edge.precedent.range;
                        let target = edge.dependent;
                        json!([
                            [
                                edge.precedent.sheet as i32,
                                area.top,
                                area.left,
                                area.bottom,
                                area.right
                            ],
                            [target.sheet as i32, target.row, target.column]
                        ])
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    for _ in 0..4 {
        precedents.advance(&book);
        dependents.advance(&book);
    }
    println!(
        "{}",
        json!({"precedents": collect(&precedents), "dependents": collect(&dependents),
        "result": cell(&book, 1, 1, 1)})
    );
    Ok(())
}

fn replay_show_formulas() -> book::Result<()> {
    let input: i32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Resumo")?;
    book.paste_text(0, (1, 1), &format!("{input}\t=A1*6"))?;
    book.paste_text(1, (1, 1), "=Planilha1!B1+1")?;
    let before = cell(&book, 0, 1, 2);
    book.set_sheet_show_formulas(0, true)?;
    let formula = book.shown_formula(0, 1, 2);
    let constant = book.shown_formula(0, 1, 1);
    let other = book.shown_formula(1, 1, 1);
    let dependent = cell(&book, 1, 1, 1);
    book.set_sheet_show_formulas(0, false)?;
    let after = cell(&book, 0, 1, 2);
    println!(
        "{}",
        json!({"after": after, "before": before, "constant": constant, "dependent": dependent, "formula": formula, "other_sheet_formula": other})
    );
    Ok(())
}

fn replay_watches() -> book::Result<()> {
    let input: i32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Resumo")?;
    book.paste_text(0, (1, 1), &format!("{input}\t=A1*6"))?;
    book.paste_text(1, (2, 3), "=Planilha1!B1+1")?;
    let (added, _) = book.add_watches(1, [(2, 3), (2, 3)])?;
    let mut insert = book::insertion(&book, 1, 2, 2)?;
    insert.swap(&mut book)?;
    let watch = book.watch_addresses()[0];
    let before = cell(&book, watch.sheet, watch.row, watch.column);
    book.paste_text(0, (1, 1), &(input + 2).to_string())?;
    let after = cell(&book, watch.sheet, watch.row, watch.column);
    println!(
        "{}",
        json!({"added":added,"after":after,"before":before,"watch":watch})
    );
    Ok(())
}

fn replay_formula_errors() -> book::Result<()> {
    let input: i32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.paste_text(0, (1, 1), "0\t=1/A1\t=B1*2")?;
    let scan = |book: &book::Book| -> book::Result<Vec<i32>> {
        Ok(book
            .scan_formula_errors(0)?
            .into_iter()
            .map(|at| at.column)
            .collect())
    };
    let before = scan(&book)?;
    book.ignore_formula_error(SearchAddress {
        sheet: 0,
        row: 1,
        column: 2,
    })?;
    let ignored = scan(&book)?;
    book.reset_ignored_formula_errors();
    let restored = scan(&book)?;
    book.paste_text(0, (1, 1), &input.to_string())?;
    println!(
        "{}",
        json!({"before":before,"ignored":ignored,"restored":restored,"corrected":scan(&book)?})
    );
    Ok(())
}

fn replay_formula_evaluation() -> book::Result<()> {
    let input: i32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.set_language("en")?;
    book.set_locale("en")?;
    book.paste_text(0, (1, 1), &format!("{input}\t=A1*2"))?;
    book.update_cell_with_formula(0, 1, 3, "=IF(A1>0,B1+3*4,1/0)".into())?;
    book.update_cell_with_formula(0, 1, 4, "=B1+B1".into())?;
    book.evaluate();
    let before = formula_snapshot(&book)?;
    let address = |column| CellReferenceIndex {
        sheet: 0,
        row: 1,
        column,
    };
    let trace = book.evaluate_formula_steps(address(3))?;
    let target = trace
        .steps
        .iter()
        .find_map(|step| step.reference)
        .ok_or("Referência não encontrada.")?;
    let reference = book.evaluate_formula_steps(target)?;
    let repeated = book.evaluate_formula_steps(address(4))?;
    let arithmetic = trace
        .steps
        .iter()
        .find(|step| step.expression == "3*4")
        .map(|step| &step.value);
    println!(
        "{}",
        json!({
            "arithmetic": arithmetic,
            "repeated_reference": repeated.steps.iter().filter(|step| step.reference.is_some()).count(),
            "reference": reference.result,
            "result": trace.result,
            "skipped_division": trace.steps.iter().all(|step| step.expression != "1/0"),
            "unchanged": formula_snapshot(&book)? == before
        })
    );
    Ok(())
}

fn replay_calculation_modes() -> book::Result<()> {
    let new_input: u32 =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Resumo")?;
    book.paste_text(0, (1, 1), "2\t=A1*3")?;
    book.paste_text(1, (1, 1), "3\t=A1*5")?;
    let values = |book: &book::Book| [cell(book, 0, 1, 2), cell(book, 1, 1, 2)];
    book.swap_calculation_options(&mut book::CalculationOptions {
        mode: book::CalculationMode::Manual,
        on_save: false,
    });
    book.paste_text(0, (1, 1), &new_input.to_string())?;
    book.paste_text(1, (1, 1), &new_input.to_string())?;
    let deferred = values(&book);
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("manual.xlsx");
    book.prepare_calculation_for_save()?;
    book::save(&book, &path)?;
    let (mut book, _) = book::open(&path)?;
    let reopened = values(&book);
    let manual = book.calculation_mode() == book::CalculationMode::Manual;
    book.calculate_now(Some(1))?;
    let active = values(&book);
    book.calculate_now(None)?;
    println!(
        "{}",
        json!({ "deferred": deferred, "manual": manual, "reopened": reopened,
        "active": active, "all": values(&book), "pending": book.calculation_pending() })
    );
    Ok(())
}

fn replay_text_import() -> book::Result<()> {
    use std::io::{BufWriter, Write};

    #[derive(Deserialize)]
    struct Input {
        rows: usize,
        #[serde(default)]
        measure: bool,
    }
    let input: Input =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    if !(1..=1_048_575).contains(&input.rows) {
        return Err("Informe um número de registros entre 1 e 1048575.".into());
    }
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("Movimentos.csv");
    let file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "Código;Nome;Valor;Data;Nota").map_err(|error| error.to_string())?;
    for index in 1..=input.rows {
        writeln!(
            writer,
            "{index:08};Pessoa {};1.234,50;2026-12-02;=1+1",
            index % 1000
        )
        .map_err(|error| error.to_string())?;
    }
    writer.flush().map_err(|error| error.to_string())?;
    drop(writer);
    let (source, options, preview) = book::DelimitedSource::open(path)?;
    let mut book = book::blank();
    let started = Instant::now();
    let mut edit = book.import_delimited_text(&source, &options, |_| {})?;
    let elapsed = started.elapsed();
    let rows = edit.rows;
    let last = cell(&book, 1, rows as i32 + 1, 1);
    let amount = cell(&book, 1, 2, 3);
    edit.swap(&mut book)?;
    let undone = book.workbook.worksheets.len() == 1 && book.workbook.tables.is_empty();
    edit.swap(&mut book)?;
    let mut report = json!({
        "active": book.active_tab(), "columns": preview.width, "first": cell(&book, 1, 2, 1),
        "last": last, "literal": cell(&book, 1, 2, 5), "rows": rows, "table": book.workbook.tables.len(),
        "undone": undone, "value": amount
    });
    if input.measure {
        report["import_ms"] = json!(elapsed.as_millis());
    }
    println!("{report}");
    Ok(())
}

fn replay_text_export() -> book::Result<()> {
    use std::io::{BufWriter, Write};

    #[derive(Deserialize)]
    struct Input {
        rows: usize,
        #[serde(default)]
        measure: bool,
    }
    let input: Input =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    if !(2..=1_048_575).contains(&input.rows) {
        return Err("Informe de 2 a 1048575 registros.".into());
    }
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let source = directory.path().join("Origem.csv");
    let file = std::fs::File::create(&source).map_err(|error| error.to_string())?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "Estado;Código;Valor;Data").map_err(|error| error.to_string())?;
    for index in 1..=input.rows {
        let state = if index % 2 == 0 { "NÃO" } else { "SIM" };
        writeln!(writer, "{state};{index:08};12,50;2026-12-03")
            .map_err(|error| error.to_string())?;
    }
    writer.flush().map_err(|error| error.to_string())?;
    drop(writer);
    let (source, options, _) = book::DelimitedSource::open(source)?;
    let mut workbook = book::blank();
    workbook.import_delimited_text(&source, &options, |_| {})?;
    let target = workbook.filter_target(1, 1, 1)?;
    workbook.apply_filter_values(target, vec!["NÃO".into()])?;
    let area = workbook
        .text_export_filter_area(1, (1, 1))
        .ok_or("Filtro ausente.")?;
    let options = book::TextExportOptions {
        area: book::TextExportArea::Range(area),
        visible_only: true,
        ..Default::default()
    };
    let output = directory.path().join("Visiveis.csv");
    let start = Instant::now();
    let report = book::export_text(&workbook, 1, &options, &output, None, |_| {})?;
    let elapsed = start.elapsed();
    let mut csv = csv::ReaderBuilder::new()
        .has_headers(false)
        .delimiter(b';')
        .from_path(&output)
        .map_err(|error| error.to_string())?;
    let mut record = csv::StringRecord::new();
    if !csv
        .read_record(&mut record)
        .map_err(|error| error.to_string())?
    {
        return Err("Cabeçalho ausente na exportação.".into());
    }
    let header = record.iter().map(str::to_owned).collect::<Vec<_>>();
    let mut saved = 0usize;
    let mut first = None;
    let mut selected_only = true;
    while csv
        .read_record(&mut record)
        .map_err(|error| error.to_string())?
    {
        saved += 1;
        first.get_or_insert_with(|| record.get(1).unwrap_or_default().to_owned());
        selected_only &= record.get(0) == Some("NÃO");
    }
    let mut info = json!({
        "columns": report.columns, "data_rows": saved, "first_id": first,
        "header": header, "rows": report.rows, "selected_only": selected_only
    });
    if input.measure {
        info["export_ms"] = json!(elapsed.as_millis());
    }
    println!("{info}");
    Ok(())
}

fn replay_text_columns() -> book::Result<()> {
    use book::{GridRange, SplitColumnFormat, SplitDateOrder, TextSplit};

    let input: Vec<String> =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let count = i32::try_from(input.len()).map_err(|error| error.to_string())?;
    let mut model = book::blank();
    for (index, value) in input.iter().enumerate() {
        model.update_cell_with_text(0, index as i32 + 1, 1, value)?;
    }
    model.update_cell_with_text(0, 1, 5, "ANTERIOR")?;
    let source = GridRange::between((1, 1), (count, 1));
    let plan = model.plan_text_columns(
        0,
        source,
        (1, 3),
        &TextSplit::Delimited {
            delimiters: vec![';'],
            qualifier: Some('"'),
            combine: false,
        },
        &[
            SplitColumnFormat::Text,
            SplitColumnFormat::Skip,
            SplitColumnFormat::Date(SplitDateOrder::Mdy),
        ],
    )?;
    let overwrites = plan.overwrites;
    let (mut edit, area) = model.apply_text_columns(plan)?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let output = directory.path().join("Convertido.xlsx");
    book::save(&model, &output)?;
    let (saved, limitations) = book::open(&output)?;
    if !limitations.is_empty() {
        return Err(limitations.join(", "));
    }
    let rows = (1..=count)
        .map(|row| {
            Ok(json!([
                cell(&saved, 0, row, 3),
                saved.get_formatted_cell_value(0, row, 4)?,
                cell(&saved, 0, row, 5)
            ]))
        })
        .collect::<book::Result<Vec<_>>>()?;
    edit.swap(&mut model);
    println!(
        "{}",
        json!({
            "overwrites":overwrites,
            "restored":cell(&model, 0, 1, 5),
            "right_column":area.right,
            "rows":rows,
        })
    );
    Ok(())
}

fn replay_validation_criteria() -> book::Result<()> {
    use book::{
        CriteriaSettings, GridRange, ListAlert, ValidationKind, ValidationOperator,
        ValidationSettings, ValueEntry,
    };

    let entries: [String; 4] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut model = book::blank();
    let whole = GridRange::between((2, 1), (3, 1));
    let time = GridRange::between((2, 2), (3, 2));
    for (area, kind, first, second, alert) in [
        (whole, ValidationKind::Whole, "1", "10", ListAlert::Stop),
        (
            time,
            ValidationKind::Time,
            "08:30",
            "17:30",
            ListAlert::Warning,
        ),
    ] {
        model.edit_validation(
            0,
            area,
            Some(ValidationSettings::Criteria(CriteriaSettings {
                kind,
                operator: ValidationOperator::Between,
                first: first.into(),
                second: second.into(),
                allow_blank: true,
                alert,
            })),
        )?;
    }
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("Validação.xlsx");
    book::save(&model, &path)?;
    let (mut model, limitations) = book::open(&path)?;
    if !limitations.is_empty() {
        return Err(limitations.join(", "));
    }
    let [valid_number, invalid_number, valid_time, invalid_time] = entries;
    model.edit_value(0, 2, 1, valid_number)?;
    let blocked = model.prepare_value_entry(0, 2, 1, invalid_number).is_err();
    model.edit_value(0, 2, 2, valid_time)?;
    let ValueEntry::Confirm(confirm) = model.prepare_value_entry(0, 2, 2, invalid_time)? else {
        return Err("A regra de horário deveria pedir confirmação.".into());
    };
    let prior = model.get_formatted_cell_value(0, 2, 2)?;
    let warning = confirm.warning;
    let mut undo = confirm.accept(&mut model);
    let accepted = model.get_formatted_cell_value(0, 2, 2)?;
    undo.swap(&mut model);
    let restored = model.get_formatted_cell_value(0, 2, 2)?;
    println!(
        "{}",
        json!({
            "accepted_time": accepted, "blocked": blocked, "numeric_value": cell(&model, 0, 2, 1),
            "pending_time":prior, "restored_time":restored, "warning":warning,
        })
    );
    Ok(())
}

fn replay_validation_formula() -> book::Result<()> {
    use book::{CustomValidationSettings, GridRange, ListAlert, ValidationSettings, ValueEntry};

    let [first, second]: [String; 2] =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    let mut model = book::blank();
    let area = GridRange::between((2, 1), (5, 1));
    model.edit_validation(
        0,
        area,
        Some(ValidationSettings::Custom(CustomValidationSettings {
            formula: "=CONT.SE($A$2:$A$5;A2)=1".into(),
            allow_blank: true,
            alert: ListAlert::Warning,
        })),
    )?;
    model.edit_value(0, 2, 1, first.clone())?;
    let mut insertion = book::insertion(&model, 0, 3, 3)?;
    insertion.swap(&mut model)?;
    let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = folder.path().join("Unicidade.xlsx");
    book::save(&model, &path)?;
    let (mut model, limitations) = book::open(&path)?;
    if !limitations.is_empty() {
        return Err(limitations.join(", "));
    }
    let cell_at = GridRange::between((4, 1), (4, 1));
    let Some(ValidationSettings::Custom(settings)) = model.validation_settings(0, cell_at) else {
        return Err("A regra de unicidade não acompanhou a inserção.".into());
    };
    let pending = matches!(
        model.prepare_value_entry(0, 4, 1, first)?,
        ValueEntry::Confirm(_)
    );
    let preserved = cell(&model, 0, 4, 1);
    model.edit_value(0, 4, 1, second)?;
    println!(
        "{}",
        json!({
            "formula":settings.formula,
            "pending":pending,
            "preserved":preserved,
            "value":cell(&model, 0, 4, 1),
        })
    );
    Ok(())
}

fn replay_validation_messages() -> book::Result<()> {
    use book::{
        CriteriaSettings, GridRange, ListAlert, ValidationKind, ValidationMessages,
        ValidationOperator, ValidationSettings, ValueEntry,
    };

    #[derive(Deserialize)]
    struct Input {
        rows: i32,
        #[serde(default)]
        measure: bool,
    }
    let input: Input =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
    if !(2..=1_048_575).contains(&input.rows) {
        return Err("Informe de 2 a 1048575 registros.".into());
    }
    let mut model = book::blank();
    let area = GridRange::between((2, 1), (input.rows + 1, 1));
    for row in 2..=input.rows + 1 {
        model.update_cell_with_number(0, row, 1, if row % 2 == 0 { -1. } else { 1. })?;
    }
    model.edit_validation_with_messages(
        0,
        area,
        Some(ValidationSettings::Criteria(CriteriaSettings {
            kind: ValidationKind::Whole,
            operator: ValidationOperator::Greater,
            first: "0".into(),
            second: String::new(),
            allow_blank: true,
            alert: ListAlert::Warning,
        })),
        Some(&ValidationMessages {
            show_input: true,
            input_title: "Quantidade".into(),
            input: "Digite um inteiro positivo.".into(),
            error_title: "Confira a quantidade".into(),
            error: "Quantidade fora da faixa.".into(),
        }),
    )?;
    if !input.measure {
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        let path = folder.path().join("Instruções.xlsx");
        book::save(&model, &path)?;
        let (saved, limitations) = book::open(&path)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        model = saved;
    }
    let start = Instant::now();
    let invalid = model.invalid_validation_cells(0)?;
    let elapsed = start.elapsed();
    let Some((title, text)) = model.validation_input_message(0, 2, 1) else {
        return Err("Mensagem de entrada ausente.".into());
    };
    let prompt = json!([title, text]);
    let ValueEntry::Confirm(error) = model.prepare_value_entry(0, 3, 1, "-2".into())? else {
        return Err("Alerta personalizado ausente.".into());
    };
    let pending = cell(&model, 0, 3, 1);
    let mut info = json!({
        "error": [error.title, error.message],
        "first_invalid":invalid.iter().min().map(|&(row, _)| row),
        "invalid":invalid.len(),
        "original_value":pending,
        "prompt":prompt,
    });
    if input.measure {
        info["audit_ms"] = json!(elapsed.as_millis());
    }
    println!("{info}");
    Ok(())
}

fn cell(book: &book::Book, sheet: u32, row: i32, col: i32) -> Value {
    match book.get_cell_value_by_index(sheet, row, col).unwrap() {
        CellValue::None => Value::Null,
        CellValue::Boolean(b) => json!(b),
        CellValue::String(s) => json!(s),
        CellValue::Number(n) if n.fract() == 0.0 && n.abs() < i64::MAX as f64 => json!(n as i64),
        CellValue::Number(n) => json!(n),
    }
}

fn formula_snapshot(book: &book::Book) -> book::Result<Vec<(u32, i32, i32, String, String)>> {
    let mut snapshot = Vec::new();
    for (index, sheet) in book.workbook.worksheets.iter().enumerate() {
        if sheet.shared_formulas.is_empty() {
            continue;
        }
        for (row, column, cell) in sheet.sheet_data.cells() {
            if cell.has_formula() {
                let index = index as u32;
                let formula = book
                    .get_cell_formula(index, row, column)?
                    .ok_or("Fórmula ausente.")?;
                let value = book.get_formatted_cell_value(index, row, column)?;
                snapshot.push((index, row, column, formula, value));
            }
        }
    }
    Ok(snapshot)
}

fn parse_reference_date(value: &str) -> book::Result<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| "Data de referência inválida.".into())
}

fn run_deadline_scenario(args: &[String]) -> book::Result<()> {
    let [source, sheet_index, header, value, expected] = args else {
        return Err("Use deadline-scenario ARQUIVO ÍNDICE_DA_ABA CABEÇALHO VALOR CONTAGEM.".into());
    };
    let sheet = sheet_index
        .parse::<u32>()
        .map_err(|_| "Índice de aba inválido.")?;
    let expected = expected
        .parse::<usize>()
        .map_err(|_| "Contagem de linhas inválida.")?;
    let started = Instant::now();
    let (mut workbook, limitations) = book::open_with_progress(Path::new(source), |_| {})?;
    let open_seconds = started.elapsed().as_secs_f64();
    println!("{}", json!({ "stage": "open", "seconds": open_seconds }));
    if !limitations.is_empty() {
        return Err(limitations.join(", "));
    }
    let area = workbook
        .range_auto_filter(sheet)
        .ok_or("AutoFiltro de intervalo ausente na aba.")?;
    let column = (area.left..=area.right)
        .find(|&col| {
            workbook
                .get_formatted_cell_value(sheet, area.top, col)
                .is_ok_and(|label| label.trim() == header)
        })
        .ok_or("Cabeçalho ausente no AutoFiltro.")?;
    let filter_started = Instant::now();
    let target = workbook.filter_target(sheet, area.top, column)?;
    let (choices, _) = workbook.list_filter_choices(&target)?;
    let choice_seconds = filter_started.elapsed().as_secs_f64();
    let option = choices
        .iter()
        .find(|choice| &choice.label == value)
        .ok_or("Valor ausente na lista do AutoFiltro.")?;
    if option.count != expected {
        return Err(format!(
            "A opção do AutoFiltro tem {} linhas. O teste exige {expected}.",
            option.count
        ));
    }
    let (view, _) = workbook.edit_filter_values(target, vec![option.label.clone()])?;
    let filter_seconds = filter_started.elapsed().as_secs_f64();
    let (filter, visible) = view.ok_or("O AutoFiltro não foi aplicado.")?;
    if visible.len() != expected {
        return Err(format!("O AutoFiltro exibiu {} linhas.", visible.len()));
    }
    println!(
        "{}",
        json!({ "stage": "filter", "seconds": filter_seconds, "list_seconds": choice_seconds,
                "visible_rows": visible.len() })
    );
    let delete_started = Instant::now();
    let mut edit = book::deletion(&workbook, &filter, &visible, Scope::Sheet)?;
    let prepare_seconds = delete_started.elapsed().as_secs_f64();
    edit.swap(&mut workbook)?;
    let delete_seconds = delete_started.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({ "stage": "delete", "seconds": delete_seconds, "prepare_seconds": prepare_seconds })
    );
    let remaining = workbook
        .range_auto_filter(sheet)
        .ok_or("AutoFiltro ausente após exclusão.")?;
    if remaining.top != area.top || (area.bottom - remaining.bottom) as usize != expected {
        return Err("O intervalo resultante não corresponde às linhas selecionadas.".into());
    }
    let target = workbook.filter_target(sheet, remaining.top, column)?;
    let choices = workbook.list_filter_choices(&target)?.0;
    if choices.iter().any(|choice| &choice.label == value) {
        return Err("O valor filtrado permaneceu no intervalo após a exclusão.".into());
    }
    let passed = open_seconds < 10. && filter_seconds < 5. && delete_seconds <= 5.;
    println!(
        "{}",
        json!({ "stage": "gate", "passed": passed, "deleted_rows": expected })
    );
    if passed {
        Ok(())
    } else {
        Err("O cenário ainda excede o limite de tempo da versão 0.78.".into())
    }
}

fn sort_snapshot(book: &book::Book) -> SheetData {
    let mut snapshot = book.workbook.worksheets[0].sheet_data.clone();
    // Excel stores an error code. Recalculation can add a more detailed message.
    let errors: Vec<_> = snapshot
        .cells()
        .filter_map(|(row, column, cell)| {
            matches!(
                cell.as_ref(),
                Cell::CellFormula {
                    v: FormulaValue::Error { .. },
                    ..
                } | Cell::ArrayFormula {
                    v: FormulaValue::Error { .. },
                    ..
                }
            )
            .then_some((row, column))
        })
        .collect();
    for (row, column) in errors {
        if let Some(
            Cell::CellFormula {
                v: FormulaValue::Error { d, .. },
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Error { d, .. },
                ..
            },
        ) = snapshot.cell_mut(row, column)
        {
            d.m.clear();
        }
    }
    snapshot
}

fn replay_outline() -> book::Result<()> {
    use book::{OutlineAction as Action, OutlineAxis as Axis};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "10\n20\n30\n40")?;
    sheet.update_cell_with_formula(0, 1, 5, "=SUBTOTAL(109;A1:A4)".into())?;
    sheet.evaluate();
    sheet.edit_outline(0, Axis::Rows, Action::Group(2, 4))?;
    sheet.edit_outline(0, Axis::Rows, Action::Group(2, 3))?;
    sheet.edit_outline(0, Axis::Rows, Action::ShowLevel(2))?;
    sheet.edit_outline(0, Axis::Columns, Action::Group(2, 3))?;
    sheet.edit_outline(0, Axis::Columns, Action::ShowLevel(1))?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("outline.xlsx");
    book::save(&sheet, &path)?;
    let (mut reopened, limitations) = book::open(&path)?;
    let outline = &reopened.workbook.worksheets[0].outline;
    let collapsed_total = reopened.get_formatted_cell_value(0, 1, 5)?;
    let hidden_column = outline.columns.hides(2);
    let level = outline.rows.max_depth();
    let group = outline.rows.groups()[1];
    reopened.edit_outline(0, Axis::Rows, Action::Toggle(group))?;
    println!(
        "{}",
        json!({
            "collapsed_total": collapsed_total,
            "expanded_total": reopened.get_formatted_cell_value(0, 1, 5)?,
            "hidden_column": hidden_column,
            "limitations": limitations,
            "nested_depth": level
        })
    );
    Ok(())
}

fn replay_outline_visibility() -> book::Result<()> {
    use book::{OutlineAction as Action, OutlineAxis as Axis};
    let mut sheet = book::blank();
    sheet.edit_rows_hidden(0, 5, 5, true)?;
    sheet.edit_columns_hidden(0, 3, 3, true)?;
    sheet.edit_outline(0, Axis::Rows, Action::Group(2, 6))?;
    sheet.edit_outline(0, Axis::Rows, Action::Group(4, 6))?;
    sheet.edit_outline(0, Axis::Rows, Action::ShowLevel(2))?;
    sheet.edit_outline(0, Axis::Columns, Action::Group(2, 4))?;
    sheet.edit_outline(0, Axis::Columns, Action::ShowLevel(1))?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("outline-visibility.xlsx");
    book::save(&sheet, &path)?;
    let (mut reopened, limitations) = book::open(&path)?;
    let visible_rows = |book: &book::Book| -> book::Result<Vec<i32>> {
        (1..=7)
            .map(|row| {
                book.is_row_hidden(0, row)
                    .map(|hidden| (!hidden).then_some(row))
            })
            .collect::<book::Result<Vec<_>>>()
            .map(|rows| rows.into_iter().flatten().collect())
    };
    let collapsed_rows = visible_rows(&reopened)?;
    reopened.edit_outline(0, Axis::Rows, Action::ShowLevel(3))?;
    reopened.edit_outline(0, Axis::Columns, Action::ShowLevel(2))?;
    println!(
        "{}",
        json!({
            "collapsed_visible_rows": collapsed_rows,
            "expanded_visible_rows": visible_rows(&reopened)?,
            "manual_column_hidden": reopened.is_column_hidden(0, 3)?,
            "outline_column_visible": !reopened.is_column_hidden(0, 2)?,
            "limitations": limitations,
        })
    );
    Ok(())
}

fn replay_sort_outline() -> book::Result<()> {
    use book::{GridRange, OutlineAction as Action, OutlineAxis as Axis, SortDirection, SortKey};
    let mut sheet = book::blank();
    sheet.paste_text(
        0,
        (1, 1),
        "Grupo\tValor\nZ1\t1\nZ2\t2\nZ\t100\nA1\t4\nA\t10",
    )?;
    sheet.edit_outline(0, Axis::Rows, Action::Group(2, 3))?;
    sheet.edit_outline(0, Axis::Rows, Action::Group(5, 5))?;
    let group = sheet.workbook.worksheets[0].outline.rows.groups()[0];
    sheet.edit_outline(0, Axis::Rows, Action::Toggle(group))?;
    let area = GridRange::between((1, 1), (6, 2));
    let mut target = sheet.sort_target(0, area, (1, 1))?;
    target.has_header = true;
    let mut edit = sheet.plan_sort_levels(
        target,
        &[SortKey {
            column: 2,
            direction: SortDirection::Ascending,
        }
        .into()],
    )?;
    let labels = |book: &book::Book| {
        (2..=6)
            .map(|row| book.get_formatted_cell_value(0, row, 1))
            .collect::<book::Result<Vec<_>>>()
    };
    edit.swap(&mut sheet)?;
    edit.swap(&mut sheet)?;
    let undone = labels(&sheet)?;
    edit.swap(&mut sheet)?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("classificar-grupos.xlsx");
    book::save(&sheet, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    println!(
        "{}",
        json!({
            "hidden": reopened.workbook.worksheets[0].outline.rows.hidden_spans(),
            "limitations": limitations,
            "sorted": labels(&reopened)?,
            "undone": undone,
        })
    );
    Ok(())
}

fn measure_outline_sort() -> book::Result<()> {
    use book::SortDirection;
    use ironcalc::base::outline::{AxisOutline, OutlineGroup};
    const GROUPS: i32 = 1_000;
    const ROWS_PER_GROUP: i32 = 400;
    const ROWS: i32 = GROUPS * ROWS_PER_GROUP;
    let mut sheet = book::blank();
    let mut outline = Vec::new();
    for index in 0..GROUPS {
        let first = index * ROWS_PER_GROUP + 2;
        let summary = first + ROWS_PER_GROUP - 1;
        let id = GROUPS - index;
        outline.push(OutlineGroup {
            first,
            last: summary - 1,
            depth: 1,
            collapsed: id % 2 == 0,
        });
        for row in first..=summary {
            sheet.update_cell_with_number(0, row, 1, f64::from(id))?;
            sheet.update_cell_with_number(0, row, 2, f64::from(row - first + 1))?;
        }
    }
    sheet.workbook.worksheets[0].outline.rows = AxisOutline::from_groups(outline);
    let area = GridRange::between((1, 1), (ROWS + 1, 2));
    let mut target = sheet.sort_target(0, area, (1, 1))?;
    target.has_header = true;
    let start = Instant::now();
    let mut edit = sheet.plan_sort_levels(
        target,
        &[SortKey {
            column: 1,
            direction: SortDirection::Ascending,
        }
        .into()],
    )?;
    edit.swap(&mut sheet)?;
    let sort_ms = start.elapsed().as_millis();
    for (index, group) in sheet.workbook.worksheets[0]
        .outline
        .rows
        .groups()
        .iter()
        .enumerate()
    {
        let id = index as i32 + 1;
        let first = (id - 1) * ROWS_PER_GROUP + 2;
        let summary = first + ROWS_PER_GROUP - 1;
        if (group.first, group.last, group.collapsed) != (first, summary - 1, id % 2 == 0) {
            return Err(format!("Estrutura do grupo {id} fora da ordem esperada."));
        }
        for row in first..=summary {
            if sheet.get_cell_value_by_index(0, row, 1)? != CellValue::Number(f64::from(id))
                || sheet.get_cell_value_by_index(0, row, 2)?
                    != CellValue::Number(f64::from(row - first + 1))
            {
                return Err(format!("A linha {row} perdeu sua posição no grupo {id}."));
            }
        }
    }
    println!(
        "{}",
        json!({
            "groups": sheet.workbook.worksheets[0].outline.rows.groups().len(),
            "rows": edit.row_count(),
            "sort_ms": sort_ms,
        })
    );
    Ok(())
}

fn replay_horizontal_sort() -> book::Result<()> {
    use book::{SortDirection, SortLevel, SortOrder, SortOrientation};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Mês\t3\t99\t1\t2\nTotal\t30\t999\t10\t20")?;
    sheet.edit_columns_hidden(0, 3, 3, true)?;
    let area = GridRange::between((1, 2), (2, 5));
    let mut target = sheet.sort_target(0, area, (1, 2))?;
    target.orientation = SortOrientation::Columns;
    let mut edit = sheet.plan_sort_levels(
        target,
        &[SortLevel {
            column: 1,
            order: SortOrder::Value(SortDirection::Ascending),
        }],
    )?;
    let values = |book: &book::Book| {
        (1..=5)
            .map(|col| book.get_formatted_cell_value(0, 2, col))
            .collect::<book::Result<Vec<_>>>()
    };
    edit.swap(&mut sheet)?;
    edit.swap(&mut sheet)?;
    let undone = values(&sheet)?;
    edit.swap(&mut sheet)?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("horizontal.xlsx");
    book::save(&sheet, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    let mut target = reopened.sort_target(0, area, (1, 2))?;
    let _ = reopened.saved_sort_levels(&mut target);
    println!(
        "{}",
        json!({
            "hidden_column": reopened.is_column_hidden(0, 3)?,
            "horizontal": target.orientation == SortOrientation::Columns,
            "limitations": limitations,
            "sorted": values(&reopened)?,
            "undone": undone,
        })
    );
    Ok(())
}

fn replay_subtotal() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")?;
    let area = GridRange::between((1, 1), (4, 2));
    let mut edit = sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area,
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Average,
            summary_below: true,
            page_break_between_groups: false,
        },
    )?;
    edit.swap(&mut sheet)?;
    let undone = sheet.get_formatted_cell_value(0, 4, 2)?;
    edit.swap(&mut sheet)?;
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temp.path().join("subtotal.xlsx");
    book::save(&sheet, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    println!(
        "{}",
        json!({
            "average_a": reopened.get_formatted_cell_value(0, 4, 2)?,
            "average_b": reopened.get_formatted_cell_value(0, 6, 2)?,
            "average_all": reopened.get_formatted_cell_value(0, 7, 2)?,
            "limitations": limitations,
            "outline_depth": reopened.workbook.worksheets[0].outline.rows.max_depth(),
            "undone": undone,
        })
    );
    Ok(())
}

fn measure_subtotal() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    const ROWS: i32 = 400_000;
    const PER_GROUP: i32 = 400;
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor")?;
    for index in 0..ROWS {
        sheet.update_cell_with_number(0, index + 2, 1, f64::from(index / PER_GROUP + 1))?;
        sheet.update_cell_with_number(0, index + 2, 2, 1.)?;
    }
    let start = Instant::now();
    let edit = sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (ROWS + 1, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: true,
        },
    )?;
    let write_ms = start.elapsed().as_millis();
    let group_page_breaks = sheet.page_breaks(0).0.len();
    if edit.subtotal_count() != (ROWS / PER_GROUP) as usize
        || group_page_breaks != (ROWS / PER_GROUP - 1) as usize
        || sheet.get_cell_value_by_index(0, 2 + PER_GROUP, 2)?
            != CellValue::Number(f64::from(PER_GROUP))
        || sheet.get_cell_value_by_index(0, ROWS + 2 + ROWS / PER_GROUP, 2)?
            != CellValue::Number(f64::from(ROWS))
    {
        return Err("Os subtotais da lista grande não conferem.".into());
    }
    sheet.add_sheet("Resumo")?;
    let total_row = ROWS + 2 + ROWS / PER_GROUP;
    let reference = format!("=Planilha1!$B${total_row}");
    sheet.update_cell_with_formula(1, 1, 1, reference.clone())?;
    let active = (2, 1);
    let mut options = sheet
        .existing_subtotals(0, active)?
        .ok_or("Subtotais não encontrados.")?;
    options.function = SubtotalFunction::Average;
    let start = Instant::now();
    let replacement = sheet.replace_subtotals(0, active, options)?;
    let replace_ms = start.elapsed().as_millis();
    if replacement.subtotal_count() != edit.subtotal_count()
        || sheet.get_cell_value_by_index(0, 2 + PER_GROUP, 2)? != CellValue::Number(1.)
        || sheet.get_cell_value_by_index(0, total_row, 2)? != CellValue::Number(1.)
        || sheet.get_cell_value_by_index(1, 1, 1)? != CellValue::Number(1.)
        || sheet.get_cell_formula(1, 1, 1)?.as_deref() != Some(reference.as_str())
    {
        return Err("A substituição dos subtotais da lista grande não conferiu.".into());
    }
    let mut options = sheet
        .existing_subtotals(0, active)?
        .ok_or("Subtotais não encontrados.")?;
    options.summary_below = false;
    let start = Instant::now();
    let moved = sheet.replace_subtotals(0, active, options)?;
    let move_ms = start.elapsed().as_millis();
    if moved.subtotal_count() != replacement.subtotal_count()
        || sheet.page_breaks(0).0.len() != group_page_breaks
        || sheet.get_cell_value_by_index(0, 2, 2)? != CellValue::Number(1.)
        || sheet.get_cell_value_by_index(1, 1, 1)? != CellValue::Number(1.)
        || sheet.get_cell_formula(1, 1, 1)?.as_deref() != Some("=Planilha1!$B$2")
    {
        return Err("O deslocamento dos subtotais da lista grande não conferiu.".into());
    }
    let start = Instant::now();
    let (_, removed) = sheet.remove_subtotals(0, (2, 1))?;
    let remove_ms = start.elapsed().as_millis();
    if removed != (ROWS / PER_GROUP + 1) as usize
        || sheet.get_cell_value_by_index(0, ROWS + 1, 2)? != CellValue::Number(1.)
        || sheet.get_cell_value_by_index(0, ROWS + 2, 2)? != CellValue::None
        || sheet.workbook.worksheets[0].outline.rows.max_depth() != 0
        || !sheet.page_breaks(0).0.is_empty()
    {
        return Err("A remoção dos subtotais da lista grande não conferiu.".into());
    }
    println!(
        "{}",
        json!({ "detail_rows": ROWS, "subtotals": edit.subtotal_count(), "write_ms": write_ms,
            "replaced": replacement.subtotal_count(), "replace_ms": replace_ms, "reference_preserved": true,
            "removed": removed, "remove_ms": remove_ms,
            "moved": moved.subtotal_count(), "move_ms": move_ms, "moved_reference_preserved": true,
            "group_page_breaks": group_page_breaks })
    );
    Ok(())
}

fn replay_subtotal_removal() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")?;
    sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (4, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: false,
        },
    )?;
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temp.path().join("subtotais.xlsx");
    book::save(&sheet, &path)?;
    let (mut reopened, limitations) = book::open(&path)?;
    let (mut edit, removed) = reopened.remove_subtotals(0, (1, 1))?;
    let data = reopened.get_formatted_cell_value(0, 4, 2)?;
    let outline = reopened.workbook.worksheets[0].outline.rows.max_depth();
    edit.swap(&mut reopened)?;
    let undone_total = reopened.get_formatted_cell_value(0, 7, 2)?;
    edit.swap(&mut reopened)?;
    println!(
        "{}",
        json!({
            "data": data,
            "limitations": limitations,
            "outline": outline,
            "redone": reopened.get_formatted_cell_value(0, 4, 2)?,
            "removed": removed,
            "undone_total": undone_total,
        })
    );
    Ok(())
}

fn replay_subtotal_replacement() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")?;
    sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (4, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: false,
        },
    )?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("subtotal.xlsx");
    book::save(&sheet, &path)?;
    let (mut sheet, limits) = book::open(&path)?;
    let active = (4, 2);
    let mut options = sheet
        .existing_subtotals(0, active)?
        .ok_or("Subtotais não encontrados.")?;
    let existing = options.function.label();
    options.function = SubtotalFunction::Average;
    options.summary_below = false;
    let mut edit = sheet.replace_subtotals(0, active, options)?;
    let average = sheet.get_formatted_cell_value(0, 2, 2)?;
    edit.swap(&mut sheet)?;
    let undo = sheet.get_formatted_cell_value(0, 7, 2)?;
    edit.swap(&mut sheet)?;
    book::save(&sheet, &path)?;
    let (reopened, reopened_limits) = book::open(&path)?;
    if !limits.is_empty() || !reopened_limits.is_empty() {
        return Err("O XLSX de subtotais tem limitações inesperadas.".into());
    }
    println!(
        "{}",
        json!({
            "average": average,
            "existing": existing,
            "restored_sum": undo,
            "reopened_average": reopened.get_formatted_cell_value(0, 2, 2)?,
        })
    );
    Ok(())
}

fn replay_subtotal_references() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")?;
    sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (4, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: false,
        },
    )?;
    sheet.add_sheet("Resumo")?;
    sheet.update_cell_with_formula(1, 1, 1, "=Planilha1!$B$7".into())?;
    sheet.evaluate();
    let active = (2, 1);
    let mut options = sheet
        .existing_subtotals(0, active)?
        .ok_or("Subtotais não encontrados.")?;
    options.function = SubtotalFunction::Average;
    let mut edit = sheet.replace_subtotals(0, active, options)?;
    let updated = sheet.get_formatted_cell_value(1, 1, 1)?;
    edit.swap(&mut sheet)?;
    let undo = sheet.get_formatted_cell_value(1, 1, 1)?;
    edit.swap(&mut sheet)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("referencias.xlsx");
    book::save(&sheet, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    println!(
        "{}",
        json!({
            "formula": reopened.get_cell_formula(1, 1, 1)?,
            "limitations": limitations,
            "reopened": reopened.get_formatted_cell_value(1, 1, 1)?,
            "updated": updated,
            "undo": undo,
        })
    );
    Ok(())
}

fn replay_subtotal_move() -> book::Result<()> {
    use book::{SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90")?;
    sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (4, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: false,
        },
    )?;
    sheet.add_sheet("Resumo")?;
    sheet.update_cell_with_formula(1, 1, 1, "=Planilha1!$B$7".into())?;
    sheet.evaluate();
    let active = (4, 2);
    let mut options = sheet
        .existing_subtotals(0, active)?
        .ok_or("Subtotais não encontrados.")?;
    options.summary_below = false;
    options.function = SubtotalFunction::Average;
    let mut edit = sheet.replace_subtotals(0, active, options)?;
    edit.swap(&mut sheet)?;
    let undo = sheet.get_cell_formula(1, 1, 1)?;
    edit.swap(&mut sheet)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("mudanca.xlsx");
    book::save(&sheet, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    println!(
        "{}",
        json!({
            "formula": reopened.get_cell_formula(1, 1, 1)?,
            "limitations": limitations,
            "result": reopened.get_formatted_cell_value(1, 1, 1)?,
            "restored_formula": undo,
        })
    );
    Ok(())
}

fn replay_page_breaks() -> book::Result<()> {
    use book::PageBreakAction;
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Item\tValor\nA\t10\nB\t20\nC\t30")?;
    let selection = GridRange::between((4, 3), (4, 3));
    sheet.edit_page_breaks(0, selection, PageBreakAction::Insert)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("quebras.xlsx");
    book::save(&sheet, &path)?;
    let (mut sheet, limitations) = book::open(&path)?;
    let (rows, columns) = sheet.page_breaks(0);
    let row = rows.first().map(|entry| entry.before);
    let column = columns.first().map(|entry| entry.before);
    let mut edit = sheet
        .edit_page_breaks(0, selection, PageBreakAction::Remove)?
        .ok_or("Quebras não encontradas.")?;
    let removed = sheet.page_breaks(0) == (&[], &[]);
    edit.swap(&mut sheet)?;
    let restored = sheet.page_breaks(0).0.first().map(|entry| entry.before);
    println!(
        "{}",
        json!({
            "column": column,
            "data": sheet.get_formatted_cell_value(0, 4, 2)?,
            "limitations": limitations,
            "removed": removed,
            "restored_row": restored,
            "row": row,
        })
    );
    Ok(())
}

fn replay_page_settings() -> book::Result<()> {
    use book::{PageMargins, PageOrientation, PagePaper, PageSettings};
    let mut book = book::blank();
    let requested = PageSettings {
        orientation: PageOrientation::Landscape,
        paper: PagePaper::Standard(9),
        margins: PageMargins {
            left: 0.5,
            ..PageMargins::default()
        },
        center_horizontally: true,
        print_grid_lines: true,
        ..PageSettings::default()
    };
    let mut edit = book
        .edit_page_settings(0, requested)?
        .ok_or("Configuração não aplicada.")?;
    edit.swap(&mut book)?;
    let undone = book.page_settings(0) == PageSettings::default();
    edit.swap(&mut book)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("configurar-pagina.xlsx");
    book::save(&book, &path)?;
    let (opened, limitations) = book::open(&path)?;
    let settings = opened.page_settings(0);
    println!(
        "{}",
        json!({
            "area_automatica": opened.print_area_reference(0).is_none(),
            "centralizado": settings.center_horizontally,
            "grade_impressa": settings.print_grid_lines,
            "limitations": limitations,
            "margem_esquerda": settings.margins.left,
            "paisagem": settings.orientation == PageOrientation::Landscape,
            "papel_a4": settings.paper == PagePaper::Standard(9),
            "roundtrip": settings == requested,
            "undone": undone,
        })
    );
    Ok(())
}

fn replay_print_output_options() -> book::Result<()> {
    use book::{PageSettings, PrintCellErrors, PrintPageOrder};
    let mut book = book::blank();
    book.set_user_input(0, 1, 1, "=1/0".into())?;
    let custom = PageSettings {
        first_page_number: Some(7),
        page_order: PrintPageOrder::OverThenDown,
        cell_errors: PrintCellErrors::Dash,
        black_and_white: true,
        draft: true,
        ..PageSettings::default()
    };
    book.edit_page_settings(0, custom)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("opcoes-de-impressao.xlsx");
    book::save(&book, &path)?;
    let (mut opened, limitations) = book::open(&path)?;
    let original = opened.page_settings(0);
    let automatic = PageSettings {
        first_page_number: None,
        ..original
    };
    let mut reset = opened
        .edit_page_settings(0, automatic)?
        .ok_or("Numeração não atualizada.")?;
    let reset_to_auto = opened.page_settings(0) == automatic;
    reset.swap(&mut opened)?;
    println!(
        "{}",
        json!({
            "first_page": original.first_page_number,
            "limitations": limitations,
            "reset_to_auto": reset_to_auto,
            "restored": opened.page_settings(0) == custom,
            "roundtrip": original == custom,
            "sheet_error": opened.get_formatted_cell_value(0, 1, 1)?,
        })
    );
    Ok(())
}

fn replay_row_autofit() -> book::Result<()> {
    use book::{Dimension, TextOrientation};
    use eframe::egui;
    let mut model = book::blank();
    model.set_user_input(0, 1, 1, "Cabeçalho vertical".into())?;
    model.set_user_input(0, 3, 1, "Oculto".into())?;
    model.set_user_input(0, 4, 1, "Fora da seleção".into())?;
    model.format_grid(
        0,
        GridRange::between((1, 1), (1, 1)),
        &FormatPatch {
            orientation: Some(TextOrientation::Degrees(90)),
            ..Default::default()
        },
    )?;
    for row in 2..=4 {
        model.resize_dimension(0, Dimension::Row(row), 85.)?;
    }
    model.workbook.worksheet_mut(0)?.set_row_hidden(3, true)?;
    let row_height = |model: &book::Book, number| {
        model.workbook.worksheets[0]
            .rows
            .iter()
            .find(|row| row.r == number)
            .map(|row| row.height)
    };

    let context = egui::Context::default();
    rustcel::grid_style::configure_fonts(&context);
    let mut fonts = None;
    let _ = context.run(egui::RawInput::default(), |context| {
        fonts = Some(context.fonts(|current| current.definitions().clone()));
    });
    let (mut edit, changed) =
        rustcel::grid_style::autofit_rows(&mut model, 0, 1..=3, None, fonts.unwrap())?
            .ok_or("Nenhuma linha ajustada.")?;
    let fitted = [1, 2, 3, 4].map(|row| row_height(&model, row));
    let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temporary.path().join("autoajuste.xlsx");
    book::save(&model, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    let persisted = [1, 2, 3, 4].map(|row| row_height(&reopened, row)) == fitted;
    edit.swap(&mut model)?;
    let undone = row_height(&model, 1).is_none() && row_height(&model, 2) == Some(63.75);
    edit.swap(&mut model)?;
    println!(
        "{}",
        json!({
            "adjusted": changed,
            "hidden_preserved": fitted[2] == Some(63.75) && reopened.workbook.worksheet(0)?.is_row_hidden(3)?,
            "limitations": limitations,
            "outside_preserved": fitted[3] == Some(63.75),
            "persisted": persisted,
            "reset_blank": fitted[1] == Some(16.5),
            "rotated_grew": fitted[0].is_some_and(|height| height > 42.),
            "undo_redo": undone && [1, 2, 3, 4].map(|row| row_height(&model, row)) == fitted,
        })
    );
    Ok(())
}

fn replay_text_orientation(pdf: Option<&String>) -> book::Result<()> {
    use book::{
        Dimension,
        TextOrientation::{Degrees, Stacked},
    };
    use ironcalc::base::types::HorizontalAlignment;
    let mut model = book::blank();
    model.resize_dimension(0, Dimension::Column(1), 148.)?;
    let orientations = [
        Degrees(45),
        Degrees(-45),
        Degrees(90),
        Degrees(-90),
        Stacked,
        Degrees(-37),
        Degrees(0),
    ];
    for (index, orientation) in orientations.into_iter().enumerate() {
        let row = index as i32 + 1;
        let content = [
            "Subida",
            "Descida",
            "Acima",
            "Abaixo",
            "ABC",
            "Inclinação",
            "=20+22",
        ][index];
        model.set_user_input(0, row, 1, content.into())?;
        model.resize_dimension(0, Dimension::Row(row), 130.)?;
        model.format_grid(
            0,
            GridRange::between((row, 1), (row, 1)),
            &FormatPatch {
                orientation: Some(orientation),
                alignment: Some(HorizontalAlignment::Center),
                bold: Some(true),
                ..Default::default()
            },
        )?;
    }
    model.evaluate();
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temp.path().join("orientacao.xlsx");
    book::save(&model, &path)?;
    let (reopened, limitations) = book::open(&path)?;
    let mut codes = Vec::new();
    let mut retained = true;
    for row in 1..=7 {
        let style = reopened.get_style_for_cell(0, row, 1)?;
        retained &= style.font.b;
        let alignment = style.alignment.ok_or("Alinhamento ausente.")?;
        retained &= alignment.horizontal == HorizontalAlignment::Center;
        codes.push(alignment.text_rotation);
    }
    if let Some(pdf) = pdf {
        rustcel::pdf_export::export(
            &reopened,
            &reopened.print_preview(0)?,
            rustcel::pdf_export::PdfOptions {
                pages: 1..=1,
                workbook_name: "Orientação.xlsx",
                workbook_path: None,
            },
            Path::new(pdf),
            None,
            |_| {},
        )?;
    }
    println!(
        "{}",
        json!({
            "codes": codes,
            "formula": reopened.get_formatted_cell_value(0, 7, 1)?,
            "limitations": limitations,
            "retained": retained,
        })
    );
    Ok(())
}

fn replay_page_break_view(destination: Option<&String>) -> book::Result<()> {
    use book::{GridPageEdge, GridRange, PageBreakAction};
    let mut model = book::blank();
    model.set_user_input(0, 1, 1, "Referência".into())?;
    model.set_user_input(0, 120, 8, "Fim".into())?;
    model.add_sheet("Resumo")?;
    let area = GridRange::between((1, 1), (120, 8));
    model.edit_print_area(0, Some(area))?;
    model.edit_page_breaks(
        0,
        GridRange::between((12, 4), (12, 4)),
        PageBreakAction::Insert,
    )?;
    model.set_sheet_page_break_preview(0, true)?;

    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let default_path = temp.path().join("visualizacao.xlsx");
    let path = destination.map_or(default_path.as_path(), Path::new);
    book::save(&model, path)?;
    let (mut reopened, limitations) = book::open(path)?;
    if !limitations.is_empty() {
        return Err(format!("Limitações ao reabrir a planilha: {limitations:?}"));
    }
    let preview = reopened.print_preview(0)?;
    let rows: Vec<_> = (1..=120).collect();
    let columns: Vec<_> = (1..=8).collect();
    let pages = preview.grid_pages(&rows, &columns);
    let enabled = reopened.sheet_in_page_break_preview(0);
    let other_sheet_normal = !reopened.sheet_in_page_break_preview(1);
    reopened.set_sheet_page_break_preview(0, false)?;
    println!(
        "{}",
        json!({
            "automatic_row": pages.iter().any(|page| page.top == GridPageEdge::Automatic),
            "manual_column": pages.iter().any(|page| page.left == GridPageEdge::Manual { before: 4 }),
            "manual_row": pages.iter().any(|page| page.top == GridPageEdge::Manual { before: 12 }),
            "normal_view": !reopened.sheet_in_page_break_preview(0),
            "other_sheet_normal": other_sheet_normal,
            "page_break_view": enabled,
        }),
    );
    Ok(())
}

fn replay_print_preview(path: Option<&String>) -> book::Result<()> {
    use book::{PageBreakAction, PagePaper, PageSettings, PrintCellErrors};

    let report = |book: &book::Book| -> book::Result<()> {
        let preview = book.print_preview(0)?;
        let count = preview.page_count();
        let pages: Vec<_> = (0..count.min(12))
            .filter_map(|index| preview.page(index))
            .map(|page| {
                json!({
                    "columns": page.columns.iter().map(|line| line.index).collect::<Vec<_>>(),
                    "first_row": page.body.top,
                    "last_row": page.body.bottom,
                    "number": page.number,
                    "rows_printed": page.rows.len(),
                })
            })
            .collect();
        println!(
            "{}",
            json!({
                "error_display": book.print_cell_text(0, 5, 1, preview.settings.cell_errors),
                "page_count": count,
                "pages": pages,
                "scale": preview.scale,
            })
        );
        Ok(())
    };
    if let Some(path) = path {
        let (opened, _) = book::open(Path::new(path))?;
        return report(&opened);
    }

    let mut book = book::blank();
    book.set_user_input(0, 1, 1, "Relatório".into())?;
    book.set_user_input(0, 5, 1, "=1/0".into())?;
    book.set_user_input(0, 8, 4, "Última página".into())?;
    book.evaluate();
    book.edit_print_configuration(
        0,
        PageSettings {
            paper: PagePaper::Standard(9),
            first_page_number: Some(3),
            cell_errors: PrintCellErrors::Dash,
            ..PageSettings::default()
        },
        None,
    )?;
    book.edit_print_area(0, Some(GridRange::between((1, 1), (8, 4))))?;
    book.edit_print_titles(0, "$1:$2", "$A:$A")?;
    book.edit_rows_hidden(0, 4, 4, true)?;
    book.edit_columns_hidden(0, 3, 3, true)?;
    book.edit_page_breaks(
        0,
        GridRange::between((6, 1), (6, 1)),
        PageBreakAction::Insert,
    )?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("previa.xlsx");
    book::save(&book, &path)?;
    let (opened, limitations) = book::open(&path)?;
    if !limitations.is_empty() {
        return Err("A pasta de teste abriu com limitações inesperadas.".into());
    }
    report(&opened)
}

fn replay_native_print(args: &[String]) -> book::Result<()> {
    use book::{PageOrientation, PagePaper, PageSettings, PrintScope};
    use rustcel::native_print::{PrintMedia, page_interval, place_page};

    let mut book = book::blank();
    book.add_sheet("Fevereiro")?;
    book.set_user_input(0, 1, 1, "Janeiro em retrato".into())?;
    book.set_user_input(1, 1, 1, "Fevereiro em paisagem".into())?;
    book.set_user_input(1, 3, 1, "Resultado".into())?;
    book.set_user_input(1, 3, 3, "=6*7".into())?;
    book.evaluate();
    for sheet in [0, 1] {
        book.edit_print_area(sheet, Some(GridRange::between((1, 1), (5, 4))))?;
    }
    book.edit_page_settings(
        0,
        PageSettings {
            paper: PagePaper::Standard(9),
            ..Default::default()
        },
    )?;
    book.edit_page_settings(
        1,
        PageSettings {
            paper: PagePaper::Standard(9),
            orientation: PageOrientation::Landscape,
            ..Default::default()
        },
    )?;
    let document = book.print_document(PrintScope::Workbook, false)?;
    if let [flag, path] = args
        && flag == "--fixture"
    {
        return book::save(&book, Path::new(path));
    }
    #[cfg(windows)]
    if let [flag, path, pages @ ..] = args
        && flag == "--virtual-pdf"
    {
        use rustcel::native_print::{printer_for_test, submit};
        let parse = |number: &str| number.parse::<usize>().map_err(|error| error.to_string());
        let (first, last) = match pages {
            [] => (1, document.page_count()),
            [first, last] => (parse(first)?, parse(last)?),
            _ => return Err("Informe a primeira e a última página.".into()),
        };
        let path = Path::new(path);
        if path.exists()
            || !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            return Err("Escolha um novo arquivo PDF com caminho absoluto.".into());
        }
        let printer = printer_for_test(document.page_count(), first, last)?;
        let report = submit(
            &book,
            &document,
            "RUSTCEL impressão sintética",
            None,
            printer,
            Some(path),
            |_| {},
        )?;
        println!(
            "{}",
            json!({"pages":report.pages,"printer":report.printer,"job":report.job_id})
        );
        return Ok(());
    }
    if !args.is_empty() {
        return Err(
            "Use native-print [--fixture <arquivo XLSX> | --virtual-pdf <arquivo PDF> [primeira última]].".into(),
        );
    }

    let range = page_interval(document.page_count(), 2, 2)?;
    let pages = range
        .map(|index| -> book::Result<_> {
            let page = document.page(index).ok_or("Página de teste ausente.")?;
            let media = PrintMedia::of(page)?;
            let pdf = place_page(page.preview.paper_size, [7016, 4961], [600, 600], [34, 22])?;
            Ok(json!({
                "landscape": media.landscape, "paper": media.paper_code, "page": page.number,
                "origin": pdf.origin, "raster": pdf.raster,
            }))
        })
        .collect::<book::Result<Vec<_>>>()?;
    println!(
        "{}",
        json!({
            "invalid_interval": page_interval(document.page_count(), 3, 4).is_err(),
            "pages": pages,
            "preview_count": document.page_count(),
        })
    );
    Ok(())
}

fn replay_print_scopes(args: &[String]) -> book::Result<()> {
    use book::{
        PageBreakAction, PageOrientation, PagePaper, PageSettings, PrintDocument, PrintScope,
    };
    use ironcalc::base::types::SheetState;
    use rustcel::pdf_export::{PdfOptions, export_document};

    let summarize = |document: &PrintDocument| {
        (0..document.page_count().min(12))
            .filter_map(|index| document.page(index))
            .map(|page| {
                json!({
                    "landscape": page.preview.paper_size[0] > page.preview.paper_size[1],
                    "number": page.number,
                    "sheet": page.preview.sheet(),
                    "total": page.total,
                })
            })
            .collect::<Vec<_>>()
    };
    let write = |book: &book::Book, doc: &PrintDocument, input: Option<&Path>, path: &Path| {
        let name = input
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .unwrap_or("Escopos.xlsx");
        export_document(
            book,
            doc,
            PdfOptions {
                pages: 1..=doc.page_count(),
                workbook_name: name,
                workbook_path: input,
            },
            path,
            None,
            |_| {},
        )
    };

    if let [input, output, scope, rest @ ..] = args {
        let input = Path::new(input);
        let (book, _) = book::open(input)?;
        let selection = rest
            .iter()
            .filter(|arg| *arg != "--ignore-area")
            .map(|range| {
                let mut coordinates = range.split(',').map(|value| value.parse::<i32>());
                match (
                    coordinates.next(),
                    coordinates.next(),
                    coordinates.next(),
                    coordinates.next(),
                    coordinates.next(),
                ) {
                    (Some(Ok(top)), Some(Ok(left)), Some(Ok(bottom)), Some(Ok(right)), None) => {
                        Ok(GridRange {
                            top,
                            bottom,
                            left,
                            right,
                        })
                    }
                    _ => Err(
                        "Use coordenadas início-linha,início-coluna,fim-linha,fim-coluna."
                            .to_owned(),
                    ),
                }
            })
            .collect::<book::Result<Vec<_>>>()?;
        let scope = match scope.as_str() {
            "workbook" => PrintScope::Workbook,
            "selection" => PrintScope::Selection {
                sheet: 0,
                areas: &selection,
            },
            "sheet" => PrintScope::ActiveSheet(0),
            _ => return Err("Escopo inválido.".into()),
        };
        let doc = book.print_document(scope, rest.iter().any(|arg| arg == "--ignore-area"))?;
        let pages = write(&book, &doc, Some(input), Path::new(output))?;
        println!("{}", json!({ "exported": pages, "pages": summarize(&doc) }));
        return Ok(());
    }
    if !args.is_empty() {
        return Err("Use print-scopes <xlsx> <pdf> <workbook|selection|sheet> [intervalos] [--ignore-area].".into());
    }
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut book = book::blank();
    book.add_sheet("Fevereiro")?;
    book.add_sheet("Oculta")?;
    book.add_sheet("Sem dados")?;
    book.workbook.worksheets[2].state = SheetState::Hidden;
    book.paste_text(0, (1, 1), "Título\nPrimeira parte\nSegunda parte")?;
    book.set_user_input(0, 5, 3, "Escolha".into())?;
    book.set_user_input(1, 1, 1, "Fevereiro".into())?;
    book.set_user_input(2, 1, 1, "Dados ocultos".into())?;
    book.edit_print_area(0, Some(GridRange::between((1, 1), (3, 1))))?;
    book.edit_print_titles(0, "$1:$1", "$A:$A")?;
    book.edit_page_breaks(
        0,
        GridRange::between((3, 1), (3, 1)),
        PageBreakAction::Insert,
    )?;
    book.edit_page_settings(
        0,
        PageSettings {
            first_page_number: Some(7),
            ..Default::default()
        },
    )?;
    book.edit_page_settings(
        1,
        PageSettings {
            paper: PagePaper::Standard(9),
            orientation: PageOrientation::Landscape,
            ..Default::default()
        },
    )?;
    let doc = book.print_document(PrintScope::Workbook, false)?;
    let picked = [GridRange::between((5, 3), (5, 3))];
    let selection = book.print_document(
        PrintScope::Selection {
            sheet: 0,
            areas: &picked,
        },
        false,
    )?;
    let page = selection.page(0).ok_or("A seleção não foi paginada.")?;
    let bounds = page
        .preview
        .page(page.index)
        .ok_or("Página da seleção ausente.")?
        .body;
    let output = temp.path().join("Pasta.pdf");
    let count = write(&book, &doc, None, &output)?;
    let bytes = std::fs::read(&output).map_err(|error| error.to_string())?;
    println!(
        "{}",
        json!({
            "exported": count,
            "pages": summarize(&doc),
            "pdf": bytes.starts_with(b"%PDF-"),
            "saved_area": book.print_area_reference(0),
            "selection_exact": bounds == picked[0],
            "selection_pages": selection.page_count(),
        })
    );
    Ok(())
}

fn replay_pdf_export(args: &[String]) -> book::Result<()> {
    use book::{HeaderFooterSettings, PageBreakAction, PagePaper, PageSettings};
    use rustcel::pdf_export::{PdfOptions, export};
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let (book, input, output, first, last) = if let [input, output, first, last] = args {
        let input = Path::new(input);
        let (book, _) = book::open(input)?;
        let parse = |value: &str| value.parse::<usize>().map_err(|error| error.to_string());
        (
            book,
            Some(input),
            Path::new(output).to_owned(),
            parse(first)?,
            parse(last)?,
        )
    } else if args.is_empty() {
        let mut book = book::blank();
        book.paste_text(
            0,
            (1, 1),
            "Relatório\tValor\nOculta\t200\nSão Paulo\t=5*3\nParaná\t50",
        )?;
        book.edit_rows_hidden(0, 2, 2, true)?;
        book.edit_print_titles(0, "$1:$1", "")?;
        book.edit_page_breaks(
            0,
            GridRange::between((4, 1), (4, 1)),
            PageBreakAction::Insert,
        )?;
        let mut header = HeaderFooterSettings::default();
        header.regular.footer.center = "Página &P de &N".into();
        book.edit_print_configuration(
            0,
            PageSettings {
                paper: PagePaper::Standard(9),
                print_grid_lines: true,
                first_page_number: Some(3),
                ..Default::default()
            },
            Some(&header),
        )?;
        (book, None, temp.path().join("Exportação.pdf"), 2, 2)
    } else {
        return Err("Use pdf-export <xlsx> <pdf> <primeira> <última>.".into());
    };
    let mut progress = Vec::new();
    let preview = book.print_preview(0)?;
    let name = input
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("Planilha.xlsx");
    let saved = export(
        &book,
        &preview,
        PdfOptions {
            pages: first..=last,
            workbook_name: name,
            workbook_path: input,
        },
        &output,
        None,
        |value| progress.push(value),
    )?;
    let bytes = std::fs::read(output).map_err(|error| error.to_string())?;
    println!(
        "{}",
        json!({
            "exported_pages": saved,
            "pdf": bytes.starts_with(b"%PDF-"),
            "pdf_text_map": bytes.windows(10).any(|bytes| bytes == b"/ToUnicode"),
            "preview_pages": preview.page_count(),
            "progress_complete": progress.first() == Some(&0) && progress.last() == Some(&100)
                && progress.windows(2).all(|steps| steps[0] <= steps[1]),
        })
    );
    Ok(())
}

fn replay_print_header_footer() -> book::Result<()> {
    let mut book = book::blank();
    let mut header_footer = book.print_header_footer(0)?;
    header_footer.different_first = true;
    header_footer.different_even = true;
    header_footer.regular.header.left = "Vendas && despesas".into();
    header_footer.regular.footer.right = "Página &P de &N".into();
    header_footer.first.header.center = "Relatório".into();
    header_footer.even.footer.left = "&A".into();
    let mut edit = book
        .edit_print_configuration(0, book.page_settings(0), Some(&header_footer))?
        .ok_or("Cabeçalho e rodapé não aplicados.")?;
    edit.swap(&mut book)?;
    let undone = book.print_header_footer(0)? == book::HeaderFooterSettings::default();
    edit.swap(&mut book)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("cabecalho.xlsx");
    book::save(&book, &path)?;
    let (opened, limitations) = book::open(&path)?;
    let reopened = opened.print_header_footer(0)?;
    println!(
        "{}",
        json!({
            "even_footer": reopened.even.footer.left,
            "first_header": reopened.first.header.center,
            "limitations": limitations,
            "regular_footer": reopened.regular.footer.right,
            "regular_header": reopened.regular.header.left,
            "roundtrip": reopened == header_footer,
            "undone": undone,
        })
    );
    Ok(())
}

fn replay_print_scale() -> book::Result<()> {
    use book::{PageBreakAction, PrintScale, PrintScaleMode};
    let mut book = book::blank();
    book.edit_page_breaks(
        0,
        GridRange::between((4, 1), (4, 1)),
        PageBreakAction::Insert,
    )?;
    let mut settings = book.page_settings(0);
    settings.scale = PrintScale {
        mode: PrintScaleMode::FitPages,
        percentage: 85,
        width: 1,
        height: 0,
    };
    let mut edit = book
        .edit_page_settings(0, settings)?
        .ok_or("A escala não foi aplicada.")?;
    edit.swap(&mut book)?;
    let undone = !book.print_fits_to_pages(0);
    edit.swap(&mut book)?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("escala.xlsx");
    book::save(&book, &path)?;
    let (mut opened, limitations) = book::open(&path)?;
    let fitted = opened.page_settings(0);
    let mut fixed = fitted;
    fixed.scale.mode = PrintScaleMode::Percentage;
    opened.edit_page_settings(0, fixed)?;
    book::save(&opened, &path)?;
    let (reopened, fixed_limitations) = book::open(&path)?;
    println!(
        "{}",
        json!({
            "automatic_height": fitted.scale.height == 0,
            "fit_reopened": fitted == settings,
            "fixed_reopened": reopened.page_settings(0) == fixed,
            "fixed_limitations": fixed_limitations,
            "limitations": limitations,
            "manual_break": reopened.page_breaks(0).0.first().filter(|entry| entry.manual).map(|entry| entry.before),
            "screen_zoom": reopened.sheet_zoom(0),
            "undone": undone,
        })
    );
    Ok(())
}

fn replay_print_titles() -> book::Result<()> {
    let mut book = book::blank();
    book.paste_text(0, (1, 1), "Item\tTotal\nA\t10\nB\t20")?;
    book.edit_print_area(0, Some(GridRange::between((1, 1), (3, 2))))?;
    book.edit_print_titles(0, "$2:$1", "$a:$a")?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("titulos.xlsx");
    book::save(&book, &path)?;
    let (mut opened, limitations) = book::open(&path)?;
    let reopened = opened.print_title_references(0);
    let mut clear = opened
        .edit_print_titles(0, "", "")?
        .ok_or("Títulos não encontrados.")?;
    let cleared = opened.print_title_references(0);
    clear.swap(&mut opened)?;
    println!(
        "{}",
        json!({
            "area": opened.print_area_reference(0),
            "cleared": cleared,
            "limitations": limitations,
            "reopened": reopened,
            "restored": opened.print_title_references(0),
        })
    );
    Ok(())
}

fn replay_subtotal_page_breaks() -> book::Result<()> {
    use book::{PageBreakAction, SubtotalFunction, SubtotalOptions};
    let mut sheet = book::blank();
    sheet.paste_text(0, (1, 1), "Grupo\tValor\nA\t10\nA\t20\nB\t90\nC\t100")?;
    let manual = GridRange::between((5, 1), (5, 1));
    sheet.edit_page_breaks(0, manual, PageBreakAction::Insert)?;
    sheet.insert_subtotals(
        0,
        SubtotalOptions {
            area: GridRange::between((1, 1), (5, 2)),
            group_by: 1,
            subgroup_by: None,
            columns: vec![2],
            function: SubtotalFunction::Sum,
            summary_below: true,
            page_break_between_groups: true,
        },
    )?;
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = dir.path().join("paginacao.xlsx");
    book::save(&sheet, &path)?;
    let (mut sheet, limits) = book::open(&path)?;
    let row_breaks = |sheet: &book::Book| {
        sheet
            .page_breaks(0)
            .0
            .iter()
            .map(|entry| entry.before)
            .collect::<Vec<_>>()
    };
    let reopened = row_breaks(&sheet);
    let enabled = sheet
        .existing_subtotals(0, (1, 1))?
        .ok_or("Subtotais não encontrados.")?
        .page_break_between_groups;
    let (mut edit, _) = sheet.remove_subtotals(0, (1, 1))?;
    let remaining = row_breaks(&sheet);
    edit.swap(&mut sheet)?;
    println!(
        "{}",
        json!({
            "enabled": enabled,
            "limitations": limits,
            "remaining": remaining,
            "reopened": reopened,
            "restored": row_breaks(&sheet),
        })
    );
    Ok(())
}

fn run() -> book::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "native-print") {
        return replay_native_print(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "print-scopes") {
        return replay_print_scopes(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "pdf-export") {
        return replay_pdf_export(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "print-preview") {
        return replay_print_preview(args.get(1));
    }
    if args.first().is_some_and(|arg| arg == "row-autofit") {
        return replay_row_autofit();
    }
    if args.first().is_some_and(|arg| arg == "text-orientation") {
        return replay_text_orientation(args.get(1));
    }
    if args.first().is_some_and(|arg| arg == "page-break-view") {
        return replay_page_break_view(args.get(1));
    }
    if args.first().is_some_and(|arg| arg == "page-breaks") {
        return replay_page_breaks();
    }
    if args.first().is_some_and(|arg| arg == "print-titles") {
        return replay_print_titles();
    }
    if args.first().is_some_and(|arg| arg == "page-settings") {
        return replay_page_settings();
    }
    if args.first().is_some_and(|arg| arg == "print-scale") {
        return replay_print_scale();
    }
    if args.first().is_some_and(|arg| arg == "print-header-footer") {
        return replay_print_header_footer();
    }
    if args
        .first()
        .is_some_and(|arg| arg == "print-output-options")
    {
        return replay_print_output_options();
    }
    if args.first().is_some_and(|arg| arg == "outline") {
        return replay_outline();
    }
    if args.first().is_some_and(|arg| arg == "outline-visibility") {
        return replay_outline_visibility();
    }
    if args.first().is_some_and(|arg| arg == "sort-outline") {
        if args.get(1).is_some_and(|arg| arg == "--measure") {
            return measure_outline_sort();
        }
        return replay_sort_outline();
    }
    if args.first().is_some_and(|arg| arg == "sort-horizontal") {
        return replay_horizontal_sort();
    }
    if args.first().is_some_and(|arg| arg == "subtotal") {
        if args.get(1).is_some_and(|arg| arg == "--measure") {
            return measure_subtotal();
        }
        return replay_subtotal();
    }
    if args.first().is_some_and(|arg| arg == "subtotal-remove") {
        return replay_subtotal_removal();
    }
    if args.first().is_some_and(|arg| arg == "subtotal-replace") {
        return replay_subtotal_replacement();
    }
    if args.first().is_some_and(|arg| arg == "subtotal-references") {
        return replay_subtotal_references();
    }
    if args.first().is_some_and(|arg| arg == "subtotal-move") {
        return replay_subtotal_move();
    }
    if args
        .first()
        .is_some_and(|arg| arg == "subtotal-page-breaks")
    {
        return replay_subtotal_page_breaks();
    }
    if args.first().is_some_and(|arg| arg == "deadline-scenario") {
        return run_deadline_scenario(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "open-summary") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let started = Instant::now();
        let mut milestones = Vec::new();
        let mut last_stage = "";
        let (mut book, limitations) = book::open_with_progress(source, |progress| {
            if progress.stage != last_stage {
                last_stage = progress.stage;
                milestones.push(json!({
                    "percent": progress.percent, "stage": progress.stage,
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.
                }));
            }
        })?;
        let open_ms = started.elapsed().as_secs_f64() * 1000.;
        let sheets = book.workbook.worksheets.len();
        let auto_filters = (0..sheets as u32)
            .filter(|&sheet| book.range_auto_filter(sheet).is_some())
            .count();
        println!(
            "{}",
            json!({ "open_ms": open_ms, "sheets": sheets, "auto_filters": auto_filters,
            "limitations": limitations, "progress": milestones })
        );
        if let Some(destination) = args.get(2) {
            if !limitations.is_empty() {
                return Err("O arquivo possui limitações de edição.".into());
            }
            let destination = Path::new(destination);
            if destination.exists() {
                return Err("Escolha um arquivo de saída novo para o teste.".into());
            }
            let (sheet, range) = (0..sheets as u32)
                .find_map(|sheet| book.range_auto_filter(sheet).map(|range| (sheet, range)))
                .ok_or("O teste exige um AutoFiltro de intervalo salvo.")?;
            let (row, column) = (range.top + 1..=range.bottom.min(range.top + 8))
                .flat_map(|row| (range.left..=range.right).map(move |col| (row, col)))
                .find(|&(row, col)| book.can_filter_by_cell(sheet, row, col))
                .ok_or("Não encontrei uma célula adequada para testar o AutoFiltro.")?;
            let (view, _) = book.edit_filter_by_cell(sheet, row, column)?;
            let visible = view.ok_or("O filtro não foi aplicado.")?.1.len();
            println!("{}", json!({ "filter_applied": true, "visible": visible }));
            let edit_column = book.workbook.worksheets[0].dimension().max_column + 1;
            let marker = "Teste de edição do RUSTCEL";
            let editing_at = Instant::now();
            book.edit_value(0, 1, edit_column, marker.into())?
                .ok_or("A edição não foi aplicada.")?;
            book.evaluate();
            assert_eq!(book.get_formatted_cell_value(0, 1, edit_column)?, marker);
            println!(
                "{}",
                json!({ "edit_ms": editing_at.elapsed().as_secs_f64() * 1000. })
            );
            let saving_at = Instant::now();
            book::save(&book, destination)?;
            println!(
                "{}",
                json!({ "save_ms": saving_at.elapsed().as_secs_f64() * 1000.,
                "saved_sheet": 0, "saved_row": 1, "saved_column": edit_column,
                "filtered_sheet": sheet, "filtered_column": column })
            );
        }
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "fill-stored") {
        #[derive(Deserialize)]
        struct FillStep {
            sheet: u32,
            range: [i32; 4],
            direction: FillDirection,
        }

        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let steps: Vec<FillStep> = serde_json::from_str(input.trim_start_matches('\u{feff}'))
            .map_err(|e| e.to_string())?;
        let (mut model, limits) = book::open(source)?;
        if !limits.is_empty() {
            return Err(limits.join(", "));
        }
        let mut counts = Vec::with_capacity(steps.len());
        let start = Instant::now();
        for FillStep {
            sheet,
            range: [top, left, bottom, right],
            direction,
        } in steps
        {
            counts.push(
                model
                    .fill_grid(
                        sheet,
                        GridRange::between((top, left), (bottom, right)),
                        direction,
                    )?
                    .len(),
            );
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        book::save(&model, destination)?;
        println!("{}", json!({"counts":counts,"fill_ms":elapsed}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "table-totals") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let steps: Vec<TotalsStep> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summary = args.iter().skip(3).any(|arg| arg == "--summary");
        let mut edit_ms = Vec::new();
        for step in steps {
            match step {
                TotalsStep::Edit {
                    sheet,
                    row,
                    column,
                    visible,
                    function,
                } => {
                    let before = if summary {
                        None
                    } else {
                        Some((
                            book.workbook.worksheets[sheet as usize].sheet_data.clone(),
                            book.workbook.tables.clone(),
                            formula_snapshot(&book)?,
                        ))
                    };
                    let start = Instant::now();
                    if let Some(mut edit) =
                        book.edit_totals(sheet, (row, column), visible, function)?
                    {
                        edit_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                        if let Some((data, tables, formulas)) = before {
                            let after = formula_snapshot(&book)?;
                            let after_grid =
                                book.workbook.worksheets[sheet as usize].sheet_data.clone();
                            let after_tables = book.workbook.tables.clone();
                            edit.swap(&mut book)?;
                            assert_eq!(book.workbook.worksheets[sheet as usize].sheet_data, data);
                            assert_eq!(book.workbook.tables, tables);
                            assert_eq!(formula_snapshot(&book)?, formulas);
                            edit.swap(&mut book)?;
                            assert_eq!(
                                book.workbook.worksheets[sheet as usize].sheet_data,
                                after_grid
                            );
                            assert_eq!(book.workbook.tables, after_tables);
                            assert_eq!(formula_snapshot(&book)?, after);
                        }
                    }
                }
                TotalsStep::Input {
                    sheet,
                    row,
                    column,
                    text,
                } => {
                    book.edit_value(sheet, row, column, text)?;
                    book.evaluate();
                }
            }
        }
        book::save(&book, destination)?;
        println!("{}", json!({"edit_ms":edit_ms}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "recalculate") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let start = Instant::now();
        book.evaluate();
        let calculate_ms = start.elapsed().as_secs_f64() * 1000.;
        book::save(&book, destination)?;
        println!("{}", json!({"calculate_ms":calculate_ms}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "tabs") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let actions: Vec<TabAction> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summary = args.get(3).is_some_and(|arg| arg == "--summary");
        let mut results = Vec::new();
        for action in actions {
            let before = (!summary).then(|| (book.workbook.clone(), book.active_tab()));
            let started = Instant::now();
            let edit = book.edit_tab(action)?;
            let apply_ms = started.elapsed().as_secs_f64() * 1000.;
            let changed = edit.is_some();
            if let (Some(mut edit), Some(before)) = (edit, before) {
                let after = (book.workbook.clone(), book.active_tab());
                edit.swap(&mut book)?;
                if before.0 != book.workbook || before.1 != book.active_tab() {
                    return Err(
                        "O estado da pasta divergiu depois de desfazer a alteração da aba.".into(),
                    );
                }
                edit.swap(&mut book)?;
                if after.0 != book.workbook || after.1 != book.active_tab() {
                    return Err(
                        "O estado da pasta divergiu depois de refazer a alteração da aba.".into(),
                    );
                }
            }
            results.push(json!({"changed":changed,"apply_ms":apply_ms}));
        }
        book::save(&book, destination)?;
        println!(
            "{}",
            json!({"operations":results,"active_tab":book.active_tab()})
        );
        return Ok(());
    }
    if let Some("sheet-rows" | "sheet-columns") = args.first().map(String::as_str) {
        let columns = args[0] == "sheet-columns";
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let steps: Vec<SheetRowsCase> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summary = args.get(3).is_some_and(|arg| arg == "--summary");
        let mut results = Vec::new();
        for SheetRowsCase {
            sheet,
            first,
            last,
            command,
        } in steps
        {
            let before = (!summary).then(|| book.workbook.worksheets.clone());
            let before_names = (!summary).then(|| book.workbook.defined_names.clone());
            let before_view = (!summary).then(|| book.saved_view(sheet).map(|(_, rows)| rows));
            let started = Instant::now();
            let (mut swap, count): (Box<dyn FnMut(&mut book::Book) -> book::Result<()>>, usize) =
                if columns {
                    let mut edit = book::column_edit(
                        &book,
                        sheet,
                        first,
                        last,
                        matches!(command, RowCommand::Insert),
                    )?;
                    (
                        Box::new(move |book| edit.swap(book)),
                        (last - first + 1) as usize,
                    )
                } else {
                    let (mut edit, count) = match command {
                        RowCommand::Insert => (
                            book::insertion(&book, sheet, first, last)?,
                            (last - first + 1) as usize,
                        ),
                        RowCommand::Delete => {
                            book::selected_row_deletion(&book, sheet, first, last)?
                        }
                    };
                    (Box::new(move |book| edit.swap(book)), count)
                };
            swap(&mut book)?;
            let duration_ms = started.elapsed().as_secs_f64() * 1_000.;
            if let Some(before) = before {
                let after = book.workbook.worksheets.clone();
                let after_names = book.workbook.defined_names.clone();
                let after_view = book.saved_view(sheet).map(|(_, rows)| rows);
                swap(&mut book)?;
                assert_eq!(book.workbook.defined_names, before_names.unwrap());
                for (original, actual) in before.iter().zip(&book.workbook.worksheets) {
                    assert_eq!(actual.sheet_data, original.sheet_data);
                    assert_eq!(actual.rows, original.rows);
                    assert_eq!(actual.cols, original.cols);
                }
                assert_eq!(
                    book.saved_view(sheet).map(|(_, rows)| rows),
                    before_view.flatten()
                );
                swap(&mut book)?;
                assert_eq!(book.workbook.defined_names, after_names);
                for (expected, actual) in after.iter().zip(&book.workbook.worksheets) {
                    assert_eq!(actual.sheet_data, expected.sheet_data);
                    assert_eq!(actual.rows, expected.rows);
                    assert_eq!(actual.cols, expected.cols);
                }
                assert_eq!(book.saved_view(sheet).map(|(_, rows)| rows), after_view);
            }
            results.push(json!({"count":count,"apply_ms":duration_ms,"undo_redo":!summary}));
        }
        book::save(&book, destination)?;
        println!("{}", json!({"operations":results}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "create-tables") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let steps: Vec<TableCase> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summarize = args.get(3).is_some_and(|arg| arg == "--summary");
        let mut created = Vec::new();
        for TableCase {
            sheet,
            range: [top, left, bottom, right],
            name,
            has_headers,
        } in steps
        {
            let range = GridRange::between((top, left), (bottom, right));
            let worksheet = book.workbook.worksheet(sheet)?;
            let before = (!summarize).then(|| {
                (
                    worksheet.sheet_data.clone(),
                    book.saved_view(sheet).map(|(_, rows)| rows),
                    book.saved_view_is_table(sheet),
                )
            });
            let started = Instant::now();
            let mut edit = book.create_table(sheet, range, &name, has_headers)?;
            let duration_ms = started.elapsed().as_secs_f64() * 1000.;
            if let Some((before, visibility, was_table_filter)) = before {
                let after = book.workbook.worksheets[sheet as usize].sheet_data.clone();
                let after_visibility = book.saved_view(sheet).map(|(_, rows)| rows);
                let after_table_filter = book.saved_view_is_table(sheet);
                edit.swap(&mut book);
                assert!(!book.workbook.tables.contains_key(&name));
                assert_eq!(book.workbook.worksheets[sheet as usize].sheet_data, before);
                assert_eq!(book.saved_view(sheet).map(|(_, rows)| rows), visibility);
                assert_eq!(book.saved_view_is_table(sheet), was_table_filter);
                edit.swap(&mut book);
                assert_eq!(book.workbook.worksheets[sheet as usize].sheet_data, after);
                assert_eq!(
                    book.saved_view(sheet).map(|(_, rows)| rows),
                    after_visibility
                );
                assert_eq!(book.saved_view_is_table(sheet), after_table_filter);
            }
            let metadata = &book.workbook.tables[&name];
            created.push(json!({
                "name":name, "reference":metadata.reference,
                "columns":metadata.columns.iter().map(|column| &column.name).collect::<Vec<_>>(),
                "duration_ms":duration_ms,"undo_redo":!summarize
            }));
        }
        book::save(&book, destination)?;
        println!("{}", json!({"tables":created}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "search") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let steps: Vec<SearchStep> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summarize = args.get(3).is_some_and(|arg| arg == "--summary");
        let cells = |book: &book::Book| {
            book.workbook
                .worksheets
                .iter()
                .map(|sheet| sheet.sheet_data.clone())
                .collect::<Vec<_>>()
        };
        let mut report = Vec::new();
        for step in steps {
            let scope = step.area.scope();
            if let Some(replacement) = step.replacement {
                let before = (!summarize).then(|| cells(&book));
                let started = Instant::now();
                let mut edit = book.replace_cells(scope, &step.query, &replacement, step.only)?;
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                if let Some(before) = before {
                    let after = cells(&book);
                    edit.swap(&mut book);
                    assert_eq!(cells(&book), before);
                    edit.swap(&mut book);
                    assert_eq!(cells(&book), after);
                }
                report.push(
                    json!({"changed": edit.len(), "apply_ms": elapsed, "undo_redo": !summarize}),
                );
            } else {
                let started = Instant::now();
                let addresses = book.find_cells(scope, &step.query)?;
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                if summarize {
                    report.push(json!({"count": addresses.len(), "find_ms": elapsed}));
                } else {
                    report.push(json!({"addresses": addresses, "find_ms": elapsed}));
                }
            }
        }
        book::save(&book, destination)?;
        println!("{}", json!({"steps":report}));
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "format-cells") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let case: FormatCase = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let summarize = args.get(3).is_some_and(|arg| arg == "--summary");
        let mut cells = 0;
        let mut changed_ms = 0.;
        for FormatStep {
            range: [top, left, bottom, right],
            patch,
        } in case.steps
        {
            let old = (!summarize).then(|| book.workbook.worksheets[0].sheet_data.clone());
            let started = Instant::now();
            let mut edit =
                book.format_grid(0, GridRange::between((top, left), (bottom, right)), &patch)?;
            changed_ms += started.elapsed().as_secs_f64() * 1000.;
            cells += edit.len();
            if let Some(old) = old {
                let after = book.workbook.worksheets[0].sheet_data.clone();
                edit.swap(&mut book);
                assert_eq!(book.workbook.worksheets[0].sheet_data, old);
                edit.swap(&mut book);
                assert_eq!(book.workbook.worksheets[0].sheet_data, after);
            }
        }
        let mut displays = Vec::new();
        for input in case.inputs {
            book.edit_value(0, input.row, input.column, input.text)?;
            if !summarize {
                displays.push(book.get_formatted_cell_value(0, input.row, input.column)?);
            }
        }
        book.evaluate();
        let cell_displays = case
            .display_cells
            .into_iter()
            .map(|[row, column]| book.get_formatted_cell_value(0, row, column))
            .collect::<book::Result<Vec<_>>>()?;
        book::save(&book, destination)?;
        println!(
            "{}",
            json!({"changed_cells":cells,"apply_ms":changed_ms,"undo_redo_checked":!summarize,"inputs":displays,"cell_displays":cell_displays})
        );
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "sort") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let case: SortCase = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let active = (case.row, case.column);
        let area = case.selection.map_or(
            GridRange::between(active, active),
            |[top, left, bottom, right]| GridRange::between((top, left), (bottom, right)),
        );
        let mut target = book.sort_target(0, area, active)?;
        if let Some(header) = case.header {
            target.has_header = header;
        }
        let area = target.area;
        let timer = Instant::now();
        let mut edit = book::sort_rows(&book, target, case.primary, case.secondary)?;
        let prepared_ms = timer.elapsed().as_secs_f64() * 1000.;
        let summarize = args.get(3).is_some_and(|arg| arg == "--summary");
        let before = (!summarize).then(|| sort_snapshot(&book));
        let apply = Instant::now();
        if edit.changed() {
            edit.swap(&mut book)?;
        }
        let apply_ms = apply.elapsed().as_secs_f64() * 1000.;
        if let Some(before) = before.filter(|_| edit.changed()) {
            let after = sort_snapshot(&book);
            edit.swap(&mut book)?;
            assert_eq!(sort_snapshot(&book), before);
            edit.swap(&mut book)?;
            assert_eq!(sort_snapshot(&book), after);
        }
        book::save(&book, destination)?;
        if args.get(3).is_some_and(|arg| arg == "--snapshot") {
            let (reopened, limitations) = book::open(destination)?;
            if !limitations.is_empty() {
                return Err(limitations.join(", "));
            }
            let rows: Vec<_> = (area.top..=area.bottom)
                .map(|row| {
                    let cells: Vec<_> = (area.left..=area.right)
                        .map(|column| cell(&reopened, 0, row, column))
                        .collect();
                    Ok(json!({"cells": cells, "hidden": reopened.is_row_hidden(0, row)?}))
                })
                .collect::<book::Result<_>>()?;
            println!("{}", json!({ "rows": rows }));
            return Ok(());
        }
        println!(
            "{}",
            json!({
                "range":[area.top, area.left, area.bottom, area.right],
                "visible_rows":edit.row_count(), "changed":edit.changed(), "prepare_ms":prepared_ms,
                "apply_ms":apply_ms, "undo_redo_checked":!summarize && edit.changed()
            })
        );
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "copy-visible") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let [top, left, bottom, right]: [i32; 4] =
            serde_json::from_reader(std::io::stdin().lock()).map_err(|err| err.to_string())?;
        let (book, _) = book::open(source)?;
        let block = book.copy_visible_grid(0, GridRange::between((top, left), (bottom, right)))?;
        println!("{}", json!({ "text": block.text }));
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("paste-values") => return replay_paste(false),
        Some("paste-formulas") => return replay_paste(true),
        Some("paste-formats") => return replay_paste_formats(),
        Some("paste-validation") => return replay_paste_validation(),
        Some("paste-link") => return replay_paste_link(),
        Some("paste-column-widths") => return replay_paste_column_widths(),
        Some("paste-number-formats") => return replay_paste_number_formats(),
        Some("paste-skip-blanks") => return replay_paste_skip_blanks(),
        Some("paste-transposed") => return replay_paste_transposed(),
        Some("paste-arithmetic") => return replay_paste_arithmetic(),
        Some("paste-except-borders") => return replay_paste_except_borders(),
        Some("go-to-special") => return replay_go_to_special(),
        Some("special-cell-types") => return replay_special_cell_types(),
        Some("visible-special-cells") => return replay_visible_special_cells(),
        Some("blank-special-cells") => return replay_blank_special_cells(),
        Some("special-differences") => return replay_special_differences(),
        Some("ctrl-enter") => return replay_ctrl_enter(),
        Some("remove-duplicates") => return replay_remove_duplicates(),
        Some("fill-series") => return replay_fill_series(),
        Some("conditional-highlight") => return replay_conditional_highlight(),
        Some("sort-appearance") => return replay_sort_appearance(),
        Some("advanced-filter") => return replay_advanced_filter(),
        Some("consolidation") => return replay_consolidation(),
        Some("goal-seek") => return replay_goal_seek(),
        Some("scenarios") => return replay_scenarios(),
        Some("data-table") => return replay_data_table(),
        Some("formula-audit") => return replay_formula_audit(),
        Some("show-formulas") => return replay_show_formulas(),
        Some("watch-window") => return replay_watches(),
        Some("formula-errors") => return replay_formula_errors(),
        Some("formula-evaluation") => return replay_formula_evaluation(),
        Some("calculation-modes") => return replay_calculation_modes(),
        Some("text-import") => return replay_text_import(),
        Some("text-export") => return replay_text_export(),
        Some("text-columns") => return replay_text_columns(),
        Some("validation-criteria") => return replay_validation_criteria(),
        Some("validation-formula") => return replay_validation_formula(),
        Some("validation-messages") => return replay_validation_messages(),
        _ => {}
    }
    if args.first().is_some_and(|arg| arg == "clipboard") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let case: ClipboardCase = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let worksheet = case.destination_sheet as usize;
        let summary = args.iter().skip(3).any(|arg| arg == "--summary");
        let snapshot = |book: &book::Book| {
            let view = book
                .saved_view(case.destination_sheet)
                .map(|(filter, visible)| ((filter.first, filter.last, filter.column), visible));
            (
                book.workbook.worksheets[worksheet].sheet_data.clone(),
                book.workbook.tables.clone(),
                view,
            )
        };
        let before = (!summary).then(|| snapshot(&book));
        let origin = (case.row, case.column);
        let start = Instant::now();
        let edit = if let Some([top, left, bottom, right]) = case.source {
            let data = book.copy_grid(
                case.source_sheet,
                GridRange::between((top, left), (bottom, right)),
            )?;
            Some(book.paste_grid(case.destination_sheet, origin, &data)?.0)
        } else if case.typed {
            let edit = book.edit_value(
                case.destination_sheet,
                case.row,
                case.column,
                case.text.ok_or("Texto digitado ausente.")?,
            )?;
            book.evaluate();
            edit
        } else {
            Some(
                book.paste_text(
                    case.destination_sheet,
                    origin,
                    case.text.as_deref().ok_or("Texto a colar ausente.")?,
                )?
                .0,
            )
        };
        let edit_ms = start.elapsed().as_secs_f64() * 1000.0;
        let edited_cells = edit.as_ref().map_or(1, |edit| edit.len());
        let expanded = edit.as_ref().is_some_and(|edit| edit.resized_table());
        let undo_redo = if let (Some(before), Some(mut edit)) = (before, edit) {
            let after = snapshot(&book);
            edit.swap(&mut book);
            assert_eq!(snapshot(&book), before);
            edit.swap(&mut book);
            assert_eq!(snapshot(&book), after);
            true
        } else {
            false
        };
        book::save(&book, destination)?;
        println!(
            "{}",
            json!({ "edited_cells": edited_cells, "expanded": expanded, "undo_redo": undo_redo, "edit_ms": edit_ms })
        );
        return Ok(());
    }
    #[cfg(windows)]
    if args.first().is_some_and(|arg| arg == "bench-delete") {
        let path = args.get(1).ok_or("Arquivo de entrada necessário.")?;
        let count = args
            .get(2)
            .ok_or("Contagem necessária.")?
            .parse()
            .map_err(|_| "Contagem inválida.")?;
        let pattern = args.get(3).map_or("grouped", String::as_str);
        return benchmark::delete_rows(Path::new(path), count, pattern);
    }
    if args.first().is_some_and(|arg| arg == "filter-values") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let case: ValueCase = serde_json::from_str(&input).map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let target = book.filter_target(0, case.row, case.column)?;
        let (values, _) = book.list_filter_values(&target)?;
        assert!(
            case.choices
                .iter()
                .all(|choice| values.iter().any(|value| value.label == *choice))
        );
        let selected = !case.choices.is_empty();
        let visible = book
            .apply_filter_values(target.clone(), case.choices)?
            .map_or_else(Vec::new, |(_, rows)| rows);
        book::save(&book, destination)?;
        let (reopened, limitations) = book::open(destination)?;
        assert!(limitations.is_empty(), "{limitations:?}");
        assert_eq!(
            reopened
                .saved_view_at(0, case.row, case.column)
                .map_or_else(Vec::new, |(_, rows)| rows),
            visible
        );
        assert_eq!(reopened.list_filter_values(&target)?.1.is_some(), selected);
        let available: Vec<_> = values.into_iter().map(|value| value.label).collect();
        print!("{}", json!({ "visible": visible, "available": available }));
        return Ok(());
    }
    if let Some(command @ ("autofilter-range" | "autofilter-table")) =
        args.first().map(String::as_str)
    {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let [top, left, bottom, right]: [i32; 4] =
            serde_json::from_reader(std::io::stdin().lock()).map_err(|error| error.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        book.edit_toggle_auto_filter(
            0,
            GridRange {
                top,
                left,
                bottom,
                right,
            },
        )?;
        let report = |book: &book::Book| {
            if command == "autofilter-range" {
                let range = book.range_auto_filter(0);
                return json!({"range": range.map(|range| [range.top,range.left,range.bottom,range.right])});
            }
            let mut hidden: Vec<_> = book.workbook.worksheets[0]
                .rows
                .iter()
                .filter(|row| row.hidden)
                .map(|row| row.r)
                .collect();
            hidden.sort_unstable();
            let mut arrows: Vec<_> = book
                .table_outlines(0)
                .into_iter()
                .map(|table| (table.area.top, table.area.left, table.filter))
                .collect();
            arrows.sort_unstable();
            json!({"hidden": hidden, "tables": arrows})
        };
        let expected = report(&book);
        book::save(&book, destination)?;
        let (saved, limitations) = book::open(destination)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let reloaded = report(&saved);
        assert_eq!(expected, reloaded);
        println!("{reloaded}");
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "filter-conditions") {
        let source = Path::new(args.get(1).ok_or("Arquivo de entrada necessário.")?);
        let destination = Path::new(args.get(2).ok_or("Arquivo de saída necessário.")?);
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        let case: ConditionCase = serde_json::from_str(input.trim_start_matches('\u{feff}'))
            .map_err(|e| e.to_string())?;
        let (mut book, limitations) = book::open(source)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let mut visible = Vec::new();
        let mut apply_ms = Vec::new();
        let mut last_column = None;
        for step in case.steps {
            let start = Instant::now();
            let column = match &step {
                FilterStep::Comparison { column, .. }
                | FilterStep::Text { column, .. }
                | FilterStep::Values { column, .. }
                | FilterStep::Search { column, .. }
                | FilterStep::Dates { column, .. }
                | FilterStep::Cell { column }
                | FilterStep::Rank { column, .. }
                | FilterStep::Color { column, .. }
                | FilterStep::Icon { column, .. }
                | FilterStep::Dynamic { column, .. }
                | FilterStep::Reapply { column, .. } => *column,
            };
            last_column = Some(column);
            let target = book.filter_target(0, case.row, column)?;
            let result = match step {
                FilterStep::Comparison {
                    data,
                    operator,
                    first,
                    second,
                    ..
                } => {
                    let comparison = FilterCondition::from_input(data, operator, &first, &second)?;
                    book.apply_filter_condition(target, comparison)?
                }
                FilterStep::Text {
                    operator,
                    first,
                    second,
                    and,
                    ..
                } => {
                    let second = second
                        .as_ref()
                        .map(|(operator, text)| (*operator, text.as_str()));
                    let condition =
                        TextCondition::from_input(operator, &first, second, and.unwrap_or(true))?;
                    book.apply_text_filter(target, condition)?
                }
                FilterStep::Values { choices, .. } => book.apply_filter_values(target, choices)?,
                FilterStep::Search {
                    query,
                    add_to_filter,
                    ..
                } => {
                    let had_criterion = book.has_filter_criterion(&target)?;
                    let (values, original) = book.list_filter_choices(&target)?;
                    let mut picker = FilterPicker::new(target, values, original, had_criterion);
                    picker.search = query;
                    picker.change_search();
                    if !picker.can_apply() || (add_to_filter && !picker.can_add_to_filter()) {
                        return Err("A busca não pode ser aplicada com essas opções.".into());
                    }
                    picker.add_to_filter = add_to_filter;
                    let (target, choices) = picker.into_choices();
                    book.apply_filter_selection(target, choices)?
                }
                FilterStep::Cell { .. } => book.edit_filter_by_cell(0, case.row, column)?.0,
                FilterStep::Reapply { as_of, .. } => match as_of {
                    Some(date) => {
                        book.edit_reapply_filter_at(
                            0,
                            case.row,
                            column,
                            parse_reference_date(&date)?,
                        )?
                        .0
                    }
                    None => book.edit_reapply_filter(0, case.row, column)?.0,
                },
                FilterStep::Dynamic { preset, as_of, .. } => {
                    let preset =
                        DynamicFilter::from_xml(&preset).ok_or("Condição dinâmica inválida.")?;
                    match as_of {
                        Some(date) => {
                            book.edit_dynamic_filter_at(
                                target,
                                preset,
                                parse_reference_date(&date)?,
                            )?
                            .0
                        }
                        None => book.edit_dynamic_filter(target, preset)?.0,
                    }
                }
                FilterStep::Icon { set, index, .. } => {
                    let icon = ExcelIconSet::from_name(&set)
                        .and_then(|set| IconFilter::new(set, index))
                        .ok_or("Conjunto ou índice de ícone inválido.")?;
                    book.edit_icon_filter(target, icon)?.0
                }
                FilterStep::Color { by, rgb, .. } => {
                    let color = rgb
                        .as_deref()
                        .map(|hex| {
                            u32::from_str_radix(hex.trim_start_matches('#'), 16)
                                .map_err(|_| "Cor RGB inválida.".to_owned())
                        })
                        .transpose()?;
                    book.edit_color_filter(target, by, color)?.0
                }
                FilterStep::Rank {
                    top,
                    percent,
                    amount,
                    ..
                } => {
                    book.edit_rank_filter(
                        target,
                        RankFilter {
                            top,
                            percent,
                            amount,
                        },
                    )?
                    .0
                }
                FilterStep::Dates {
                    groups, choices, ..
                } => {
                    let dates = groups
                        .into_iter()
                        .map(|group| {
                            DateGroup::new(group.year, group.month, group.day)
                                .ok_or("O grupo de datas é inválido.")
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    book.apply_filter_selection(
                        target,
                        FilterSelection {
                            values: choices,
                            dates,
                        },
                    )?
                }
            };
            apply_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            visible.push(result.map(|(_, rows)| rows));
        }
        book::save(&book, destination)?;
        drop(book);
        let (reopened, limitations) = book::open(destination)?;
        if !limitations.is_empty() {
            return Err(limitations.join(", "));
        }
        let reopened_view = match last_column {
            Some(column) => reopened.saved_view_at(0, case.row, column),
            None => reopened.saved_view(0),
        };
        let reopened_rows = reopened_view.map(|(_, rows)| rows);
        if let Some(last) = visible.last() {
            assert_eq!(*last, reopened_rows);
        }
        let report = if args.get(3).is_some_and(|arg| arg == "--summary") {
            json!({"visible_count": reopened_rows.as_ref().map(Vec::len), "apply_ms": apply_ms})
        } else {
            json!({"visible": visible, "reopened": reopened_rows})
        };
        println!("{report}");
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "large") {
        let count: i32 = args
            .get(1)
            .ok_or("Use large 300000 ou large 400000.")?
            .parse()
            .map_err(|_| "Contagem inválida")?;
        if !(1..=524_287).contains(&count) {
            return Err("Contagem fora do limite.".into());
        }
        let mut m = book::blank();
        let grouped = args.get(2).is_some_and(|arg| arg == "grouped");
        for (col, s) in ["ID", "Nome", "Valor", "Status"].into_iter().enumerate() {
            m.update_cell_with_text(0, 1, col as i32 + 1, s)?;
        }
        for id in 1..=2 * count {
            let drop = if grouped { id <= count } else { id % 2 == 1 };
            m.update_cell_with_number(0, id + 1, 1, id as f64)?;
            m.update_cell_with_text(0, id + 1, 2, "Registro")?;
            m.update_cell_with_number(0, id + 1, 3, (id % 200) as f64 + 0.25)?;
            m.update_cell_with_text(0, id + 1, 4, if drop { "Excluir" } else { "Manter" })?;
        }
        if let Some(path) = args.get(3) {
            book::save(&m, Path::new(path))?;
        }
        let filter = Filter {
            sheet: 0,
            column: 4,
            value: "Excluir".into(),
            first: 2,
            last: 2 * count + 1,
        };
        let filter_start = Instant::now();
        let visible = filter.visible(&m);
        let filter_ms = filter_start.elapsed().as_secs_f64() * 1000.;
        let delete_start = Instant::now();
        let mut edit = book::deletion(&m, &filter, &visible, Scope::Sheet)?;
        edit.swap(&mut m)?;
        let delete_ms = delete_start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(visible.len(), count as usize);
        for i in 1..=count {
            let expected = if grouped { count + i } else { 2 * i };
            assert_eq!(cell(&m, 0, i + 1, 1), json!(expected));
        }
        assert_eq!(cell(&m, 0, count + 2, 1), Value::Null);
        edit.swap(&mut m)?;
        assert_eq!(cell(&m, 0, 2, 1), json!(1));
        println!(
            "{}",
            json!({"excluded":count,"pattern":if grouped {"grouped"} else {"alternating"},"filter_ms":filter_ms,"delete_ms":delete_ms})
        );
        return Ok(());
    }
    if let Some(command @ ("roundtrip" | "delete-stored")) = args.first().map(String::as_str) {
        let opened = Instant::now();
        let (mut m, limits) = book::open(Path::new(
            args.get(1).ok_or("Arquivo de entrada necessário")?,
        ))?;
        let open_ms = opened.elapsed().as_secs_f64() * 1000.;
        if !limits.is_empty() {
            return Err(limits.join(", "));
        }
        let mut measurement = None;
        if command == "delete-stored" {
            let force_sheet = args.iter().skip(3).any(|arg| arg == "--sheet");
            let summary = args.iter().skip(3).any(|arg| arg == "--summary");
            let keep_filter = args.iter().skip(3).any(|arg| arg == "--keep-filter");
            let parse_axis = |position: usize, limit: i32| {
                args.get(position)
                    .and_then(|value| value.parse::<i32>().ok())
                    .filter(|value| (1..=limit).contains(value))
            };
            let view = if let Some(index) = args.iter().position(|arg| arg == "--filter-at") {
                let anchor = parse_axis(index + 1, 1_048_576)
                    .zip(parse_axis(index + 2, 16_384))
                    .ok_or("Use --filter-at com a linha e a coluna do filtro.")?;
                m.saved_view_at(0, anchor.0, anchor.1)
                    .ok_or("O endereço não pertence a um filtro ativo.")?
            } else {
                m.saved_view(0)
                    .ok_or("Arquivo sem filtro ativo na primeira aba.")?
            };
            let (view, rows) = view;
            let scope = if m.filter_is_table(&view) && !force_sheet {
                Scope::Table
            } else {
                Scope::Sheet
            };
            let mut selection = 0..rows.len();
            if let Some(index) = args.iter().position(|arg| arg == "--rows") {
                let parse_row = |position: usize| -> book::Result<i32> {
                    parse_axis(position, 1_048_576)
                        .ok_or("Use --rows com a primeira e a última linha da seleção.".into())
                };
                let first = parse_row(index + 1)?;
                let last = parse_row(index + 2)?;
                if first > last {
                    return Err("A última linha deve estar após a primeira.".into());
                }
                selection = book::visible_row_span(&rows, first, last);
            }
            let selected = &rows[selection];
            let before = if summary {
                None
            } else {
                Some(formula_snapshot(&m)?)
            };
            let started = Instant::now();
            let mut edit = book::deletion_with_filter(&m, &view, selected, scope, keep_filter)?;
            edit.swap(&mut m)?;
            let delete_ms = started.elapsed().as_secs_f64() * 1000.;
            let snapshot_view = |book: &book::Book| {
                book.saved_view_at(0, view.first - 1, view.column)
                    .map(|(filter, rows)| (filter.first, filter.last, filter.column, rows))
            };
            let remaining = snapshot_view(&m);
            assert_eq!(remaining.is_some(), keep_filter);
            if let Some(before) = before {
                let after = formula_snapshot(&m)?;
                edit.swap(&mut m)?;
                assert_eq!(snapshot_view(&m).unwrap().3, rows);
                assert_eq!(formula_snapshot(&m)?, before);
                edit.swap(&mut m)?;
                assert_eq!(formula_snapshot(&m)?, after);
                assert_eq!(snapshot_view(&m), remaining);
            } else {
                measurement = Some((
                    selected.len(),
                    delete_ms,
                    remaining.as_ref().map(|(_, _, _, rows)| rows.len()),
                ));
            }
            eprintln!("{} linhas visíveis excluídas.", selected.len());
        }
        let saving = Instant::now();
        book::save(
            &m,
            Path::new(args.get(2).ok_or("Arquivo de saída necessário")?),
        )?;
        if let Some((excluded, delete_ms, filtered_remaining)) = measurement {
            let save_ms = saving.elapsed().as_secs_f64() * 1000.;
            println!(
                "{}",
                json!({
                    "excluded":excluded, "filtered_remaining":filtered_remaining,
                    "open_ms":open_ms, "delete_ms":delete_ms, "save_ms":save_ms
                })
            );
        }
        return Ok(());
    }

    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    let params: Case = serde_json::from_str(&input).map_err(|e| e.to_string())?;
    let (mut m, limits) = book::open(Path::new(&params.path))?;
    if !limits.is_empty() {
        return Err(limits.join(", "));
    }
    let f = params.filter;
    let visible = f.visible(&m);
    if !visible.is_empty() {
        book::deletion(&m, &f, &visible, params.scope)?.swap(&mut m)?;
    }
    let range = 1..=f.last;
    let ids: Vec<_> = range.clone().map(|r| cell(&m, f.sheet, r, 1)).collect();
    let side: Vec<_> = range.map(|r| cell(&m, f.sheet, r, 8)).collect();
    print!(
        "{}",
        json!({"ids": ids, "removed": visible.len(), "side": side})
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
