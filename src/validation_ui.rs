use eframe::egui::{self, Color32, Key, Modifiers, TextEdit};
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::{Book, DropdownList, GridRange, ListAlert, ListOrigin, ListSettings};

#[derive(Clone, Copy)]
pub(super) struct ChoiceAnchor {
    pub cell: egui::Rect,
    pub clip: egui::Rect,
    pub layer: egui::LayerId,
    pub right_inset: f32,
}

impl ChoiceAnchor {
    const BUTTON_WIDTH: f32 = 18.;

    pub fn text_inset(self) -> f32 {
        if self.clip.right() - self.cell.right() >= Self::BUTTON_WIDTH {
            0.
        } else {
            Self::BUTTON_WIDTH
        }
    }

    pub fn arrow(self, ui: &mut egui::Ui, open: bool) -> egui::Response {
        let width = Self::BUTTON_WIDTH;
        let height = self.cell.height().clamp(4., 20.);
        let x = if self.text_inset() == 0. {
            self.cell.right()
        } else {
            (self.cell.right() - self.right_inset - width).max(self.clip.left())
        };
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, self.cell.center().y - height / 2.),
            egui::vec2(width, height),
        )
        .intersect(self.clip);
        let response = ui.interact(rect, ui.id().with("validation_arrow"), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Abrir lista da célula")
        });
        let painter = ui.painter_at(self.clip);
        painter.rect(
            rect,
            2.,
            if open || response.hovered() {
                super::ACCENT_BG
            } else {
                super::workspace_ui::HEADER
            },
            egui::Stroke::new(1_f32, super::workspace_ui::CHROME_LINE),
            egui::StrokeKind::Inside,
        );
        super::workspace_ui::paint_icon(
            &painter,
            rect.center(),
            if open {
                super::workspace_ui::Icon::Up
            } else {
                super::workspace_ui::Icon::Down
            },
            super::INK,
        );
        response.on_hover_text("Lista da célula · Alt+↓")
    }
}

pub(super) enum ChoiceAction {
    KeepOpen,
    Close,
    Select(Result<String, String>),
}

pub(super) struct ValidationPicker {
    pub sheet: u32,
    pub cell: (i32, i32),
    list: DropdownList,
    active: Option<usize>,
    offset: f32,
    opening: bool,
}

