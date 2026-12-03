use eframe::egui::{self, Color32, Key, Modifiers, TextEdit};
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::{
    Book, CriteriaSettings, CustomValidationSettings, DropdownList, GridRange, ListAlert,
    ListOrigin, ListSettings, ValidationKind, ValidationMessages, ValidationOperator,
    ValidationSettings,
};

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
    Apply(ValidationSettings),
    Remove,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum OriginMode {
    Values,
    Reference,
}

#[derive(Clone, Copy, PartialEq)]
enum Allowed {
    Any,
    List,
    Criteria(ValidationKind),
    Custom,
}

impl Allowed {
    fn label(self) -> &'static str {
        match self {
            Self::Any => "Qualquer valor",
            Self::List => "Lista",
            Self::Criteria(kind) => kind.label(),
            Self::Custom => "Personalizado",
        }
    }
}

pub(super) struct ValidationDialog {
    pub area: GridRange,
    pub error: Option<String>,
    pub messages: ValidationMessages,
    page: ValidationPage,
    mode: OriginMode,
    values: String,
    reference: String,
    allowed: Allowed,
    formula: String,
    operator: ValidationOperator,
    first: String,
    second: String,
    allow_blank: bool,
    dropdown: bool,
    alert: ListAlert,
    can_remove: bool,
    focus: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum ValidationPage {
    Settings,
    Input,
    Error,
}

impl ValidationDialog {
    pub fn new(
        area: GridRange,
        current: Option<ValidationSettings>,
        messages: ValidationMessages,
        can_remove: bool,
    ) -> Self {
        let mut dialog = Self {
            area,
            error: None,
            messages,
            page: ValidationPage::Settings,
            mode: OriginMode::Values,
            values: String::new(),
            reference: String::new(),
            allowed: Allowed::List,
            formula: String::new(),
            operator: ValidationOperator::Between,
            first: String::new(),
            second: String::new(),
            allow_blank: true,
            dropdown: true,
            alert: ListAlert::Stop,
            can_remove,
            focus: true,
        };
        match current {
            Some(ValidationSettings::Any) => dialog.allowed = Allowed::Any,
            Some(ValidationSettings::List(current)) => {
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
            Some(ValidationSettings::Criteria(current)) => {
                dialog.allowed = Allowed::Criteria(current.kind);
                dialog.operator = current.operator;
                dialog.first = current.first;
                dialog.second = current.second;
                dialog.allow_blank = current.allow_blank;
                dialog.alert = current.alert;
            }
            Some(ValidationSettings::Custom(current)) => {
                dialog.allowed = Allowed::Custom;
                dialog.formula = current.formula;
                dialog.allow_blank = current.allow_blank;
                dialog.alert = current.alert;
            }
            None => {}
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
            ui.label(format!("Intervalo {interval}"));
            ui.horizontal(|ui| {
                for (page, caption) in [
                    (ValidationPage::Settings, "Configurações"),
                    (ValidationPage::Input, "Mensagem de entrada"),
                    (ValidationPage::Error, "Alerta de erro"),
                ] {
                    ui.selectable_value(&mut self.page, page, caption);
                }
            });
            ui.separator();
            match self.page {
                ValidationPage::Settings => self.show_settings(ui),
                ValidationPage::Input => {
                    ui.checkbox(
                        &mut self.messages.show_input,
                        "Mostrar mensagem ao selecionar a célula",
                    );
                    if edit_message(
                        ui,
                        &mut self.messages.input_title,
                        &mut self.messages.input,
                        255,
                    ) {
                        self.error = None;
                    }
                }
                ValidationPage::Error => {
                    ui.add_enabled_ui(self.allowed != Allowed::Any, |ui| {
                        self.show_alert_style(ui);
                        if edit_message(
                            ui,
                            &mut self.messages.error_title,
                            &mut self.messages.error,
                            224,
                        ) {
                            self.error = None;
                        }
                    });
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(146, 44, 38), error);
            }
            ui.add_space(7.);
            ui.horizontal(|ui| {
                let label = if self.allowed != Allowed::List {
                    "Aplicar regra"
                } else {
                    "Aplicar lista"
                };
                if ui.button(label).clicked() {
                    action = Some(ValidationAction::Apply(self.settings()));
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

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Permitir");
            egui::ComboBox::from_id_salt("tipo_validacao")
                .width(170.)
                .height(240.)
                .selected_text(self.allowed.label())
                .show_ui(ui, |ui| {
                    for kind in [Allowed::Any, Allowed::List]
                        .into_iter()
                        .chain(ValidationKind::ALL.into_iter().map(Allowed::Criteria))
                        .chain([Allowed::Custom])
                    {
                        if ui
                            .selectable_value(&mut self.allowed, kind, kind.label())
                            .changed()
                        {
                            self.focus = true;
                            self.error = None;
                        }
                    }
                });
        });
        match self.allowed {
            Allowed::Any => return,
            Allowed::Criteria(kind) => self.show_criteria(ui, kind),
            Allowed::List => self.show_list(ui),
            Allowed::Custom => self.show_formula(ui),
        }
        ui.add_space(5.);
        ui.checkbox(&mut self.allow_blank, "Ignorar em branco");
    }

    fn show_alert_style(&mut self, ui: &mut egui::Ui) {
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
    }

    fn show_list(&mut self, ui: &mut egui::Ui) {
        ui.label("Origem da lista");
        ui.horizontal(|ui| {
            for (mode, label) in [
                (OriginMode::Values, "Valores digitados"),
                (OriginMode::Reference, "Intervalo ou nome"),
            ] {
                if ui.selectable_label(self.mode == mode, label).clicked() && self.mode != mode {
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
        ui.checkbox(&mut self.dropdown, "Mostrar lista suspensa na célula");
    }

    fn show_criteria(&mut self, ui: &mut egui::Ui, kind: ValidationKind) {
        ui.horizontal(|ui| {
            ui.label("Condição");
            egui::ComboBox::from_id_salt("condicao_validacao")
                .width(170.)
                .height(240.)
                .selected_text(self.operator.label())
                .show_ui(ui, |ui| {
                    for operator in ValidationOperator::ALL {
                        if ui
                            .selectable_value(&mut self.operator, operator, operator.label())
                            .changed()
                        {
                            self.error = None;
                        }
                    }
                });
        });
        ui.label("Use um valor ou uma fórmula começando com =.");
        let hint = match kind {
            ValidationKind::Date => "Ex. 2026-12-03",
            ValidationKind::Time => "Ex. 08:30",
            ValidationKind::Decimal => "Ex. 1,5",
            _ => "Ex. 10",
        };
        ui.horizontal(|ui| {
            let pair = self.operator.needs_second();
            ui.label(if pair { "Mínimo" } else { "Valor" });
            let first = ui.add(
                TextEdit::singleline(&mut self.first)
                    .desired_width(105.)
                    .hint_text(hint),
            );
            if std::mem::take(&mut self.focus) {
                first.request_focus();
            }
            let mut changed = first.changed();
            if pair {
                ui.label("Máximo");
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.second)
                            .desired_width(105.)
                            .hint_text(hint),
                    )
                    .changed();
            }
            if changed {
                self.error = None;
            }
        });
    }

    fn show_formula(&mut self, ui: &mut egui::Ui) {
        let column = number_to_column(self.area.left).unwrap();
        ui.label(format!("Fórmula para {column}{}", self.area.top));
        let response = ui.add(
            TextEdit::singleline(&mut self.formula)
                .desired_width(370.)
                .hint_text(format!("={column}{}>0", self.area.top)),
        );
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        if response.changed() {
            self.error = None;
        }
    }

    fn settings(&self) -> ValidationSettings {
        if self.allowed == Allowed::Any {
            ValidationSettings::Any
        } else if self.allowed == Allowed::Custom {
            ValidationSettings::Custom(CustomValidationSettings {
                formula: self.formula.clone(),
                allow_blank: self.allow_blank,
                alert: self.alert,
            })
        } else if let Allowed::Criteria(kind) = self.allowed {
            ValidationSettings::Criteria(CriteriaSettings {
                kind,
                operator: self.operator,
                first: self.first.clone(),
                second: self.second.clone(),
                allow_blank: self.allow_blank,
                alert: self.alert,
            })
        } else {
            let origin = match self.mode {
                OriginMode::Values => {
                    ListOrigin::Values(self.values.lines().map(str::to_owned).collect())
                }
                OriginMode::Reference => ListOrigin::Reference(self.reference.trim().to_owned()),
            };
            ValidationSettings::List(ListSettings {
                origin,
                allow_blank: self.allow_blank,
                show_dropdown: self.dropdown,
                alert: self.alert,
            })
        }
    }
}

fn edit_message(ui: &mut egui::Ui, title: &mut String, text: &mut String, limit: usize) -> bool {
    ui.label("Título");
    let title = ui.add(
        TextEdit::singleline(title)
            .desired_width(365.)
            .hint_text("Título da mensagem"),
    );
    ui.label("Mensagem");
    let message = ui.add(
        TextEdit::multiline(text)
            .desired_width(365.)
            .desired_rows(4)
            .hint_text("Texto da mensagem"),
    );
    ui.label(format!(
        "{} de {limit} caracteres",
        text.encode_utf16().count()
    ));
    title.changed() || message.changed()
}

pub(super) fn draw_input_message(
    ctx: &egui::Context,
    cell: egui::Rect,
    (title, text): (&str, &str),
) {
    let visible = ctx.content_rect();
    let width = (visible.width() - 16.).clamp(80., 258.);
    let x = cell.left().clamp(
        visible.left(),
        (visible.right() - width - 10.).max(visible.left()),
    );
    let y = if visible.bottom() - cell.bottom() > 160. {
        cell.bottom() + 4.
    } else {
        (cell.top() - 150.).max(visible.top())
    };
    egui::Area::new(egui::Id::new("mensagem_da_validacao"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(x, y))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(255, 248, 222))
                .stroke(egui::Stroke::new(1_f32, Color32::from_rgb(182, 151, 70)))
                .inner_margin(8.)
                .corner_radius(3.)
                .show(ui, |ui| {
                    ui.set_max_width(width - 16.);
                    if !title.is_empty() {
                        ui.label(egui::RichText::new(title).strong().color(super::INK));
                    }
                    if !text.is_empty() {
                        ui.label(egui::RichText::new(text).color(super::INK));
                    }
                });
        });
}

pub(super) fn draw_invalid_circle(ui: &egui::Ui, cell: egui::Rect, zoom: f32) {
    let scale = zoom.clamp(0.7, 1.5);
    ui.painter().add(egui::Shape::ellipse_stroke(
        cell.center(),
        cell.size() * 0.46,
        egui::Stroke::new(1.75 * scale, Color32::from_rgb(172, 37, 36)),
    ));
}

fn alert_label(alert: ListAlert) -> &'static str {
    match alert {
        ListAlert::Stop => "Bloquear valor",
        ListAlert::Warning => "Mostrar aviso",
        ListAlert::Information => "Mostrar informação",
        ListAlert::None => "Permitir sem alerta",
    }
}
