use eframe::egui::{self, Event, Key, Pos2, Rect, TextEdit, Ui, UiBuilder, Vec2};
use ironcalc::base::expressions::utils::{number_to_column, quote_name};
use rustcel::book::{CellAreas, GridRange};
use std::{ops::Range, sync::Arc};

#[derive(Clone, Copy)]
pub(crate) enum AfterEdit {
    Stay,
    Step(i32, i32),
    Tab(i32),
    Select((i32, i32), bool),
}

pub(crate) enum EditorCommand {
    Cancel,
    Commit(AfterEdit),
    FillSelection,
    Point {
        rows: i32,
        columns: i32,
        extend: bool,
    },
    CycleReference,
}

pub(crate) enum EditorStart {
    Typed(String),
    Existing(Option<Pos2>),
}

enum InitialCaret {
    End,
    Pointer(Pos2),
}

#[derive(Clone, Copy)]
pub(crate) struct EditorOrigin {
    pub(crate) sheet: u32,
    pub(crate) cell: (i32, i32),
}

#[derive(Clone)]
pub(crate) struct EditorSelection {
    pub range: GridRange,
    pub areas: Option<Arc<CellAreas>>,
    pub anchor: Option<(i32, i32)>,
    pub end: (i32, i32),
}

#[derive(Clone, Copy)]
pub(crate) struct SelectedReference {
    pub(crate) sheet: u32,
    pub(crate) anchor: (i32, i32),
    pub(crate) end: (i32, i32),
}

impl SelectedReference {
    pub(crate) fn range(self) -> GridRange {
        GridRange::between(self.anchor, self.end)
    }
}

struct FormulaReference {
    selection: SelectedReference,
    text_range: Range<usize>,
    dollar_signs: u8,
}

pub(crate) struct CellEditor {
    pub(crate) origin: EditorOrigin,
    pub(crate) selection: Option<EditorSelection>,
    pub(crate) original: String,
    pub(crate) draft: String,
    pub(crate) error: Option<String>,
    entering: bool,
    pub(crate) from_bar: bool,
    pub(crate) dragging_reference: bool,
    reference: Option<FormulaReference>,
    named_reference: Option<SelectedReference>,
    initial_caret: Option<InitialCaret>,
    composing: bool,
}

pub(crate) fn formula_field(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut dyn egui::TextBuffer,
    width: f32,
    expanded: Option<f32>,
    editing: bool,
) -> egui::Response {
    let field = if expanded.is_some() {
        TextEdit::multiline(text)
            .desired_rows(1)
            .frame(false)
            .return_key(egui::KeyboardShortcut::new(
                egui::Modifiers::ALT,
                Key::Enter,
            ))
    } else if editing {
        TextEdit::singleline(text).return_key(None)
    } else {
        TextEdit::singleline(text)
    };
    let field = field
        .id(id)
        .font(egui::FontId::proportional(12.))
        .margin(egui::Margin::symmetric(4, 2))
        .min_size(Vec2::new(0., 22.))
        .desired_width(width - 8.)
        .lock_focus(editing);
    if let Some(height) = expanded {
        let focused = ui.memory(|memory| memory.has_focus(id));
        let border = if focused {
            super::ACCENT
        } else {
            super::CHROME_LINE
        };
        egui::Frame::new()
            .fill(egui::Color32::WHITE)
            .stroke(egui::Stroke::new(1_f32, border))
            .corner_radius(3.)
            .show(ui, |ui| {
                ui.set_width((width - 2.).max(0.));
                egui::ScrollArea::vertical()
                    .id_salt("expanded_formula")
                    .auto_shrink([false, false])
                    .min_scrolled_height(height)
                    .max_height(height)
                    .show(ui, |ui| ui.add(field))
                    .inner
            })
            .inner
    } else {
        ui.add(field)
    }
}

impl CellEditor {
    pub(crate) fn new(
        origin: EditorOrigin,
        original: String,
        start: EditorStart,
        selection: Option<EditorSelection>,
    ) -> Self {
        let (draft, caret, entering) = match start {
            EditorStart::Typed(text) => (text, InitialCaret::End, true),
            EditorStart::Existing(point) => (
                original.clone(),
                point.map_or(InitialCaret::End, InitialCaret::Pointer),
                false,
            ),
        };
        Self {
            origin,
            selection,
            original,
            draft,
            error: None,
            entering,
            from_bar: false,
            dragging_reference: false,
            reference: None,
            named_reference: None,
            initial_caret: Some(caret),
            composing: false,
        }
    }

