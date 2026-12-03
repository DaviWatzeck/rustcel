use eframe::egui::{self, Color32, RichText, TextEdit};
use ironcalc::base::{
    cf_types::{CfRule, ValueOperator},
    expressions::utils::number_to_column,
    types::Color,
};
use rustcel::book::{Book, CellAreas, GridRange, HighlightCondition, HighlightRule};

pub(super) enum ConditionalDialog {
    New(HighlightDialog),
    Edit {
        index: usize,
        draft: HighlightDialog,
    },
    Manage {
        selected: Option<usize>,
    },
}

pub(super) enum ConditionalAction {
    Apply(HighlightRule, (Color, Color)),
    OpenEdit(usize),
    Save(usize, HighlightRule, Option<(Color, Color)>),
    Move(usize, bool),
    Remove(usize),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HighlightMode {
    Value,
    Frequency,
    Formula,
}

pub(super) struct HighlightDialog {
    range: String,
    mode: HighlightMode,
    operator: ValueOperator,
    first: String,
    second: String,
    unique: bool,
    formula: String,
    palette: Option<usize>,
    stop_if_true: bool,
    focus: bool,
    error: Option<String>,
}

const PALETTES: [(&str, &str, &str); 3] = [
    ("Verde", "#E0F0E6", "#204D35"),
    ("Âmbar", "#FFF0D1", "#604014"),
    ("Vermelho", "#F5E1DE", "#752E2A"),
];

const OPERATORS: [ValueOperator; 8] = {
    use ValueOperator::*;
    [
        GreaterThan,
        GreaterThanOrEqual,
        LessThan,
        LessThanOrEqual,
        Equal,
        NotEqual,
        Between,
        NotBetween,
    ]
};

fn operator_label(operator: &ValueOperator) -> &'static str {
    match operator {
        ValueOperator::GreaterThan => "Maior que",
        ValueOperator::GreaterThanOrEqual => "Maior ou igual a",
        ValueOperator::LessThan => "Menor que",
        ValueOperator::LessThanOrEqual => "Menor ou igual a",
        ValueOperator::Equal => "Igual a",
        ValueOperator::NotEqual => "Diferente de",
        ValueOperator::Between => "Entre",
        ValueOperator::NotBetween => "Fora do intervalo",
    }
}

fn range_label(range: GridRange) -> String {
    let first = format!("{}{}", number_to_column(range.left).unwrap(), range.top);
    if range.top == range.bottom && range.left == range.right {
        return first;
    }
    format!(
        "{first}:{}{}",
        number_to_column(range.right).unwrap(),
        range.bottom
    )
}

impl ConditionalDialog {
    pub(super) fn highlight(
        range: GridRange,
        areas: Option<&CellAreas>,
        mode: HighlightMode,
    ) -> Self {
        let range = areas.map_or_else(
            || range_label(range),
            |areas| {
                areas
                    .rectangles()
                    .map(range_label)
                    .collect::<Vec<_>>()
                    .join(" ")
            },
        );
        Self::New(HighlightDialog::new(range, mode))
    }

    pub(super) fn edit(index: usize, rule: HighlightRule) -> Self {
        let mode = match &rule.condition {
            HighlightCondition::Value { .. } => HighlightMode::Value,
            HighlightCondition::Duplicate | HighlightCondition::Unique => HighlightMode::Frequency,
            HighlightCondition::Formula(_) => HighlightMode::Formula,
        };
        let mut draft = HighlightDialog::new(rule.range, mode);
        draft.palette = None;
        draft.stop_if_true = rule.stop_if_true;
        match rule.condition {
            HighlightCondition::Value {
                operator,
                first,
                second,
            } => {
                let number = |value: f64| value.to_string().replace('.', ",");
                draft.operator = operator;
                draft.first = number(first);
                draft.second = second.map(number).unwrap_or_default();
            }
            HighlightCondition::Formula(formula) => draft.formula = formula,
            HighlightCondition::Unique => draft.unique = true,
            HighlightCondition::Duplicate => {}
        }
        Self::Edit { index, draft }
    }

    pub(super) fn report_error(&mut self, error: String) {
        if let Self::New(draft) | Self::Edit { draft, .. } = self {
            draft.error = Some(error);
        }
    }

