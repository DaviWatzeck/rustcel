use super::{
    ACCENT, ACCENT_BG, App, Finished, INK, SortDirection, SortKey, grid_style,
    workspace_ui::{CHROME_LINE, Icon as WorkspaceIcon, MUTED, paint_icon},
};
use eframe::egui::{self, Align, Key, Layout, Modifiers, RichText, ScrollArea, TextEdit};
use ironcalc::base::{
    cf_types::{ExcelIcon, ExcelIconSet, Icon},
    expressions::utils::number_to_column,
};
use rustcel::{
    book::{FilterColors, FilterTarget, GridRange},
    filter::{ColorFilterKind, DateGroup, FilterSelection, IconFilter},
    filter_picker::{FilterPicker, FilterPickerRow, MONTHS},
};

const FILTER_VALUE_ROW_HEIGHT: f32 = 23.;

pub(super) struct PickerKeyboard {
    open: bool,
    // Zero is Select All. The following positions correspond to the displayed rows.
    row: usize,
    offset: f32,
}

impl Default for PickerKeyboard {
    fn default() -> Self {
        Self {
            open: true,
            row: 0,
            offset: 0.,
        }
    }
}

impl PickerKeyboard {
    fn handle(&mut self, key: Key, picker: &mut FilterPicker, page: usize) {
        let last = picker.rows().len();
        self.row = match key {
            Key::ArrowDown => (self.row + 1).min(last),
            Key::ArrowUp => self.row.saturating_sub(1),
            Key::PageDown => (self.row + page).min(last),
            Key::PageUp => self.row.saturating_sub(page),
            Key::Home => 0,
            Key::End => last,
            _ => self.row.min(last),
        };
        let Some(position) = self.row.checked_sub(1) else {
            if key == Key::Space {
                let (checked, total) = picker.counts();
                picker.set_matches(checked < total);
            }
            return;
        };
        match (key, picker.rows()[position].clone()) {
            (Key::Space, FilterPickerRow::Value(index)) => {
                picker.set_value(position, index, !picker.value_selected(position, index));
            }
            (Key::Space, FilterPickerRow::Period(group, span)) => {
                let checked = picker.period_count(span.clone()) < span.len();
                picker.set_period(group, span, checked);
            }
            (Key::ArrowLeft | Key::ArrowRight, FilterPickerRow::Period(group, _))
                if picker.expanded(group) != (key == Key::ArrowRight) =>
            {
                picker.toggle_expansion(group);
            }
            _ => {}
        }
    }
}

fn paint_keyboard_focus(ui: &egui::Ui, height: f32) {
    let rect = egui::Rect::from_min_size(
        ui.next_widget_position(),
        egui::vec2(ui.available_width(), height),
    );
    ui.painter().rect_filled(rect, 2., ACCENT_BG);
    ui.painter().rect_stroke(
        rect,
        2.,
        egui::Stroke::new(1_f32, ACCENT),
        egui::StrokeKind::Inside,
    );
}

