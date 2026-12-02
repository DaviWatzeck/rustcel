use crate::{
    ACCENT, ACCENT_BG, INK,
    workspace_ui::{CHROME, CHROME_LINE},
};
use eframe::egui::{self, Color32, Key, RichText, ScrollArea, TextEdit, Vec2};
use ironcalc::base::expressions::utils::number_to_column;
use rustcel::book::{
    Book, GridRange, SearchAddress, SearchIn, SearchOrder, SearchQuery, SearchScope,
};

const RESULT_ROW_HEIGHT: f32 = 23.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Sheet,
    Selection,
    Workbook,
}

#[derive(Clone, Copy)]
pub(crate) enum SearchIntent {
    List,
    Next,
    Previous,
    ReplaceOne,
}

pub(crate) enum SearchAction {
    Find(SearchIntent),
    ReplaceAll,
    GoTo(SearchAddress),
    Close,
}

pub(crate) struct FindDialog {
    pub query: SearchQuery,
    pub replacement: String,
    pub results: Option<Vec<SearchAddress>>,
    pub selected: Option<SearchAddress>,
    pub status: String,
    pub replacing: bool,
    sheet: u32,
    selection: GridRange,
    scope: Scope,
    focus: bool,
    reset_results_scroll: bool,
}

impl FindDialog {
    pub(crate) fn new(sheet: u32, selection: GridRange, replacing: bool) -> Self {
        let single = selection.top == selection.bottom && selection.left == selection.right;
        Self {
            query: SearchQuery::default(),
            replacement: String::new(),
            results: None,
            selected: None,
            status: String::new(),
            replacing,
            sheet,
            selection,
            scope: if single {
                Scope::Sheet
            } else {
                Scope::Selection
            },
            focus: true,
            reset_results_scroll: true,
        }
    }

    pub(crate) fn scope(&self) -> SearchScope {
        match self.scope {
            Scope::Sheet => SearchScope::Sheet(self.sheet),
            Scope::Selection => SearchScope::Selection(self.sheet, self.selection),
            Scope::Workbook => SearchScope::Workbook,
        }
    }

    pub(crate) fn change_mode(&mut self, replacing: bool) {
        if self.replacing != replacing {
            self.replacing = replacing;
            self.invalidate();
        }
        self.focus = true;
    }

    pub(crate) fn invalidate(&mut self) {
        self.results = None;
        self.selected = None;
        self.status.clear();
        self.reset_results_scroll = true;
    }