    pub(super) fn manage(selected: Option<usize>) -> Self {
        Self::Manage { selected }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        book: &Book,
        sheet: u32,
        editable: bool,
    ) -> Option<ConditionalAction> {
        match self {
            Self::New(draft) => draft.show(ctx, None),
            Self::Edit { index, draft } => draft.show(ctx, Some(*index)),
            Self::Manage { selected } => show_manager(ctx, book, sheet, editable, selected),
        }
    }
}

impl HighlightDialog {
    fn new(range: String, mode: HighlightMode) -> Self {
        Self {
            range,
            mode,
            operator: ValueOperator::GreaterThan,
            first: String::new(),
            second: String::new(),
            unique: false,
            formula: String::new(),
            palette: Some(if mode == HighlightMode::Frequency {
                2
            } else {
                0
            }),
            stop_if_true: false,
            focus: true,
            error: None,
        }
    }

    fn condition(&self) -> Result<HighlightCondition, String> {
        let number = |input: &str| {
            input
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| "Informe os valores numéricos da regra.".to_owned())
        };
        Ok(match self.mode {
            HighlightMode::Value => HighlightCondition::Value {
                operator: self.operator.clone(),
                first: number(&self.first)?,
                second: self
                    .two_limits()
                    .then(|| number(&self.second))
                    .transpose()?,
            },
            HighlightMode::Frequency if self.unique => HighlightCondition::Unique,
            HighlightMode::Frequency => HighlightCondition::Duplicate,
            HighlightMode::Formula => {
                let formula = self.formula.trim();
                if formula
                    .strip_prefix('=')
                    .is_none_or(|body| body.trim().is_empty())
                {
                    return Err("Digite uma fórmula começando com =.".into());
                }
                HighlightCondition::Formula(formula.to_owned())
            }
        })
    }

    fn show_numeric_condition(&mut self, ui: &mut egui::Ui) -> bool {
        ui.label("Realçar quando o valor for");
        egui::ComboBox::from_id_salt("operador_condicional")
            .width(200.)
            .selected_text(operator_label(&self.operator))
            .show_ui(ui, |ui| {
                for operator in OPERATORS {
                    let name = operator_label(&operator);
                    ui.selectable_value(&mut self.operator, operator, name);
                }
            });
        let two = self.two_limits();
        ui.horizontal(|ui| {
            let first = ui.add(
                TextEdit::singleline(&mut self.first)
                    .desired_width(133.)
                    .hint_text(if two {
                        "Primeiro limite"
                    } else {
                        "Valor numérico"
                    }),
            );
            if std::mem::take(&mut self.focus) {
                first.request_focus();
            }
            if first.changed() {
                self.error = None;
            }
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            if two {
                let last = ui.add(
                    TextEdit::singleline(&mut self.second)
                        .desired_width(133.)
                        .hint_text("Segundo limite"),
                );
                if last.changed() {
                    self.error = None;
                }
                enter && last.lost_focus()
            } else {
                enter && first.lost_focus()
            }
        })
        .inner
    }

    fn show_condition(&mut self, ui: &mut egui::Ui) -> bool {
        match self.mode {
            HighlightMode::Value => self.show_numeric_condition(ui),
            HighlightMode::Frequency => {
                ui.label("Realçar valores");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.unique, false, "Duplicados");
                    ui.radio_value(&mut self.unique, true, "Exclusivos");
                });
                false
            }
            HighlightMode::Formula => {
                ui.label("Realçar quando a fórmula for verdadeira");
                let response = ui.add(
                    TextEdit::singleline(&mut self.formula)
                        .desired_width(329.)
                        .hint_text("=$A2>100"),
                );
                if std::mem::take(&mut self.focus) {
                    response.request_focus();
                }
                if response.changed() {
                    self.error = None;
                }
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
            }
        }
    }
    fn two_limits(&self) -> bool {
        matches!(
            self.operator,
            ValueOperator::Between | ValueOperator::NotBetween
        )
    }

    fn show(&mut self, ctx: &egui::Context, index: Option<usize>) -> Option<ConditionalAction> {
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("editar_regra_condicional")).show(ctx, |ui| {
            ui.set_width(348.);
            ui.heading(match (index.is_some(), self.mode) {
                (true, _) => "Editar regra de formatação",
                (false, HighlightMode::Value) => "Realçar por valor",
                (false, HighlightMode::Frequency) => "Valores duplicados ou exclusivos",
                (false, HighlightMode::Formula) => "Nova regra por fórmula",
            });
            ui.horizontal(|ui| {
                ui.label("Aplica-se a");
                if ui.add(TextEdit::singleline(&mut self.range).desired_width(200.)).changed() {
                    self.error = None;
                }
            });
            ui.add_space(6.);
            apply |= self.show_condition(ui);
            ui.add_space(6.);
            ui.label("Estilo do realce");
            if index.is_some() && ui.selectable_label(self.palette.is_none(), "Manter o formato atual").clicked() {
                self.palette = None;
            }
            ui.horizontal(|ui| {
                for (index, (name, fill, text)) in PALETTES.iter().enumerate() {
                    let button = egui::Button::new(
                        RichText::new(*name).color(Color32::from_hex(text).unwrap()),
                    )
                    .fill(Color32::from_hex(fill).unwrap())
                    .stroke(egui::Stroke::new(
                        1_f32,
                        if self.palette == Some(index) {
                            super::ACCENT
                        } else {
                            super::workspace_ui::CHROME_LINE
                        },
                    ))
                    .min_size(egui::vec2(88., 28.));
                    if ui.add(button).clicked() {
                        self.palette = Some(index);
                    }
                }
            });
            ui.checkbox(&mut self.stop_if_true, "Parar se verdadeiro")
                .on_hover_text("Quando esta regra for verdadeira, ignora as regras de prioridade menor na célula.");
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(146, 44, 38), error);
            }
            ui.add_space(7.);
            ui.horizontal(|ui| {
                apply |= ui.button(if index.is_some() { "Salvar regra" } else { "Aplicar regra" }).clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if cancel || modal.should_close() {
            return Some(ConditionalAction::Close);
        }
        if apply {
            let rule = self.condition().and_then(|condition| {
                Ok(HighlightRule {
                    range: HighlightRule::normalize_range(&self.range)?,
                    condition,
                    stop_if_true: self.stop_if_true,
                })
            });
            match rule {
                Ok(rule) => {
                    let colors = self.palette.map(|index| {
                        let (_, fill, text) = PALETTES[index];
                        (
                            Color::from_rgb(fill).unwrap(),
                            Color::from_rgb(text).unwrap(),
                        )
                    });
                    return Some(match index {
                        Some(index) => ConditionalAction::Save(index, rule, colors),
                        None => ConditionalAction::Apply(
                            rule,
                            colors.expect("new rules have a palette"),
                        ),
                    });
                }
                Err(error) => self.error = Some(error),
            }
        }
        None
    }
}