pub(super) struct ColorFilterDialog {
    target: FilterTarget,
    options: FilterColors,
    mode: AppearanceMode,
    selected: Option<AppearanceChoice>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppearanceMode {
    Color(ColorFilterKind),
    Icon,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppearanceChoice {
    Color(Option<u32>),
    Icon(IconFilter),
}

fn icon_label(filter: IconFilter) -> String {
    let Some(index) = filter.index else {
        return "Sem ícone".to_owned();
    };
    let label = match filter.set {
        ExcelIconSet::Arrows3 => "3 setas coloridas",
        ExcelIconSet::Arrows3Gray => "3 setas cinza",
        ExcelIconSet::Arrows4 => "4 setas coloridas",
        ExcelIconSet::Arrows4Gray => "4 setas cinza",
        ExcelIconSet::Arrows5 => "5 setas coloridas",
        ExcelIconSet::Arrows5Gray => "5 setas cinza",
        ExcelIconSet::TrafficLights1 => "3 semáforos sem aro",
        ExcelIconSet::TrafficLights2 => "3 semáforos com aro",
        ExcelIconSet::TrafficLights4 => "4 semáforos",
        ExcelIconSet::Signs => "3 sinais",
        ExcelIconSet::RedToBlack => "Vermelho a preto",
        ExcelIconSet::Symbols => "3 símbolos com círculo",
        ExcelIconSet::Symbols2 => "3 símbolos sem círculo",
        ExcelIconSet::Flags => "3 bandeiras",
    };
    format!("{label} · {}/{}", index + 1, filter.set.count())
}

impl App {
    pub(super) fn open_color_filter(&mut self, ctx: &egui::Context, target: Option<FilterTarget>) {
        let Some(model) = self.model.take() else {
            return;
        };
        let (sheet, (row, column)) = (self.sheet, self.active);
        self.start(
            ctx.clone(),
            "Lendo cores e ícones da coluna…",
            move || {
                let result = target
                    .map_or_else(|| model.filter_target(sheet, row, column), Ok)
                    .and_then(|target| {
                        let options = model.list_filter_colors(&target)?;
                        let (mode, selected) = if let Some(icon) = options.active_icon {
                            (AppearanceMode::Icon, Some(AppearanceChoice::Icon(icon)))
                        } else {
                            options.active.map_or(
                                (AppearanceMode::Color(ColorFilterKind::Fill), None),
                                |(kind, color)| {
                                    (
                                        AppearanceMode::Color(kind),
                                        Some(AppearanceChoice::Color(color)),
                                    )
                                },
                            )
                        };
                        Ok(ColorFilterDialog {
                            target,
                            options,
                            mode,
                            selected,
                        })
                    });
                Finished::FilterColors(model, result)
            },
        );
    }

    pub(super) fn show_color_filter(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.color_filter else {
            return;
        };
        let mut cancel = false;
        let mut apply = false;
        let modal = egui::Modal::new(egui::Id::new("column_color_filter")).show(ctx, |ui| {
            let letter = number_to_column(dialog.target.column).unwrap();
            ui.set_width(264.);
            let heading = match dialog.mode {
                AppearanceMode::Color(_) => "Filtrar por cor",
                AppearanceMode::Icon => "Filtrar por ícone",
            };
            ui.heading(format!("{heading} · Coluna {letter}"));
            ui.horizontal(|ui| {
                for (mode, label) in [
                    (
                        AppearanceMode::Color(ColorFilterKind::Fill),
                        "Preenchimento",
                    ),
                    (AppearanceMode::Color(ColorFilterKind::Font), "Fonte"),
                    (AppearanceMode::Icon, "Ícone"),
                ] {
                    if ui.selectable_label(dialog.mode == mode, label).clicked()
                        && dialog.mode != mode
                    {
                        dialog.mode = mode;
                        dialog.selected = match mode {
                            AppearanceMode::Color(kind) => dialog
                                .options
                                .active
                                .filter(|(active, _)| *active == kind)
                                .map(|(_, color)| AppearanceChoice::Color(color)),
                            AppearanceMode::Icon => {
                                dialog.options.active_icon.map(AppearanceChoice::Icon)
                            }
                        };
                    }
                }
            });
            ui.separator();
            match dialog.mode {
                AppearanceMode::Icon => {
                    let icons = &dialog.options.icons;
                    if icons.is_empty() {
                        ui.label("Nenhum ícone disponível para este filtro.");
                    }
                    ScrollArea::vertical()
                        .id_salt("filter_icons")
                        .max_height(210.)
                        .auto_shrink([false, true])
                        .show_rows(ui, 24., icons.len(), |ui, rows| {
                            for &filter in &icons[rows] {
                                ui.horizontal(|ui| {
                                    let (sample, _) = ui.allocate_exact_size(
                                        egui::vec2(22., 16.),
                                        egui::Sense::hover(),
                                    );
                                    if let Some(index) = filter.index {
                                        let icon = ExcelIcon {
                                            set: filter.set,
                                            index,
                                        };
                                        let color = icon
                                            .rgb()
                                            .and_then(|rgb| egui::Color32::from_hex(rgb).ok())
                                            .unwrap_or(INK);
                                        grid_style::draw_icon(
                                            ui.painter(),
                                            &Icon::Excel(icon),
                                            sample.center(),
                                            13.,
                                            color,
                                        );
                                    }
                                    let choice = AppearanceChoice::Icon(filter);
                                    if ui
                                        .selectable_label(
                                            dialog.selected == Some(choice),
                                            icon_label(filter),
                                        )
                                        .clicked()
                                    {
                                        dialog.selected = Some(choice);
                                    }
                                });
                            }
                        });
                }
                AppearanceMode::Color(kind) => {
                    let colors = match kind {
                        ColorFilterKind::Fill => &dialog.options.fills,
                        ColorFilterKind::Font => &dialog.options.fonts,
                    };
                    let default_label = match kind {
                        ColorFilterKind::Fill => "Sem preenchimento",
                        ColorFilterKind::Font => "Automática",
                    };
                    if colors.is_empty() {
                        ui.label("Nenhuma cor disponível para os filtros atuais.");
                    }
                    ScrollArea::vertical()
                        .id_salt(("filter_colors", kind == ColorFilterKind::Fill))
                        .max_height(210.)
                        .auto_shrink([false, true])
                        .show_rows(ui, 24., colors.len(), |ui, rows| {
                            for &color in &colors[rows] {
                                ui.horizontal(|ui| {
                                    let (swatch, _) = ui.allocate_exact_size(
                                        egui::vec2(22., 16.),
                                        egui::Sense::hover(),
                                    );
                                    let rgb = color.map_or(egui::Color32::WHITE, |rgb| {
                                        egui::Color32::from_rgb(
                                            (rgb >> 16) as u8,
                                            (rgb >> 8) as u8,
                                            rgb as u8,
                                        )
                                    });
                                    ui.painter().rect(
                                        swatch,
                                        2.,
                                        rgb,
                                        egui::Stroke::new(1_f32, CHROME_LINE),
                                        egui::StrokeKind::Inside,
                                    );
                                    let label = color.map_or_else(
                                        || default_label.to_owned(),
                                        |rgb| format!("#{rgb:06X}"),
                                    );
                                    if ui
                                        .selectable_label(
                                            dialog.selected == Some(AppearanceChoice::Color(color)),
                                            label,
                                        )
                                        .clicked()
                                    {
                                        dialog.selected = Some(AppearanceChoice::Color(color));
                                    }
                                });
                            }
                        });
                }
            }
            ui.separator();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                apply = ui
                    .add_enabled(
                        dialog.selected.is_some(),
                        egui::Button::new(RichText::new("Aplicar filtro").strong()).fill(ACCENT_BG),
                    )
                    .clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if cancel || modal.should_close() {
            self.color_filter = None;
        } else if apply && let Some(choice) = dialog.selected {
            let dialog = self.color_filter.take().unwrap();
            if let Some(mut model) = self.model.take() {
                self.start(ctx.clone(), "Aplicando filtro…", move || {
                    let result = match (dialog.mode, choice) {
                        (AppearanceMode::Color(kind), AppearanceChoice::Color(color)) => {
                            model.edit_color_filter(dialog.target, kind, color)
                        }
                        (AppearanceMode::Icon, AppearanceChoice::Icon(icon)) => {
                            model.edit_icon_filter(dialog.target, icon)
                        }
                        _ => unreachable!("filter choice follows the selected mode"),
                    };
                    Finished::Filtered(model, result)
                });
            }
        }
    }

    pub(super) fn show_filter_picker(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<(egui::Rect, egui::LayerId)>,
    ) {
        if let Some(pane) = &mut self.picker {
            if pane.was_anchored && anchor.is_none() {
                self.picker = None;
                return;
            }
            let anchored = anchor.is_some();
            pane.was_anchored |= anchored;
            let picker = &mut pane.picker;
            let keyboard = &mut pane.keyboard;
            let header_label = &pane.header_label;
            let width = if anchored { 318. } else { 370. };
            let list_height = anchor.map_or(245., |(rect, _)| {
                let screen = ctx.content_rect();
                // Leave room for commands, search, the optional merge checkbox and the footer.
                (f32::max(screen.bottom() - rect.bottom(), rect.top() - screen.top()) - 242.)
                    .clamp(32., 220.)
            });
            let mut apply = false;
            let mut clear_column = false;
            let mut cancel = false;
            let mut sort = None;
            let mut conditions = false;
            let mut colors = false;
            let content = |ui: &mut egui::Ui| {
                ui.set_width(width);
                let letter = number_to_column(picker.target.column).unwrap();
                if anchored {
                    let heading = if header_label.trim().is_empty() {
                        format!("Filtrar coluna {letter}")
                    } else {
                        format!("{letter} · {header_label}")
                    };
                    ui.add(egui::Label::new(RichText::new(&heading).heading()).truncate())
                        .on_hover_text(heading);
                    ui.horizontal(|ui| {
                        for (label, direction) in [
                            ("Ordem crescente", SortDirection::Ascending),
                            ("Ordem decrescente", SortDirection::Descending),
                        ] {
                            if ui.button(label).clicked() {
                                sort = Some(direction);
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        conditions = ui.button("Condições…").clicked();
                        colors = ui.button("Filtrar por cor…").clicked();
                        clear_column = ui
                            .add_enabled(picker.had_criterion, egui::Button::new("Limpar filtro"))
                            .on_hover_text("Limpar filtro desta coluna")
                            .clicked();
                    });
                    ui.separator();
                } else {
                    ui.heading(format!("Filtrar coluna {letter}"));
                }
                if !anchored && self.filter.is_some() {
                    ui.label("A seleção combina com os filtros das outras colunas.");
                }
                let search_id = ui.make_persistent_id("filter_value_search");
                let list_id = ui.make_persistent_id("filter_keyboard_values");
                if ui.is_visible() && std::mem::take(&mut keyboard.open) {
                    ui.memory_mut(|memory| memory.request_focus(search_id));
                }
                let row_height = FILTER_VALUE_ROW_HEIGHT.max(ui.spacing().interact_size.y);
                let row_stride = row_height + ui.spacing().item_spacing.y;
                let to_list = !picker.rows().is_empty()
                    && ui.memory(|memory| memory.has_focus(search_id))
                    && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown));
                if to_list {
                    keyboard.row = 0;
                    ui.memory_mut(|memory| memory.request_focus(list_id));
                }
                let list_focused = ui.memory(|memory| memory.has_focus(list_id));
                let key = if list_focused && !picker.rows().is_empty() {
                    ui.input_mut(|input| {
                        [
                            Key::ArrowDown,
                            Key::ArrowUp,
                            Key::PageDown,
                            Key::PageUp,
                            Key::Home,
                            Key::End,
                            Key::ArrowLeft,
                            Key::ArrowRight,
                            Key::Space,
                            Key::Enter,
                        ]
                        .into_iter()
                        .find(|&key| input.consume_key(Modifiers::NONE, key))
                    })
                } else {
                    None
                };
                if let Some(key) = key {
                    keyboard.handle(key, picker, (list_height / row_stride).max(1.) as usize);
                }
                let search = ui.add(
                    TextEdit::singleline(&mut picker.search)
                        .id(search_id)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin {
                            left: 27,
                            ..egui::Margin::symmetric(5, 4)
                        })
                        .hint_text("Buscar valores"),
                );
                paint_icon(
                    ui.painter(),
                    egui::pos2(search.rect.left() + 14., search.rect.center().y),
                    WorkspaceIcon::Search,
                    MUTED,
                );
                if search.changed() {
                    picker.change_search();
                    keyboard.row = 0;
                    keyboard.offset = 0.;
                }
                let (checked, total) = picker.counts();
                let select_all_label = if picker.search.is_empty() {
                    "Selecionar tudo"
                } else {
                    "Selecionar todos os resultados"
                };
                let mut all_checked = total != 0 && checked == total;
                if list_focused && keyboard.row == 0 {
                    paint_keyboard_focus(ui, ui.spacing().interact_size.y);
                }
                let all = ui.add_enabled(
                    total != 0,
                    egui::Checkbox::new(&mut all_checked, select_all_label)
                        .indeterminate(checked != 0 && checked < total),
                );
                if all.changed() {
                    picker.set_matches(all_checked);
                }
                if picker.can_add_to_filter() {
                    ui.add_enabled(
                        total != 0,
                        egui::Checkbox::new(
                            &mut picker.add_to_filter,
                            "Adicionar resultados ao filtro atual",
                        ),
                    );
                }
                ui.separator();
                if total == 0 {
                    ui.label("Nenhum valor corresponde à busca.");
                } else {
                    let mut toggle = None;
                    let mut scroll = ScrollArea::vertical()
                        .id_salt(("filter_result_values", &picker.search))
                        .max_height(list_height)
                        .auto_shrink([false, true]);
                    if list_focused && (to_list || key.is_some()) {
                        let offset = keyboard.row.checked_sub(1).map_or(0., |position| {
                            let top = position as f32 * row_stride;
                            let bottom = (top + row_height - list_height).max(0.);
                            keyboard.offset.clamp(bottom.min(top), top)
                        });
                        scroll = scroll.vertical_scroll_offset(offset);
                    }
                    let list =
                        scroll.show_rows(ui, row_height, picker.rows().len(), |ui, indices| {
                            for position in indices {
                                if list_focused && keyboard.row == position + 1 {
                                    paint_keyboard_focus(ui, row_height);
                                }
                                let index = match picker.rows()[position].clone() {
                                    FilterPickerRow::Value(index) => index,
                                    FilterPickerRow::Period(group, span) => {
                                        let marked = picker.period_count(span.clone());
                                        let mut checked = marked == span.len();
                                        let label = match group {
                                            DateGroup::Year(year) => year.to_string(),
                                            DateGroup::Month(_, month) => {
                                                MONTHS[(month - 1) as usize].to_owned()
                                            }
                                            DateGroup::Day(_) => unreachable!(),
                                        };
                                        ui.horizontal(|ui| {
                                            ui.set_min_height(row_height);
                                            if matches!(group, DateGroup::Month(..)) {
                                                ui.add_space(16.);
                                            }
                                            let expanded = picker.expanded(group);
                                            let arrow = if expanded { "-" } else { "+" };
                                            if ui
                                                .small_button(arrow)
                                                .on_hover_text(if expanded {
                                                    "Recolher"
                                                } else {
                                                    "Expandir"
                                                })
                                                .clicked()
                                            {
                                                toggle = Some(group);
                                            }
                                            if ui
                                                .add(
                                                    egui::Checkbox::new(&mut checked, label)
                                                        .indeterminate(
                                                            marked != 0 && marked != span.len(),
                                                        ),
                                                )
                                                .changed()
                                            {
                                                picker.set_period(group, span, checked);
                                            }
                                        });
                                        continue;
                                    }
                                };
                                let item = &picker.values[index];
                                let label = if item.label.is_empty() {
                                    "(Vazias)"
                                } else {
                                    &item.label
                                };
                                let mut selected = picker.value_selected(position, index);
                                let changed = ui
                                    .horizontal(|ui| {
                                        if item.date.is_some() && picker.search.is_empty() {
                                            ui.add_space(39.);
                                        }
                                        let changed = ui
                                            .allocate_ui_with_layout(
                                                egui::vec2(
                                                    (ui.available_width() - 48.).max(30.),
                                                    row_height,
                                                ),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.style_mut().wrap_mode =
                                                        Some(egui::TextWrapMode::Truncate);
                                                    ui.checkbox(&mut selected, label)
                                                        .on_hover_text(label)
                                                        .changed()
                                                },
                                            )
                                            .inner;
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(item.count.to_string())
                                                        .small()
                                                        .color(INK),
                                                );
                                            },
                                        );
                                        changed
                                    })
                                    .inner;
                                if changed {
                                    picker.set_value(position, index, selected);
                                }
                            }
                        });
                    keyboard.offset = list.state.offset.y;
                    let response = ui.interact(
                        all.rect.union(list.inner_rect),
                        list_id,
                        egui::Sense::focusable_noninteractive(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Other,
                            true,
                            "Valores do filtro. Use as setas para navegar e Espaço para marcar.",
                        )
                    });
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            list_id,
                            egui::EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                ..Default::default()
                            },
                        );
                    });
                    if let Some(group) = toggle {
                        picker.toggle_expansion(group);
                    }
                }
                ui.separator();
                if !anchored && picker.had_criterion {
                    clear_column = ui.button("Limpar filtro desta coluna").clicked();
                }
                let (checked, total) = picker.counts();
                ui.horizontal(|ui| {
                    ui.label(format!("{checked} de {total} valores"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        apply = ui
                            .add_enabled(
                                picker.can_apply(),
                                egui::Button::new(RichText::new("Aplicar filtro").strong())
                                    .fill(ACCENT_BG),
                            )
                            .clicked();
                        cancel = ui.button("Cancelar").clicked();
                    });
                });
                apply |= picker.can_apply()
                    && (key == Some(Key::Enter)
                        || search.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)));
            };
            let dismissed = if let Some((rect, layer)) = anchor {
                let mut open = true;
                egui::Popup::new(
                    egui::Id::new("column_filter_popup"),
                    ctx.clone(),
                    rect,
                    layer,
                )
                .open_bool(&mut open)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .width(width)
                .gap(3.)
                .align(egui::RectAlign::BOTTOM_END)
                .align_alternatives(&[
                    egui::RectAlign::BOTTOM_START,
                    egui::RectAlign::TOP_END,
                    egui::RectAlign::TOP_START,
                ])
                .show(content);
                !open
            } else {
                egui::Modal::new(egui::Id::new("filter_values"))
                    .show(ctx, content)
                    .should_close()
            };
            if let Some(direction) = sort {
                let pane = self.picker.take().unwrap();
                let cell = pane.header.expect("header for quick sort");
                let selected = GridRange::between(cell, cell);
                if let Some(model) = self.model.as_ref() {
                    match model.sort_target(pane.picker.target.sheet, selected, cell) {
                        Ok(target) => self.apply_sort(
                            ctx,
                            target,
                            SortKey {
                                column: cell.1,
                                direction,
                            },
                            None,
                        ),
                        Err(error) => self.status = error,
                    }
                }
            } else if conditions {
                self.picker = None;
                self.open_condition_dialog();
            } else if colors {
                let target = self.picker.take().unwrap().picker.target;
                self.open_color_filter(ctx, Some(target));
            } else if clear_column {
                let target = self.picker.take().unwrap().picker.target;
                self.apply_filter(ctx, target, FilterSelection::default());
            } else if apply {
                let (target, choices) = self.picker.take().unwrap().picker.into_choices();
                self.apply_filter(ctx, target, choices);
            } else if cancel || dismissed {
                self.picker = None;
            }
        }
    }
}