    pub(crate) fn id() -> egui::Id {
        egui::Id::new("editar_celula_na_grade")
    }

    pub(crate) fn start_in_bar(
        origin: EditorOrigin,
        original: String,
        draft: String,
        ctx: &egui::Context,
        source: egui::Id,
        selection: Option<EditorSelection>,
    ) -> Self {
        let mut editor = Self::new(origin, original, EditorStart::Typed(draft), selection);
        editor.from_bar = true;
        editor.entering = editor.draft.starts_with('=');
        if let Some(state) = TextEdit::load_state(ctx, source) {
            TextEdit::store_state(ctx, Self::id(), state);
            editor.initial_caret = None;
        }
        editor
    }

    fn cursor_range(&self, ctx: &egui::Context) -> Range<usize> {
        if self.initial_caret.is_some() {
            return self.draft.len()..self.draft.len();
        }
        let Some(selection) =
            TextEdit::load_state(ctx, Self::id()).and_then(|state| state.cursor.char_range())
        else {
            return self.draft.len()..self.draft.len();
        };
        let [first, last] = selection.sorted_cursors();
        let offset = |index| {
            self.draft
                .char_indices()
                .nth(index)
                .map_or(self.draft.len(), |(offset, _)| offset)
        };
        offset(first.index)..offset(last.index)
    }

    pub(crate) fn insertion_range(&self, ctx: &egui::Context) -> Option<Range<usize>> {
        if !self.draft.starts_with('=') || self.composing {
            return None;
        }
        let caret = self.cursor_range(ctx);
        if let Some(reference) = &self.reference
            && reference.text_range.start <= caret.start
            && caret.end <= reference.text_range.end
        {
            return Some(reference.text_range.clone());
        }
        let prefix = &self.draft[..caret.start];
        let suffix = &self.draft[caret.end..];
        let is_delimiter = |ch| "=+-*/^&<>,;:(".contains(ch);
        if prefix.is_empty()
            || !can_insert_reference(prefix)
            || !suffix
                .trim_start()
                .chars()
                .next()
                .is_none_or(|ch| is_delimiter(ch) || ch == ')')
        {
            return None;
        }
        Some(caret)
    }

    pub(crate) fn can_point(&self, ctx: &egui::Context) -> bool {
        self.entering && self.insertion_range(ctx).is_some()
    }

    pub(crate) fn insert_name(
        &mut self,
        ctx: &egui::Context,
        range: Range<usize>,
        name: &str,
        reference: Option<SelectedReference>,
    ) {
        let end = range.start + name.len();
        self.draft.replace_range(range, name);
        self.draft_changed();
        self.named_reference = reference;
        self.initial_caret = None;
        self.set_caret(ctx, end);
    }

    pub(crate) fn selected_reference(&self) -> Option<SelectedReference> {
        self.reference.as_ref().map(|reference| reference.selection)
    }

    pub(crate) fn highlighted_reference(&self) -> Option<SelectedReference> {
        self.selected_reference().or(self.named_reference)
    }

    pub(crate) fn complete_suggested_reference(&mut self, ctx: &egui::Context, range: GridRange) {
        let selection = SelectedReference {
            sheet: self.origin.sheet,
            anchor: (range.top, range.left),
            end: (range.bottom, range.right),
        };
        if self.pick_reference(ctx, selection, None) {
            self.draft.push(')');
            self.initial_caret = None;
        }
    }

    pub(crate) fn pick_reference(
        &mut self,
        ctx: &egui::Context,
        selection: SelectedReference,
        sheet: Option<&str>,
    ) -> bool {
        let Some(text_range) = self.insertion_range(ctx) else {
            return false;
        };
        let dollar_signs = self
            .reference
            .as_ref()
            .filter(|reference| reference.text_range == text_range)
            .map_or(0, |reference| reference.dollar_signs);
        self.replace_reference(
            ctx,
            FormulaReference {
                selection,
                text_range,
                dollar_signs,
            },
            sheet,
        );
        true
    }