fn show_manager(
    ctx: &egui::Context,
    book: &Book,
    sheet: u32,
    editable: bool,
    selected: &mut Option<usize>,
) -> Option<ConditionalAction> {
    let worksheet = book.workbook.worksheet(sheet).ok()?;
    let rules = book.get_conditional_formatting_list(sheet).ok()?;
    if !rules.iter().any(|rule| Some(rule.index) == *selected) {
        *selected = rules.first().map(|rule| rule.index);
    }
    let mut action = None;
    let modal = egui::Modal::new(egui::Id::new("gerenciar_regras_condicionais")).show(ctx, |ui| {
        ui.set_width(498.);
        ui.heading("Regras de formatação condicional");
        ui.label(&worksheet.name);
        ui.separator();
        if rules.is_empty() {
            ui.label("A planilha não tem regras de formatação condicional.");
        } else {
            ui.label("As regras no topo têm prioridade.");
            egui::ScrollArea::vertical()
                .max_height(254.)
                .show(ui, |ui| {
                    for rule in &rules {
                        ui.push_id(rule.index, |ui| {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(298., 39.),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        let description = rule_description(&rule.cf_rule);
                                        let chosen = *selected == Some(rule.index);
                                        if ui
                                            .add(
                                                egui::Button::selectable(
                                                    chosen,
                                                    description.as_str(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(description)
                                            .clicked()
                                        {
                                            *selected = Some(rule.index);
                                        }
                                        ui.add(egui::Label::new(&rule.range).truncate())
                                            .on_hover_text(&rule.range);
                                    },
                                );
                                show_preview(ui, book, sheet, rule.index);
                                if matches!(
                                    rule.cf_rule,
                                    CfRule::CellIs {
                                        stop_if_true: true,
                                        ..
                                    } | CfRule::Formula {
                                        stop_if_true: true,
                                        ..
                                    } | CfRule::DuplicateValues {
                                        stop_if_true: true,
                                        ..
                                    } | CfRule::UniqueValues {
                                        stop_if_true: true,
                                        ..
                                    }
                                ) {
                                    ui.label("Parar se verdadeiro");
                                }
                            });
                            ui.separator();
                        });
                    }
                });
            if let Some(index) = *selected
                && let Some(position) = rules.iter().position(|rule| rule.index == index)
            {
                let priority = rules[position].priority;
                let up = rules.iter().any(|rule| rule.priority > priority);
                let down = rules.iter().any(|rule| rule.priority < priority);
                let rule = &rules[position].cf_rule;
                let can_edit = matches!(
                    rule,
                    CfRule::Formula { .. }
                        | CfRule::DuplicateValues { .. }
                        | CfRule::UniqueValues { .. }
                ) || book.value_conditional_rule(sheet, index).is_some();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(editable && can_edit, egui::Button::new("Editar regra"))
                        .on_disabled_hover_text(
                            "A edição aceita regras por valor, por fórmula e por frequência.",
                        )
                        .clicked()
                    {
                        action = Some(ConditionalAction::OpenEdit(index));
                    }
                    if ui
                        .add_enabled(editable && up, egui::Button::new("Subir"))
                        .clicked()
                    {
                        action = Some(ConditionalAction::Move(index, true));
                    }
                    if ui
                        .add_enabled(editable && down, egui::Button::new("Descer"))
                        .clicked()
                    {
                        action = Some(ConditionalAction::Move(index, false));
                    }
                    if ui
                        .add_enabled(editable, egui::Button::new("Excluir regra"))
                        .clicked()
                    {
                        action = Some(ConditionalAction::Remove(index));
                    }
                });
            }
        }
        if ui.button("Fechar").clicked() {
            action = Some(ConditionalAction::Close);
        }
    });
    if modal.should_close() {
        action = Some(ConditionalAction::Close);
    }
    action
}