    pub(crate) fn next(&self, from: SearchAddress, backwards: bool) -> Option<SearchAddress> {
        let rows = self.results.as_ref()?;
        let order = self.query.order;
        let from = order.key(from);
        let index = if backwards {
            rows.partition_point(|address| order.key(*address) < from)
                .checked_sub(1)
                .unwrap_or_else(|| rows.len().saturating_sub(1))
        } else {
            let after = rows.partition_point(|address| order.key(*address) <= from);
            if after == rows.len() { 0 } else { after }
        };
        rows.get(index).copied()
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        book: Option<&Book>,
        ready: bool,
        editable: bool,
    ) -> Option<SearchAction> {
        let before = self.query.clone();
        let before_scope = self.scope;
        let mode = self.replacing;
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("find_dialog"))
            .backdrop_color(Color32::from_black_alpha(26))
            .area(
                egui::Modal::default_area(egui::Id::new("find_dialog"))
                    .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-30., 100.)),
            )
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 60.).clamp(340., 500.));
                ui.heading(if mode {
                    "Localizar e substituir"
                } else {
                    "Localizar"
                });
                ui.add_enabled_ui(ready, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Localizar");
                        let field =
                            ui.add(TextEdit::singleline(&mut self.query.text).desired_width(255.));
                        if ui.is_visible() && std::mem::take(&mut self.focus) {
                            field.request_focus();
                        }
                        if field.lost_focus()
                            && !self.query.text.is_empty()
                            && ui.input(|input| input.key_pressed(Key::Enter))
                        {
                            action = Some(SearchAction::Find(SearchIntent::Next));
                        }
                    });
                    if mode {
                        ui.horizontal(|ui| {
                            ui.label("Substituir por");
                            ui.add(TextEdit::singleline(&mut self.replacement).desired_width(230.));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label("Em");
                        egui::ComboBox::from_id_salt("find_scope")
                            .selected_text(match self.scope {
                                Scope::Sheet => "Aba",
                                Scope::Selection => "Seleção",
                                Scope::Workbook => "Pasta inteira",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.scope, Scope::Sheet, "Aba");
                                ui.selectable_value(&mut self.scope, Scope::Selection, "Seleção");
                                ui.selectable_value(
                                    &mut self.scope,
                                    Scope::Workbook,
                                    "Pasta inteira",
                                );
                            });
                        if !mode {
                            egui::ComboBox::from_id_salt("find_look")
                                .selected_text(match self.query.look_in {
                                    SearchIn::Formulas => "Fórmulas",
                                    SearchIn::Values => "Valores exibidos",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.query.look_in,
                                        SearchIn::Formulas,
                                        "Fórmulas",
                                    );
                                    ui.selectable_value(
                                        &mut self.query.look_in,
                                        SearchIn::Values,
                                        "Valores exibidos",
                                    );
                                });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Procurar por");
                        egui::ComboBox::from_id_salt("find_order")
                            .selected_text(match self.query.order {
                                SearchOrder::Rows => "Linhas",
                                SearchOrder::Columns => "Colunas",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.query.order,
                                    SearchOrder::Rows,
                                    "Linhas",
                                );
                                ui.selectable_value(
                                    &mut self.query.order,
                                    SearchOrder::Columns,
                                    "Colunas",
                                );
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.query.match_case, "Diferenciar maiúsculas");
                        ui.checkbox(&mut self.query.whole_cell, "Célula inteira");
                    });
                    ui.add_enabled_ui(!self.query.text.is_empty(), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Anterior").clicked() {
                                action = Some(SearchAction::Find(SearchIntent::Previous));
                            }
                            if ui.button("Próxima").clicked() {
                                action = Some(SearchAction::Find(SearchIntent::Next));
                            }
                            if ui.button("Localizar tudo").clicked() {
                                action = Some(SearchAction::Find(SearchIntent::List));
                            }
                        });
                        if mode {
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(editable, egui::Button::new("Substituir"))
                                    .clicked()
                                {
                                    action = Some(SearchAction::Find(SearchIntent::ReplaceOne));
                                }
                                if ui
                                    .add_enabled(
                                        editable,
                                        egui::Button::new(
                                            RichText::new("Substituir tudo").strong(),
                                        ),
                                    )
                                    .clicked()
                                {
                                    action = Some(SearchAction::ReplaceAll);
                                }
                            });
                        }
                    });
                });
                if self.query != before || self.scope != before_scope {
                    self.invalidate();
                }
                if !self.status.is_empty() {
                    ui.label(&self.status);
                }
                if let Some(results) = self.results.as_ref().filter(|results| !results.is_empty()) {
                    ui.separator();
                    let spacing = ui.spacing().item_spacing.y;
                    ui.spacing_mut().item_spacing.y = 1.;
                    let width = ui.available_width() - ui.spacing().scroll.allocated_width();
                    let widths = [width * 0.29, 74., width * 0.24, width * 0.47 - 74.];
                    let (header, _) = ui.allocate_exact_size(
                        Vec2::new(width, RESULT_ROW_HEIGHT),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(header, 2., CHROME);
                    result_columns(
                        ui,
                        header,
                        widths,
                        ["Planilha", "Célula", "Valor", "Fórmula"],
                        true,
                    );
                    let area = ScrollArea::vertical()
                        .id_salt("find_results")
                        .max_height(145.)
                        .auto_shrink([false, true]);
                    let area = if std::mem::take(&mut self.reset_results_scroll) {
                        area.vertical_scroll_offset(0.)
                    } else {
                        area
                    };
                    area.show_rows(ui, RESULT_ROW_HEIGHT, results.len(), |ui, indices| {
                        for address in &results[indices] {
                            let column = number_to_column(address.column).unwrap();
                            let name = book
                                .and_then(|book| {
                                    book.workbook.worksheets.get(address.sheet as usize)
                                })
                                .map_or("", |sheet| sheet.name.as_str());
                            let displayed = book
                                .and_then(|book| {
                                    book.get_formatted_cell_value(
                                        address.sheet,
                                        address.row,
                                        address.column,
                                    )
                                    .ok()
                                })
                                .unwrap_or_default();
                            let formula = book
                                .and_then(|book| {
                                    book.get_cell_formula(
                                        address.sheet,
                                        address.row,
                                        address.column,
                                    )
                                    .ok()
                                    .flatten()
                                })
                                .unwrap_or_default();
                            let cell = format!("{column}{}", address.row);
                            let sense = if ready {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let (rect, row) =
                                ui.allocate_exact_size(Vec2::new(width, RESULT_ROW_HEIGHT), sense);
                            row.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    ready,
                                    self.selected == Some(*address),
                                    format!("{name}!{cell} {displayed}"),
                                )
                            });
                            if self.selected == Some(*address) || row.hovered() {
                                ui.painter().rect_filled(rect, 2., ACCENT_BG);
                            }
                            if row.has_focus() {
                                ui.painter().rect_stroke(
                                    rect,
                                    2.,
                                    egui::Stroke::new(1_f32, ACCENT),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            result_columns(
                                ui,
                                rect,
                                widths,
                                [name, &cell, &displayed, &formula],
                                false,
                            );
                            if row.clicked() {
                                action = Some(SearchAction::GoTo(*address));
                            }
                        }
                    });
                    ui.spacing_mut().item_spacing.y = spacing;
                }
                if ui.button("Fechar").clicked() {
                    action = Some(SearchAction::Close);
                }
            });
        action.or_else(|| modal.should_close().then_some(SearchAction::Close))
    }
}

fn result_columns(
    ui: &mut egui::Ui,
    row: egui::Rect,
    widths: [f32; 4],
    labels: [&str; 4],
    heading: bool,
) {
    let mut x = row.left();
    for (index, (width, label)) in widths.into_iter().zip(labels).enumerate() {
        if index != 0 {
            ui.painter()
                .vline(x, row.y_range(), egui::Stroke::new(1_f32, CHROME_LINE));
        }
        let rect = egui::Rect::from_x_y_ranges((x + 6.)..=(x + width - 6.), row.y_range());
        let mut cell = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        cell.set_clip_rect(rect.intersect(ui.clip_rect()));
        let text = RichText::new(label.replace(char::is_control, " ")).color(INK);
        let text = if heading { text.strong() } else { text };
        cell.add(egui::Label::new(text).truncate().selectable(false));
        x += width;
    }
}