    pub(crate) fn cycle_reference(&mut self, ctx: &egui::Context, sheet: Option<&str>) {
        if let Some(mut reference) = self.reference.take() {
            reference.dollar_signs = (reference.dollar_signs + 1) % 4;
            self.replace_reference(ctx, reference, sheet);
        }
    }

    fn replace_reference(
        &mut self,
        ctx: &egui::Context,
        mut reference: FormulaReference,
        sheet: Option<&str>,
    ) {
        let range = reference.selection.range();
        let address = |row, column| {
            let column = number_to_column(column).unwrap();
            let (column_mark, row_mark) = match reference.dollar_signs {
                1 => ("$", "$"),
                2 => ("", "$"),
                3 => ("$", ""),
                _ => ("", ""),
            };
            format!("{column_mark}{column}{row_mark}{row}")
        };
        let mut text = sheet.map_or_else(String::new, |name| format!("{}!", quote_name(name)));
        text.push_str(&address(range.top, range.left));
        if range.top != range.bottom || range.left != range.right {
            text.push(':');
            text.push_str(&address(range.bottom, range.right));
        }
        self.draft
            .replace_range(reference.text_range.clone(), &text);
        reference.text_range.end = reference.text_range.start + text.len();
        let end = reference.text_range.end;
        self.reference = Some(reference);
        self.named_reference = None;
        self.error = None;
        self.set_caret(ctx, end);
    }