impl ValidationPicker {
    pub fn new(book: &Book, sheet: u32, cell: (i32, i32)) -> Result<Self, String> {
        let list = book.dropdown_list(sheet, cell.0, cell.1)?;
        let active = list.selected_index(book, sheet, cell.0, cell.1);
        Ok(Self {
            sheet,
            cell,
            list,
            active,
            offset: 0.,
            opening: true,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, book: &Book, anchor: ChoiceAnchor) -> ChoiceAction {
        const ROW: f32 = 23.;
        const PAGE_ROWS: usize = 10;
        let height = ROW * self.list.len().min(PAGE_ROWS) as f32;
        let width = anchor.cell.width().clamp(154., 350.);
        if ctx.input_mut(|input| input.consume_key(Modifiers::ALT, Key::ArrowDown)) {
            return ChoiceAction::Close;
        }
        let key = ctx.input_mut(|input| {
            [
                Key::Escape,
                Key::ArrowUp,
                Key::ArrowDown,
                Key::PageUp,
                Key::PageDown,
                Key::Home,
                Key::End,
                Key::Enter,
            ]
            .into_iter()
            .find(|&key| input.consume_key(Modifiers::NONE, key))
        });
        if key == Some(Key::Escape) {
            return ChoiceAction::Close;
        }
        let opening = std::mem::take(&mut self.opening);
        if let Some(last) = self.list.len().checked_sub(1) {
            if key == Some(Key::Enter) {
                return ChoiceAction::Select(
                    self.list
                        .item(book, self.active.unwrap_or(0))
                        .map(|(_, input)| input),
                );
            }
            self.active = match key {
                Some(Key::ArrowDown) => Some(self.active.map_or(0, |index| (index + 1).min(last))),
                Some(Key::ArrowUp) => {
                    Some(self.active.map_or(last, |index| index.saturating_sub(1)))
                }
                Some(Key::PageDown) => {
                    Some(self.active.map_or(0, |index| (index + PAGE_ROWS).min(last)))
                }
                Some(Key::PageUp) => Some(
                    self.active
                        .map_or(0, |index| index.saturating_sub(PAGE_ROWS)),
                ),
                Some(Key::Home) => Some(0),
                Some(Key::End) => Some(last),
                _ => self.active,
            };
        }
        let mut open = true;
        let mut choice = None;
        egui::Popup::new(
            egui::Id::new("validation_cell_list").with((self.sheet, self.cell)),
            ctx.clone(),
            anchor.cell,
            anchor.layer,
        )
        .open_bool(&mut open)
        .close_behavior(if opening {
            egui::PopupCloseBehavior::IgnoreClicks
        } else {
            egui::PopupCloseBehavior::CloseOnClickOutside
        })
        .gap(1.)
        .align(egui::RectAlign::BOTTOM_START)
        .align_alternatives(&[
            egui::RectAlign::TOP_START,
            egui::RectAlign::BOTTOM_END,
            egui::RectAlign::TOP_END,
        ])
        .show(|ui| {
            ui.set_width(width);
            if let Some(prompt) = &self.list.prompt {
                ui.label(prompt);
                ui.separator();
            }
            if self.list.is_empty() {
                ui.label("A lista está vazia.");
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.;
            let mut scroll = egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, true]);
            if (opening || key.is_some())
                && let Some(index) = self.active
            {
                let top = (index as f32) * ROW;
                let offset = self.offset.clamp((top + ROW - height).max(0.), top);
                scroll = scroll.vertical_scroll_offset(offset);
            }
            let view = scroll.show_rows(ui, ROW, self.list.len(), |ui, rows| {
                for index in rows {
                    let Ok((label, input)) = self.list.item(book, index) else {
                        continue;
                    };
                    let item = egui::Button::selectable(self.active == Some(index), &label)
                        .min_size(egui::vec2(ui.available_width(), ROW))
                        .truncate();
                    if ui.add(item).on_hover_text(label).clicked() {
                        choice = Some(input);
                    }
                }
            });
            self.offset = view.state.offset.y;
        });
        match choice {
            Some(input) => ChoiceAction::Select(Ok(input)),
            None if !open => ChoiceAction::Close,
            None => ChoiceAction::KeepOpen,
        }
    }
}

pub(super) enum ValidationAction {
    Apply(ListSettings),
    Remove,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum OriginMode {
    Values,
    Reference,
}

pub(super) struct ValidationDialog {
    pub area: GridRange,
    pub error: Option<String>,
    mode: OriginMode,
    values: String,
    reference: String,
    allow_blank: bool,
    dropdown: bool,
    alert: ListAlert,
    can_remove: bool,
    focus: bool,
}

impl ValidationDialog {
    pub fn new(area: GridRange, current: Option<ListSettings>, can_remove: bool) -> Self {
        let mut dialog = Self {
            area,
            error: None,
            mode: OriginMode::Values,
            values: String::new(),
            reference: String::new(),
            allow_blank: true,
            dropdown: true,
            alert: ListAlert::Stop,
            can_remove,
            focus: true,
        };
        if let Some(current) = current {
            match current.origin {
                ListOrigin::Values(values) => dialog.values = values.join("\n"),
                ListOrigin::Reference(reference) => {
                    dialog.mode = OriginMode::Reference;
                    dialog.reference = reference;
                }
            }
            dialog.allow_blank = current.allow_blank;
            dialog.dropdown = current.show_dropdown;
            dialog.alert = current.alert;
        }
        dialog
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<ValidationAction> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("configurar_validacao")).show(ctx, |ui| {
            ui.set_width(381.);
            ui.heading("Validação de Dados");
            let address = |row, col| format!("{}{row}", number_to_column(col).unwrap());
            let first = address(self.area.top, self.area.left);
            let last = address(self.area.bottom, self.area.right);
            let interval = if first == last {
                first
            } else {
                format!("{first}:{last}")
            };
            ui.label(format!("Lista suspensa em {interval}"));
            ui.separator();
            ui.label("Origem da lista");
            ui.horizontal(|ui| {
                for (mode, label) in [
                    (OriginMode::Values, "Valores digitados"),
                    (OriginMode::Reference, "Intervalo ou nome"),
                ] {
                    if ui.selectable_label(self.mode == mode, label).clicked() && self.mode != mode
                    {
                        self.mode = mode;
                        self.focus = true;
                        self.error = None;
                    }
                }
            });
            let input = match self.mode {
                OriginMode::Values => ui.add(
                    TextEdit::multiline(&mut self.values)
                        .desired_rows(4)
                        .desired_width(355.)
                        .hint_text("Uma opção por linha"),
                ),
                OriginMode::Reference => ui.add(
                    TextEdit::singleline(&mut self.reference)
                        .desired_width(355.)
                        .hint_text("A2:A10 ou 'Outra aba'!A2:A10"),
                ),
            };
            if std::mem::take(&mut self.focus) {
                input.request_focus();
            }
            if input.changed() {
                self.error = None;
            }
            ui.add_space(5.);
            ui.checkbox(&mut self.dropdown, "Mostrar lista suspensa na célula");
            ui.checkbox(&mut self.allow_blank, "Ignorar em branco");
            ui.horizontal(|ui| {
                ui.label("Entrada inválida");
                egui::ComboBox::from_id_salt("alerta_validacao")
                    .selected_text(alert_label(self.alert))
                    .show_ui(ui, |ui| {
                        for alert in [
                            ListAlert::Stop,
                            ListAlert::Warning,
                            ListAlert::Information,
                            ListAlert::None,
                        ] {
                            ui.selectable_value(&mut self.alert, alert, alert_label(alert));
                        }
                    });
            });
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(146, 44, 38), error);
            }
            ui.add_space(7.);
            ui.horizontal(|ui| {
                if ui.button("Aplicar lista").clicked() {
                    let origin = match self.mode {
                        OriginMode::Values => {
                            ListOrigin::Values(self.values.lines().map(str::to_owned).collect())
                        }
                        OriginMode::Reference => {
                            ListOrigin::Reference(self.reference.trim().to_owned())
                        }
                    };
                    action = Some(ValidationAction::Apply(ListSettings {
                        origin,
                        allow_blank: self.allow_blank,
                        show_dropdown: self.dropdown,
                        alert: self.alert,
                    }));
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(ValidationAction::Close);
                }
                if ui
                    .add_enabled(self.can_remove, egui::Button::new("Limpar validação"))
                    .clicked()
                {
                    action = Some(ValidationAction::Remove);
                }
            });
        });
        action.or_else(|| modal.should_close().then_some(ValidationAction::Close))
    }
}

fn alert_label(alert: ListAlert) -> &'static str {
    match alert {
        ListAlert::Stop => "Bloquear valor",
        ListAlert::Warning => "Mostrar aviso",
        ListAlert::Information => "Mostrar informação",
        ListAlert::None => "Permitir sem alerta",
    }
}