fn show_preview(ui: &mut egui::Ui, book: &Book, sheet: u32, index: usize) {
    use super::{INK, PAPER, grid_style::resolve_color, workspace_ui::CHROME_LINE};
    let Some(format) = book
        .get_dxf_for_conditional_formatting(sheet, index)
        .ok()
        .flatten()
    else {
        return;
    };
    let theme = &book.workbook.theme;
    let fill = format
        .fill
        .as_ref()
        .map_or(PAPER, |fill| resolve_color(&fill.color, theme, PAPER));
    let text = format
        .font
        .as_ref()
        .map_or(INK, |font| resolve_color(&font.color, theme, INK));
    let (rect, response) = ui.allocate_exact_size(egui::vec2(40., 23.), egui::Sense::hover());
    ui.painter().rect(
        rect,
        3.,
        fill,
        egui::Stroke::new(1_f32, CHROME_LINE),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Aa",
        egui::FontId::proportional(12.),
        text,
    );
    response.on_hover_text("Amostra do realce");
}

fn rule_description(rule: &CfRule) -> String {
    match rule {
        CfRule::CellIs {
            operator,
            formula,
            formula2,
            ..
        } => {
            let label = operator_label(operator);
            match formula2 {
                Some(second) => format!("{label} {formula} e {second}"),
                None => format!("{label} {formula}"),
            }
        }
        CfRule::Formula { formula, .. } => format!("Fórmula {formula}"),
        CfRule::ColorScale { .. } => "Escala de cores".into(),
        CfRule::DataBar { .. } => "Barras de dados".into(),
        CfRule::IconSet { .. } | CfRule::IconRating { .. } => "Conjunto de ícones".into(),
        CfRule::DuplicateValues { .. } => "Valores duplicados".into(),
        CfRule::UniqueValues { .. } => "Valores exclusivos".into(),
        CfRule::Text { value, .. } => format!("Regra de texto · {value}"),
        CfRule::TimePeriod { .. } => "Período de datas".into(),
        CfRule::Blanks { .. } => "Células em branco".into(),
        CfRule::NotBlanks { .. } => "Células preenchidas".into(),
        CfRule::Errors { .. } => "Células com erros".into(),
        CfRule::NoErrors { .. } => "Células sem erros".into(),
        CfRule::AboveAverage { .. } => "Acima da média".into(),
        CfRule::BelowAverage { .. } => "Abaixo da média".into(),
        CfRule::Top10 { rank, percent, .. } => {
            format!("{rank}{} maiores", if *percent { "%" } else { "" })
        }
        CfRule::Bottom10 { rank, percent, .. } => {
            format!("{rank}{} menores", if *percent { "%" } else { "" })
        }
    }
}