    fn set_caret(&self, ctx: &egui::Context, byte: usize) {
        let caret = self.draft[..byte].chars().count();
        let mut state = TextEdit::load_state(ctx, Self::id()).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(caret),
            )));
        TextEdit::store_state(ctx, Self::id(), state);
        ctx.request_repaint();
    }

    pub(crate) fn take_initial_text(ctx: &egui::Context) -> Option<String> {
        ctx.input_mut(|input| {
            let mut text = String::new();
            let mut starts_ime = false;
            input.events.retain(|event| match event {
                Event::Text(entered) if !entered.is_empty() => {
                    text.push_str(entered);
                    false
                }
                Event::Ime(egui::ImeEvent::Preedit(value) | egui::ImeEvent::Commit(value)) => {
                    starts_ime |= !value.is_empty();
                    true
                }
                _ => true,
            });
            (!text.is_empty() || starts_ime).then_some(text)
        })
    }

    pub(crate) fn keyboard_command(&mut self, ctx: &egui::Context) -> Option<EditorCommand> {
        let accepts_reference = self.insertion_range(ctx).is_some();
        ctx.input_mut(|input| {
            let mut result = None;
            input.events.retain(|event| {
                if result.is_some() {
                    return true;
                }
                match event {
                    Event::Ime(egui::ImeEvent::Preedit(text)) => self.composing = !text.is_empty(),
                    Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled) => {
                        self.composing = false
                    }
                    Event::Key {
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } if !self.composing => {
                        let direction = if modifiers.shift { -1 } else { 1 };
                        let plain = !modifiers.alt && !modifiers.ctrl && !modifiers.command;
                        let navigate = self.entering
                            && !self.draft.starts_with('=')
                            && plain
                            && !modifiers.shift;
                        let point = plain && self.entering && accepts_reference;
                        let direction_key = match key {
                            Key::ArrowUp => Some((-1, 0)),
                            Key::ArrowDown => Some((1, 0)),
                            Key::ArrowLeft => Some((0, -1)),
                            Key::ArrowRight => Some((0, 1)),
                            _ => None,
                        };
                        if let Some((rows, columns)) = direction_key {
                            if point {
                                result = Some(EditorCommand::Point {
                                    rows,
                                    columns,
                                    extend: modifiers.shift,
                                });
                                return false;
                            }
                            if navigate {
                                result =
                                    Some(EditorCommand::Commit(AfterEdit::Step(rows, columns)));
                                return false;
                            }
                        }
                        let action = match key {
                            Key::Escape => EditorCommand::Cancel,
                            Key::F2 if plain && !*repeat => {
                                self.entering = !self.entering;
                                return false;
                            }
                            Key::F4 if plain && !modifiers.shift && self.reference.is_some() => {
                                EditorCommand::CycleReference
                            }
                            Key::Enter if modifiers.ctrl && !modifiers.shift && !modifiers.alt => {
                                EditorCommand::FillSelection
                            }
                            Key::Enter if !modifiers.alt => EditorCommand::Commit(if plain {
                                AfterEdit::Step(direction, 0)
                            } else {
                                AfterEdit::Stay
                            }),
                            Key::Tab if plain => EditorCommand::Commit(AfterEdit::Tab(direction)),
                            _ => return true,
                        };
                        result = Some(action);
                        return false;
                    }
                    _ => {}
                }
                true
            });
            result
        })
    }

    fn prepare_focus(&mut self, ui: &Ui) -> Option<InitialCaret> {
        let id = Self::id();
        let caret = self.initial_caret.take();
        if caret.is_some() {
            let mut state = egui::text_edit::TextEditState::default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(self.draft.chars().count()),
                )));
            TextEdit::store_state(ui.ctx(), id, state);
        }
        ui.memory_mut(|memory| {
            if !memory.has_focus(id) {
                memory.request_focus(id);
            }
        });
        caret
    }

    pub(crate) fn draw_bar(
        &mut self,
        ui: &mut Ui,
        width: f32,
        expanded: Option<f32>,
    ) -> egui::Response {
        self.prepare_focus(ui);
        let field = formula_field(ui, Self::id(), &mut self.draft, width, expanded, true);
        if field.changed() {
            self.draft_changed();
        }
        field
    }

    fn draft_changed(&mut self) {
        self.error = None;
        self.reference = None;
        self.named_reference = None;
        self.dragging_reference = false;
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui, cell: Rect, ink: egui::Color32, zoom: f32) -> Rect {
        let id = Self::id();
        let font = egui::FontId::proportional((14. * zoom).max(10.));
        let caret = self.prepare_focus(ui);
        let clip = ui.clip_rect();
        let body = ui.fonts_mut(|fonts| {
            self.draft
                .lines()
                .map(|line| {
                    fonts
                        .layout_no_wrap(line.to_owned(), font.clone(), ink)
                        .size()
                        .x
                })
                .fold(0.0, f32::max)
        });
        let width = cell
            .width()
            .max(body + 12.)
            .min((clip.right() - cell.left()).max(12.));
        let rows = self.draft.lines().count().clamp(1, 5);
        let height = cell
            .height()
            .max(6. + rows as f32 * font.size * (18. / 14.));
        let rect = Rect::from_min_size(cell.min, Vec2::new(width, height));
        let output = ui
            .scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                ui.set_clip_rect(clip.intersect(rect));
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                TextEdit::multiline(&mut self.draft)
                    .id(id)
                    .font(font)
                    .text_color(ink)
                    .background_color(egui::Color32::WHITE)
                    .margin(egui::Margin::symmetric(4, 2))
                    .desired_rows(rows)
                    .desired_width(width - 8.)
                    .min_size(Vec2::new(width, height))
                    .lock_focus(true)
                    .return_key(egui::KeyboardShortcut::new(
                        egui::Modifiers::ALT,
                        Key::Enter,
                    ))
                    .show(ui)
            })
            .inner;
        if output.response.changed() {
            self.draft_changed();
        }
        if let Some(InitialCaret::Pointer(point)) = caret {
            let cursor = output.galley.cursor_from_pos(point - output.galley_pos);
            let mut state = output.state;
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            TextEdit::store_state(ui.ctx(), id, state);
        }
        output.response.rect.intersect(clip)
    }
}

fn can_insert_reference(prefix: &str) -> bool {
    let mut quote = None;
    let mut brackets = 0usize;
    let mut chars = prefix.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(delimiter) = quote {
            if ch == delimiter {
                if chars.peek() == Some(&delimiter) {
                    chars.next();
                } else {
                    quote = None;
                }
            }
        } else if brackets != 0 && ch == '\'' {
            chars.next();
        } else {
            match ch {
                '\'' | '"' if brackets == 0 => quote = Some(ch),
                '[' => brackets += 1,
                ']' => brackets = brackets.saturating_sub(1),
                _ => {}
            }
        }
    }
    quote.is_none()
        && brackets == 0
        && prefix
            .trim_end()
            .ends_with(|ch| "=+-*/^&<>,;:(".contains(ch))
}
