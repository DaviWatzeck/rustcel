use super::{
    ACCENT, ACCENT_BG, App, BookSource, FillDirection, HeaderCommand, INK, PAPER, Stroke,
    StructureAction, StructureAxis, TabRequest, TotalsDialog, format_ui, go_to, grid_style,
};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, RichText, ScrollArea, Sense, Vec2};
use ironcalc::base::{
    expressions::utils::number_to_column,
    types::{Color, Font, HorizontalAlignment, SheetState, Theme},
};
use rustcel::book::{
    CellBorders, DecimalPlaces, Dimension, FormatPatch, GridRange, MAX_ZOOM, MIN_ZOOM, MergeAction,
    NumberFormat, NumberPreset, OutlineAction, OutlineAxis, PageBreakAction, SpecialSelection,
    TextOrientation,
};

const BRAND: Color32 = Color32::from_rgb(26, 87, 61);
pub(super) const MUTED: Color32 = Color32::from_gray(77);
pub(super) const CHROME_LINE: Color32 = Color32::from_rgb(204, 205, 199);
pub(super) const HEADER: Color32 = Color32::from_gray(237);
pub(super) const CHROME: Color32 = Color32::from_rgb(231, 232, 225);
pub(super) const SCROLL_THUMB: Color32 = Color32::from_gray(114);
const SCROLL_TRACK: Color32 = Color32::from_rgb(246, 246, 243);
const RIBBON: Color32 = Color32::WHITE;
const RIBBON_SEPARATOR: Color32 = Color32::from_gray(214);
const DISABLED_INK: Color32 = Color32::from_gray(146);
const DELETE_INK: Color32 = Color32::from_rgb(166, 52, 50);
const RIBBON_HEIGHT: f32 = 99.;
const COMPACT_RIBBON_HEIGHT: f32 = 79.;
pub(super) const TABLE_HEADER: Color32 = Color32::from_rgb(225, 238, 229);
pub(super) const TABLE_STRIPE: Color32 = Color32::from_rgb(245, 249, 245);
pub(super) const CUSTOM_WINDOW_CHROME: bool = cfg!(windows);

use ironcalc::base::outline::{AxisOutline, OutlineGroup, WorksheetOutline};

pub(super) struct OutlineGutter<'a> {
    axis: OutlineAxis,
    list: &'a AxisOutline,
    after: bool,
    depth: u8,
}

impl<'a> OutlineGutter<'a> {
    const SLOT: f32 = 17.;

    pub(super) fn new(outline: &'a WorksheetOutline, axis: OutlineAxis, headings: bool) -> Self {
        let list = axis.list(outline);
        Self {
            axis,
            list,
            after: axis.summary_after(outline),
            depth: if headings && outline.show_symbols {
                list.max_depth()
            } else {
                0
            },
        }
    }

    pub(super) fn size(&self) -> f32 {
        Self::SLOT * f32::from(self.depth)
    }

    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        index: i32,
        length: f32,
        enabled: bool,
    ) -> Option<OutlineGroup> {
        let rows = self.axis == OutlineAxis::Rows;
        let size = if rows {
            Vec2::new(self.size(), length)
        } else {
            Vec2::new(length, self.size())
        };
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 0., HEADER);
        let mut click = None;
        for depth in 1..=self.depth {
            let lane = (f32::from(depth) - 0.5) * Self::SLOT;
            let group = self.list.group_near(index, depth, self.after);
            let center = if rows {
                egui::pos2(rect.left() + lane, rect.center().y)
            } else {
                egui::pos2(rect.center().x, rect.top() + lane)
            };
            let Some(group) = group else { continue };
            if group.summary(self.after) == index {
                let button_size = length.min(13.);
                if button_size < 7. {
                    continue;
                }
                let button = egui::Rect::from_center_size(center, Vec2::splat(button_size));
                let id = ui.id().with(("outline", rows, index, depth));
                let label = if group.collapsed {
                    "Expandir grupo"
                } else {
                    "Recolher grupo"
                };
                let response = ui.interact(
                    button,
                    id,
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let fill = if response.hovered() && enabled {
                    ACCENT_BG
                } else {
                    PAPER
                };
                let painter = ui.painter();
                painter.rect(
                    button,
                    2.,
                    fill,
                    Stroke::new(1.0_f32, MUTED),
                    egui::StrokeKind::Inside,
                );
                let half = button_size * 0.24;
                painter.hline(
                    center.x - half..=center.x + half,
                    center.y,
                    Stroke::new(1.0_f32, ACCENT),
                );
                if group.collapsed {
                    painter.vline(
                        center.x,
                        center.y - half..=center.y + half,
                        Stroke::new(1.0_f32, ACCENT),
                    );
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label)
                });
                if response
                    .on_hover_text(format!("{label} · nível {}", depth + 1))
                    .clicked()
                    && enabled
                {
                    click = Some(group);
                }
            } else {
                let stroke = Stroke::new(1.0_f32, MUTED);
                if rows {
                    ui.painter().vline(center.x, rect.y_range(), stroke);
                } else {
                    ui.painter().hline(rect.x_range(), center.y, stroke);
                }
            }
        }
        click
    }
}

fn tab_color_menu(
    ui: &mut egui::Ui,
    sheet: u32,
    current: &Color,
    theme: &Theme,
) -> Option<TabRequest> {
    let mut request = None;
    ui.menu_button("Cor da Guia", |ui| {
        let mut swatch = |ui: &mut egui::Ui, color: Color, name: &str| {
            let selected = &color == current;
            let fill = grid_style::resolve_color(&color, theme, Color32::WHITE);
            let stroke = if selected {
                Stroke::new(2_f32, ACCENT)
            } else {
                Stroke::new(1_f32, CHROME_LINE)
            };
            let button = egui::Button::new("")
                .fill(fill)
                .stroke(stroke)
                .min_size(Vec2::splat(22.));
            let response = ui.add(button);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, name)
            });
            if response.on_hover_text(name).clicked() {
                request = Some(TabRequest::Color(sheet, color));
                ui.close();
            }
        };
        ui.label("Cores do tema");
        ui.horizontal(|ui| {
            for index in 4..=9 {
                swatch(
                    ui,
                    Color::Theme(index, 0.),
                    &format!("Destaque {}", index - 3),
                );
            }
        });
        ui.label("Cores padrão");
        ui.horizontal(|ui| {
            for (name, hex) in [
                ("Vermelho", "#CA3739"),
                ("Laranja", "#EB7B35"),
                ("Amarelo", "#FFCF40"),
                ("Verde", "#36A168"),
                ("Azul", "#387BC2"),
                ("Roxo", "#8255B8"),
            ] {
                swatch(ui, Color::Rgb(hex.into()), name);
            }
        });
        ui.separator();
        if ui.button("Mais cores…").clicked() {
            request = Some(TabRequest::CustomColor(sheet));
            ui.close();
        }
        if ui.selectable_label(current.is_none(), "Sem cor").clicked() {
            request = Some(TabRequest::Color(sheet, Color::None));
            ui.close();
        }
    });
    request
}

pub(super) fn show_workbook_opening(
    ui: &mut egui::Ui,
    filename: &str,
    progress: rustcel::book::OpenProgress,
    elapsed_seconds: u64,
) {
    show_workbook_progress(
        ui,
        "Abrindo pasta de trabalho",
        filename,
        progress.stage,
        &format!("{}%", progress.percent),
        f32::from(progress.percent.min(100)) / 100.,
        elapsed_seconds,
    );
}

pub(super) fn show_workbook_saving(
    ui: &mut egui::Ui,
    filename: &str,
    progress: rustcel::book::SaveProgress,
    elapsed_seconds: u64,
) {
    use rustcel::book::SaveProgress;
    let (stage, count, fraction) = match progress {
        SaveProgress::Preparing => ("Preparando a gravação", String::new(), 0.),
        SaveProgress::Recalculating => ("Recalculando fórmulas", String::new(), 0.),
        SaveProgress::Writing { completed, total } => {
            let stage = if completed < total {
                "Processando as abas"
            } else {
                "Finalizando o pacote XLSX"
            };
            (
                stage,
                format!("{completed} de {total}"),
                completed as f32 / total.max(1) as f32,
            )
        }
        SaveProgress::Persisting => ("Gravando o arquivo no disco", String::new(), 1.),
    };
    show_workbook_progress(
        ui,
        "Salvando pasta de trabalho",
        filename,
        stage,
        &count,
        fraction,
        elapsed_seconds,
    );
}

fn show_workbook_progress(
    ui: &mut egui::Ui,
    title: &str,
    filename: &str,
    stage: &str,
    count: &str,
    fraction: f32,
    elapsed_seconds: u64,
) {
    const CANVAS: Color32 = Color32::from_rgb(244, 247, 245);
    const PANEL_BORDER: Color32 = Color32::from_rgb(213, 224, 217);
    let canvas = ui.max_rect();
    ui.painter().rect_filled(canvas, 0., CANVAS);
    let width = (canvas.width() - 24.).clamp(0., 474.);
    let height = 184.;
    let panel = egui::Rect::from_center_size(canvas.center(), Vec2::new(width, height));
    ui.painter().rect(
        panel,
        CornerRadius::same(10),
        Color32::WHITE,
        Stroke::new(1.0_f32, PANEL_BORDER),
        egui::StrokeKind::Inside,
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(panel.shrink(22.))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(12., 3.);
            ui.horizontal(|ui| {
                let (tile, _) = ui.allocate_exact_size(Vec2::splat(43.), Sense::hover());
                ui.painter()
                    .rect_filled(tile, CornerRadius::same(8), ACCENT_BG);
                paint_icon_sized(ui.painter(), tile.center(), Icon::Grid, ACCENT, 1.4);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(title).size(19.).strong().color(INK))
                            .truncate(),
                    );
                    ui.add(egui::Label::new(RichText::new(filename).color(MUTED)).truncate())
                        .on_hover_text(filename);
                });
            });
            ui.add_space(14.);
            ui.horizontal(|ui| {
                let count_width = ui
                    .painter()
                    .layout_no_wrap(count.to_owned(), grid_style::bold_font(17.), ACCENT)
                    .size()
                    .x;
                let label_width = (ui.available_width() - (count_width + 19.).max(62.)).max(0.);
                ui.allocate_ui_with_layout(
                    Vec2::new(label_width, 19.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(label_width);
                        ui.add(
                            egui::Label::new(RichText::new(stage).size(13.).color(INK)).truncate(),
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(count).size(17.).strong().color(ACCENT));
                });
            });
            ui.add_space(3.);
            let (track, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 7.), Sense::hover());
            ui.painter()
                .rect_filled(track, CornerRadius::same(4), ACCENT_BG);
            if fraction > 0. {
                let filled = egui::Rect::from_min_size(
                    track.min,
                    Vec2::new(track.width() * fraction, track.height()),
                );
                ui.painter()
                    .rect_filled(filled, CornerRadius::same(4), ACCENT);
            }
            ui.add_space(11.);
            ui.label(
                RichText::new(format!("Tempo decorrido · {elapsed_seconds} s"))
                    .size(12.)
                    .color(MUTED),
            );
        },
    );
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Commands {
    #[default]
    Planilha,
    Inserir,
    Pagina,
    Formulas,
    Dados,
    Exibicao,
}

impl Commands {
    pub(super) const SECTIONS: [(Self, &'static str); 6] = [
        (Self::Planilha, "Página Inicial"),
        (Self::Inserir, "Inserir"),
        (Self::Pagina, "Layout da Página"),
        (Self::Formulas, "Fórmulas"),
        (Self::Dados, "Dados"),
        (Self::Exibicao, "Exibir"),
    ];
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Ribbon {
    #[default]
    Expanded,
    Collapsed,
    Temporary,
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    New,
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    Search,
    Accept,
    Cancel,
    Up,
    Down,
    Minimize,
    Maximize,
    Restore,
    AlignLeft,
    AlignCenter,
    AlignRight,
    TextOrientation,
    Merge,
    Zoom100,
    ZoomSelection,
    FreezePanes,
    Clipboard,
    Copy,
    Grid,
    PageBreakView,
    Sort,
    Delete,
    Function,
    Formula,
    TraceIn,
    TraceOut,
    TraceRemove,
    Names,
    Filter,
    Filtered,
    ClearFilter,
    Fill,
    GoTo,
    Rows,
    Columns,
    Print,
    Totals,
    Borders,
    Paint,
    CellStyles,
    Conditional,
    Validation,
    TextColumns,
    Consolidate,
    WhatIf,
    RemoveDuplicates,
    DecimalsMore,
    DecimalsLess,
    FontMore,
    FontLess,
}

pub(super) fn icon_button(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
) -> egui::Response {
    flat_icon(ui, enabled, icon, label, Vec2::new(25., 24.))
}

pub(super) fn filter_area_label(name: &str, range: GridRange) -> String {
    let address = filter_range_address(range);
    format!("{name} · {address}")
}

pub(super) fn filter_range_address(range: GridRange) -> String {
    let left = number_to_column(range.left).unwrap();
    let right = number_to_column(range.right).unwrap();
    format!("{left}{}:{right}{}", range.top, range.bottom)
}

pub(super) fn flat_icon(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    size: Vec2,
) -> egui::Response {
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .min_size(size)
                .frame_when_inactive(false),
        )
        .on_hover_text(label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let color = if ui.is_enabled() && enabled {
        ui.style().interact(&response).fg_stroke.color
    } else {
        DISABLED_INK
    };
    paint_icon(
        &ui.painter_at(response.rect),
        response.rect.center(),
        icon,
        color,
    );
    response
}

fn inline_action(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    framed: bool,
) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let width = (galley.size().x + 33.).max(ui.spacing().interact_size.x);
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .min_size(Vec2::new(width, 25.))
            .frame_when_inactive(framed),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let painter = ui.painter_at(response.rect);
    let center = egui::pos2(response.rect.left() + 13., response.rect.center().y);
    let color = match (response.enabled(), icon) {
        (true, Icon::Delete) => DELETE_INK,
        (true, Icon::Filter | Icon::Filtered) => ACCENT,
        (true, _) => ui.style().interact(&response).fg_stroke.color,
        (false, _) => MUTED,
    };
    paint_icon(&painter, center, icon, color);
    let position = egui::pos2(center.x + 12., center.y - galley.size().y / 2.);
    painter.galley(
        position,
        galley,
        if response.enabled() { INK } else { MUTED },
    );
    response
}

pub(super) fn filter_menu_item(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    inline_action(
        ui,
        enabled,
        Icon::Filter,
        "Filtrar pelo valor desta célula",
        false,
    )
}

pub(super) fn copy_visible_menu_item(ui: &mut egui::Ui) -> egui::Response {
    inline_action(
        ui,
        true,
        Icon::Copy,
        "Copiar somente células visíveis",
        false,
    )
}

pub(super) fn delete_menu_item(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = 207.;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::from_rgb(251, 239, 237);
        ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
        ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(247, 219, 215);
        ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
        inline_action(ui, enabled, Icon::Delete, "Excluir linhas visíveis", true)
    })
    .inner
}

pub(super) fn header_menu(
    header: &egui::Response,
    sheet_id: u32,
    dimension: Dimension,
    selection: GridRange,
    filtered_rows: impl FnOnce(i32, i32) -> bool,
    hidden_span: impl FnOnce(i32, i32) -> Option<(i32, i32)>,
) -> Option<HeaderCommand> {
    // Physical coordinates keep the target stable when virtual rows are redrawn.
    let id = egui::Id::new(("sheet_header_menu", sheet_id, dimension));
    let opened = header.secondary_clicked();
    if !opened && !egui::Popup::is_id_open(&header.ctx, id) {
        return None;
    }
    let (axis, clicked, selected_first, selected_last, sizing_label, sizing_icon) = match dimension
    {
        Dimension::Row(row) => (
            StructureAxis::Rows,
            row,
            selection.top,
            selection.bottom,
            "Altura da linha…",
            Icon::Rows,
        ),
        Dimension::Column(column) => (
            StructureAxis::Columns,
            column,
            selection.left,
            selection.right,
            "Largura da coluna…",
            Icon::Columns,
        ),
    };
    let target = egui::Id::new("sheet_header_menu_target");
    let (first, last) = if opened {
        let span = if (selected_first..=selected_last).contains(&clicked) {
            (selected_first, selected_last)
        } else {
            (clicked, clicked)
        };
        header
            .ctx
            .data_mut(|data| data.insert_temp(target, (id, span)));
        span
    } else {
        let (owner, span) = header
            .ctx
            .data(|data| data.get_temp::<(egui::Id, (i32, i32))>(target))?;
        if owner != id {
            return None;
        }
        span
    };
    egui::Popup::context_menu(header)
        .id(id)
        .show(|ui| {
            ui.set_min_width(185.);
            ui.label(RichText::new(axis.span_label(first, last)).strong());
            ui.separator();
            let (insert, delete) = axis.structure_labels(first == last);
            let delete = if filtered_rows(first, last) {
                "Excluir linhas visíveis"
            } else {
                delete
            };
            let size = match axis {
                StructureAxis::Rows => Dimension::Row(first),
                StructureAxis::Columns => Dimension::Column(first),
            };
            for (icon, label, command) in [
                (
                    Icon::New,
                    insert,
                    HeaderCommand::Edit(axis, first, last, StructureAction::Insert),
                ),
                (
                    Icon::Delete,
                    delete,
                    HeaderCommand::Edit(axis, first, last, StructureAction::Delete),
                ),
                (
                    sizing_icon,
                    sizing_label,
                    HeaderCommand::Dimension(size, last),
                ),
            ] {
                if inline_action(ui, true, icon, label, false).clicked() {
                    ui.close();
                    return Some(command);
                }
            }
            if let Dimension::Row(row) = dimension
                && inline_action(ui, true, Icon::Rows, "AutoAjuste da Altura da Linha", false)
                    .clicked()
            {
                ui.close();
                return Some(HeaderCommand::FitRows(row));
            }
            if let Dimension::Column(column) = dimension
                && first == last
                && inline_action(
                    ui,
                    true,
                    Icon::Columns,
                    "Ajustar largura ao conteúdo",
                    false,
                )
                .clicked()
            {
                ui.close();
                return Some(HeaderCommand::FitColumn(column));
            }
            ui.separator();
            let (hide, reveal) = match (axis, first == last) {
                (StructureAxis::Rows, true) => ("Ocultar linha", "Reexibir linhas"),
                (StructureAxis::Rows, false) => ("Ocultar linhas", "Reexibir linhas"),
                (StructureAxis::Columns, true) => ("Ocultar coluna", "Reexibir colunas"),
                (StructureAxis::Columns, false) => ("Ocultar colunas", "Reexibir colunas"),
            };
            if ui.button(hide).clicked() {
                ui.close();
                return Some(HeaderCommand::Visibility(axis, first, last, true));
            }
            if let Some((first, last)) = hidden_span(first, last)
                && ui.button(reveal).clicked()
            {
                ui.close();
                return Some(HeaderCommand::Visibility(axis, first, last, false));
            }
            None
        })?
        .inner
}

fn ribbon_tile(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    color: Color32,
) -> egui::Response {
    let label_text = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(13.),
        Color32::PLACEHOLDER,
    );
    let button = egui::Button::new("")
        .min_size(Vec2::new((label_text.size().x + 20.).max(52.), 52.))
        .frame_when_inactive(false);
    let button = if matches!(icon, Icon::Filtered) {
        button
            .frame_when_inactive(true)
            .fill(ACCENT_BG)
            .stroke(Stroke::new(1_f32, ACCENT))
    } else {
        button
    };
    let response = ui.add_enabled(enabled, button);
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let painter = ui.painter_at(response.rect);
    let middle = response.rect.center().x;
    paint_icon_sized(
        &painter,
        egui::pos2(middle, response.rect.top() + 16.),
        icon,
        if enabled { color } else { DISABLED_INK },
        if matches!(icon, Icon::Clipboard) {
            1.62
        } else {
            1.34
        },
    );
    let text_position = egui::pos2(middle - label_text.size().x / 2., response.rect.top() + 29.);
    let text_color = if !enabled {
        MUTED
    } else if matches!(icon, Icon::Filtered) {
        ACCENT
    } else {
        INK
    };
    painter.galley(text_position, label_text, text_color);
    response
}

fn ribbon_menu(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    menu: impl FnOnce(&mut egui::Ui),
) {
    let response = ribbon_tile(ui, enabled, icon, label, ACCENT);
    egui::Popup::menu(&response).show(menu);
}

fn ribbon_menu_row(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    menu: impl FnOnce(&mut egui::Ui),
) {
    let response = ribbon_action_row(ui, enabled, icon, label, true);
    egui::Popup::menu(&response).show(menu);
}

fn ribbon_action_row(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    dropdown: bool,
) -> egui::Response {
    let height = if ui.ctx().content_rect().width() < 900. {
        17.
    } else {
        21.
    };
    ribbon_action_row_at_height(ui, enabled, icon, label, dropdown, height)
}

fn ribbon_action_row_at_height(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    dropdown: bool,
    height: f32,
) -> egui::Response {
    let size = Vec2::new(ui.available_width(), height);
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .min_size(size)
            .frame_when_inactive(false),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
    });
    let color = if response.enabled() { INK } else { MUTED };
    let icon_color = match (response.enabled(), icon) {
        (true, Icon::Delete | Icon::RemoveDuplicates) => DELETE_INK,
        (true, Icon::Rows | Icon::Function | Icon::CellStyles | Icon::Conditional) => ACCENT,
        _ => color,
    };
    let painter = ui.painter_at(response.rect);
    let left = response.rect.left_center();
    paint_icon(&painter, left + Vec2::new(12., 0.), icon, icon_color);
    painter.text(
        left + Vec2::new(25., 0.),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.),
        color,
    );
    if dropdown {
        paint_icon_sized(
            &painter,
            response.rect.right_center() - Vec2::new(10., 0.),
            Icon::Down,
            color,
            0.75,
        );
    }
    response
}

#[derive(Clone, Copy)]
enum CellStyleEmphasis {
    Regular,
    Bold,
    Italic,
}

#[derive(Clone, Copy)]
struct CellStylePreset {
    label: &'static str,
    fill: &'static str,
    text: &'static str,
    emphasis: CellStyleEmphasis,
}

impl CellStylePreset {
    const fn new(
        label: &'static str,
        fill: &'static str,
        text: &'static str,
        emphasis: CellStyleEmphasis,
    ) -> Self {
        Self {
            label,
            fill,
            text,
            emphasis,
        }
    }

    fn patch(self) -> FormatPatch {
        FormatPatch {
            fill: Some(self.fill.into()),
            text_color: Some(self.text.into()),
            bold: Some(matches!(self.emphasis, CellStyleEmphasis::Bold)),
            italic: Some(matches!(self.emphasis, CellStyleEmphasis::Italic)),
            ..Default::default()
        }
    }
}

fn cell_style_gallery(ui: &mut egui::Ui) -> Option<CellStylePreset> {
    use CellStyleEmphasis::*;
    use CellStylePreset as Preset;

    const GROUPS: [(&str, [Preset; 3]); 3] = [
        (
            "Destaques",
            [
                Preset::new("Positivo", "#E0F0E6", "#204D35", Bold),
                Preset::new("Atenção", "#FFF0D1", "#604014", Regular),
                Preset::new("Negativo", "#F5E1DE", "#752E2A", Bold),
            ],
        ),
        (
            "Títulos e totais",
            [
                Preset::new("Título", "#214D3B", "#FFFFFF", Bold),
                Preset::new("Cabeçalho", "#DDE9E7", "#24413E", Bold),
                Preset::new("Total", "#EDF0E8", "#334334", Bold),
            ],
        ),
        (
            "Dados",
            [
                Preset::new("Entrada", "#E7EDF6", "#2E4561", Regular),
                Preset::new("Nota", "#F0ECE4", "#60503C", Italic),
                Preset::new("Sem destaque", "", "", Regular),
            ],
        ),
    ];

    ui.spacing_mut().item_spacing = Vec2::new(6., 5.);
    let mut selected = None;
    for (index, (title, styles)) in GROUPS.iter().enumerate() {
        if index != 0 {
            ui.add_space(4.);
            ui.separator();
        }
        ui.label(RichText::new(*title).font(grid_style::bold_font(12.)));
        ui.horizontal(|ui| {
            for &style in styles {
                let color = Color32::from_hex(style.text).unwrap_or(INK);
                let background = Color32::from_hex(style.fill).unwrap_or(PAPER);
                let label = RichText::new(style.label).color(color).size(12.);
                let label = match style.emphasis {
                    Bold => label.font(grid_style::bold_font(12.)),
                    Italic => label.italics(),
                    Regular => label,
                };
                let button = ui.add(
                    egui::Button::new(label)
                        .fill(background)
                        .stroke(Stroke::new(1_f32, CHROME_LINE))
                        .corner_radius(3.)
                        .min_size(Vec2::new(90., 28.)),
                );
                if button.hovered() || button.has_focus() {
                    ui.painter().rect_stroke(
                        button.rect,
                        3.,
                        Stroke::new(1.5_f32, ACCENT),
                        egui::StrokeKind::Inside,
                    );
                }
                if button.clicked() {
                    selected = Some(style);
                }
            }
        });
    }
    selected
}

pub(super) fn paint_icon(painter: &egui::Painter, center: egui::Pos2, icon: Icon, color: Color32) {
    paint_icon_sized(painter, center, icon, color, 1.);
}

fn paint_icon_sized(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: Icon,
    color: Color32,
    scale: f32,
) {
    let stroke = Stroke::new((1.25 * scale).min(1.8), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points
                .iter()
                .map(|&(x, y)| center + Vec2::new(x, y) * scale)
                .collect(),
            stroke,
        ));
    };
    match icon {
        Icon::New => {
            line(&[
                (-5., 6.),
                (-5., -6.),
                (2., -6.),
                (5., -3.),
                (5., 6.),
                (-5., 6.),
            ]);
            line(&[(-2., 1.), (2., 1.)]);
            line(&[(0., -1.), (0., 3.)]);
        }
        Icon::Open => line(&[
            (-6., 5.),
            (-6., -4.),
            (-2., -4.),
            (0., -2.),
            (6., -2.),
            (4., 5.),
            (-6., 5.),
        ]),
        Icon::Save => {
            line(&[
                (-6., -6.),
                (3., -6.),
                (6., -3.),
                (6., 6.),
                (-6., 6.),
                (-6., -6.),
            ]);
            line(&[(-3., -6.), (-3., -2.), (3., -2.), (3., -6.)]);
            line(&[(-3., 6.), (-3., 2.), (3., 2.), (3., 6.)]);
        }
        Icon::SaveAs => {
            line(&[(-6., 5.), (-6., -6.), (1., -6.), (4., -3.), (4., -1.)]);
            line(&[
                (-6., 5.),
                (-1., 5.),
                (-1., 2.),
                (5., -2.),
                (7., 0.),
                (1., 5.),
                (-1., 5.),
            ]);
        }
        Icon::Undo | Icon::Redo => {
            let x = if matches!(icon, Icon::Undo) { 1. } else { -1. };
            line(&[(-2. * x, -5.), (-6. * x, -1.), (-2. * x, 3.)]);
            line(&[(-6. * x, -1.), (3. * x, -1.), (6. * x, 1.), (6. * x, 5.)]);
        }
        Icon::Search => {
            painter.circle_stroke(center - Vec2::splat(2. * scale), 4.2 * scale, stroke);
            line(&[(1., 1.), (6., 6.)]);
        }
        Icon::Zoom100 => {
            line(&[(-6., -5.), (6., -5.), (6., 5.), (-6., 5.), (-6., -5.)]);
            line(&[(-3., -1.), (-3., -2.), (-1., -2.)]);
            line(&[(1., 2.), (3., 2.), (3., 1.)]);
        }
        Icon::ZoomSelection => {
            line(&[(-7., -3.), (-7., -6.), (-4., -6.)]);
            line(&[(4., -6.), (7., -6.), (7., -3.)]);
            line(&[(7., 3.), (7., 6.), (4., 6.)]);
            line(&[(-4., 6.), (-7., 6.), (-7., 3.)]);
            line(&[(-4., -3.), (4., -3.), (4., 3.), (-4., 3.), (-4., -3.)]);
        }
        Icon::FreezePanes => {
            line(&[(-6., -6.), (6., -6.), (6., 6.), (-6., 6.), (-6., -6.)]);
            line(&[(-2., -6.), (-2., 6.)]);
            line(&[(-6., -2.), (6., -2.)]);
            line(&[(2., -2.), (2., 6.)]);
            line(&[(-2., 2.), (6., 2.)]);
        }
        Icon::Accept => line(&[(-6., 0.), (-2., 4.), (6., -4.)]),
        Icon::Cancel => {
            line(&[(-4., -4.), (4., 4.)]);
            line(&[(4., -4.), (-4., 4.)]);
        }
        Icon::Up => line(&[(-4., 2.), (0., -2.), (4., 2.)]),
        Icon::Down => line(&[(-4., -2.), (0., 2.), (4., -2.)]),
        Icon::Minimize => line(&[(-5., 2.), (5., 2.)]),
        Icon::Maximize => line(&[(-5., -5.), (5., -5.), (5., 5.), (-5., 5.), (-5., -5.)]),
        Icon::Restore => {
            line(&[(-5., -2.), (2., -2.), (2., 5.), (-5., 5.), (-5., -2.)]);
            line(&[(-2., -4.), (-2., -5.), (5., -5.), (5., 2.), (4., 2.)]);
        }
        Icon::AlignLeft | Icon::AlignCenter | Icon::AlignRight => {
            for (y, width) in [(-5., 12.), (-1., 7.), (3., 12.)] {
                let left = match icon {
                    Icon::AlignLeft => -6.,
                    Icon::AlignRight => 6. - width,
                    _ => -width / 2.,
                };
                line(&[(left, y), (left + width, y)]);
            }
        }
        Icon::TextOrientation => {
            painter.text(
                center + Vec2::new(-0.5, -2.5) * scale,
                egui::Align2::CENTER_CENTER,
                "ab",
                egui::FontId::proportional(9. * scale),
                color,
            );
            line(&[(-5., 6.), (6., 0.), (2., 0.)]);
            line(&[(6., 0.), (5., 4.)]);
        }
        Icon::Merge => {
            line(&[(-7., -5.), (7., -5.), (7., 5.), (-7., 5.), (-7., -5.)]);
            line(&[(-5., 0.), (-1., 0.), (-3., -2.)]);
            line(&[(-1., 0.), (-3., 2.)]);
            line(&[(5., 0.), (1., 0.), (3., -2.)]);
            line(&[(1., 0.), (3., 2.)]);
        }
        Icon::Clipboard => {
            line(&[
                (-2., -5.),
                (-5., -5.),
                (-5., 6.),
                (5., 6.),
                (5., -5.),
                (2., -5.),
            ]);
            line(&[(-2., -6.), (2., -6.), (2., -3.), (-2., -3.), (-2., -6.)]);
        }
        Icon::Copy => {
            line(&[
                (0., -3.),
                (-3., -3.),
                (-3., 6.),
                (6., 6.),
                (6., -3.),
                (0., -3.),
            ]);
            line(&[(-5., 3.), (-6., 3.), (-6., -6.), (3., -6.)]);
        }
        Icon::Grid => {
            line(&[(-6., -5.), (6., -5.), (6., 5.), (-6., 5.), (-6., -5.)]);
            line(&[(-6., -1.), (6., -1.)]);
            line(&[(0., -1.), (0., 5.)]);
        }
        Icon::PageBreakView => {
            line(&[(-6., -6.), (6., -6.), (6., 6.), (-6., 6.), (-6., -6.)]);
            line(&[(-6., -2.), (6., -2.)]);
            line(&[(-3.6, 2.), (-1.8, 2.)]);
            line(&[(-0.9, 2.), (0.9, 2.)]);
            line(&[(1.8, 2.), (3.6, 2.)]);
        }
        Icon::Sort => {
            for (label, y) in [("A", -3.4), ("Z", 4.0)] {
                painter.text(
                    center + Vec2::new(-3., y) * scale,
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(8. * scale),
                    color,
                );
            }
            line(&[(4., -5.), (4., 6.)]);
            line(&[(2., 4.), (4., 6.), (6., 4.)]);
        }
        Icon::Delete => {
            line(&[(-6., -4.), (6., -4.)]);
            line(&[(-4., -4.), (-3., 6.), (3., 6.), (4., -4.)]);
            line(&[(-2., -4.), (-2., -6.), (2., -6.), (2., -4.)]);
        }
        Icon::Function => line(&[(6., -5.), (-5., -5.), (0., 0.), (-5., 5.), (6., 5.)]),
        Icon::Formula => {
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "ƒx",
                egui::FontId::proportional(14. * scale),
                color,
            );
        }
        Icon::Names => {
            line(&[
                (-6., -5.),
                (2., -5.),
                (6., -1.),
                (6., 5.),
                (-6., 5.),
                (-6., -5.),
            ]);
            line(&[(2., -5.), (2., -1.), (6., -1.)]);
            line(&[(-3., 0.), (0., 0.)]);
            line(&[(-3., 2.5), (3., 2.5)]);
        }
        Icon::Fill => {
            line(&[(0., -6.), (0., 6.)]);
            line(&[(-3., 3.), (0., 6.), (3., 3.)]);
        }
        Icon::Filter | Icon::Filtered | Icon::ClearFilter => {
            line(&[
                (-6., -5.),
                (6., -5.),
                (2., 0.),
                (2., 4.),
                (-2., 6.),
                (-2., 0.),
                (-6., -5.),
            ]);
            if matches!(icon, Icon::ClearFilter) {
                line(&[(-6., -6.), (6., 6.)]);
            }
        }
        Icon::TraceIn | Icon::TraceOut => {
            let direction = if matches!(icon, Icon::TraceIn) {
                1.
            } else {
                -1.
            };
            line(&[
                (2. * direction, -5.),
                (6. * direction, -5.),
                (6. * direction, 5.),
                (2. * direction, 5.),
                (2. * direction, 3.),
            ]);
            line(&[
                (-6. * direction, 2.),
                (-4. * direction, -1.),
                (4. * direction, -1.),
            ]);
            line(&[
                (1. * direction, -4.),
                (4. * direction, -1.),
                (1. * direction, 2.),
            ]);
        }
        Icon::TraceRemove => {
            line(&[(-6., 3.), (-2., -2.), (6., -2.), (3., -5.)]);
            line(&[(3., 0.), (7., 5.)]);
            line(&[(7., 0.), (3., 5.)]);
        }
        Icon::GoTo => line(&[(-6., -1.), (6., -5.), (2., 6.), (0., 1.), (-6., -1.)]),
        Icon::Rows | Icon::Columns | Icon::Totals => {
            line(&[(-6., -6.), (6., -6.), (6., 6.), (-6., 6.), (-6., -6.)]);
            if matches!(icon, Icon::Rows | Icon::Totals) {
                line(&[(-6., -2.), (6., -2.)]);
                line(&[(-6., 2.), (6., 2.)]);
            }
            if matches!(icon, Icon::Columns | Icon::Totals) {
                line(&[(-2., -6.), (-2., 6.)]);
                line(&[(2., -6.), (2., 6.)]);
            }
        }
        Icon::Print => {
            line(&[(-4., -2.), (-4., -6.), (4., -6.), (4., -2.)]);
            line(&[
                (-4., 3.),
                (-6., 3.),
                (-6., -2.),
                (6., -2.),
                (6., 3.),
                (4., 3.),
            ]);
            line(&[(-4., 1.), (4., 1.), (4., 6.), (-4., 6.), (-4., 1.)]);
        }
        Icon::Borders => {
            line(&[(-6., -6.), (6., -6.), (6., 6.), (-6., 6.), (-6., -6.)]);
            line(&[(-6., 0.), (6., 0.)]);
            line(&[(0., -6.), (0., 6.)]);
        }
        Icon::Paint => {
            line(&[(-5., 0.), (0., -5.), (5., 0.), (0., 5.), (-5., 0.)]);
            line(&[(-5., 6.), (5., 6.)]);
        }
        Icon::CellStyles => {
            line(&[(-6., 6.), (-6., -6.), (6., -6.), (6., 6.), (-6., 6.)]);
            line(&[(-6., -1.), (6., -1.)]);
            line(&[(0., -1.), (0., 6.)]);
            line(&[(-4., 3.), (-2., 3.)]);
            line(&[(2., 3.), (4., 3.)]);
        }
        Icon::Conditional => {
            line(&[(-6., 6.), (-6., -6.), (6., -6.), (6., 6.), (-6., 6.)]);
            line(&[(-6., -1.), (6., -1.)]);
            line(&[(0., -6.), (0., 6.)]);
            line(&[(1.5, 2.), (3., 3.5), (5., 1.5)]);
        }
        Icon::Validation => {
            line(&[(-6., 6.), (-6., -6.), (6., -6.), (6., 6.), (-6., 6.)]);
            line(&[(-3.5, -3.), (3.5, -3.)]);
            line(&[(-3.5, 0.5), (-1., 3.), (3.5, -0.5)]);
        }
        Icon::TextColumns => {
            line(&[(-6., -6.), (-6., 6.), (-2., 6.), (-2., -6.), (-6., -6.)]);
            line(&[(2., -6.), (2., 6.), (6., 6.), (6., -6.), (2., -6.)]);
            line(&[(-6., -1.), (-2., -1.)]);
            line(&[(2., 1.), (6., 1.)]);
        }
        Icon::Consolidate => {
            line(&[(-6., -6.), (0., -6.), (0., -2.), (-6., -2.), (-6., -6.)]);
            line(&[(-6., 2.), (0., 2.), (0., 6.), (-6., 6.), (-6., 2.)]);
            line(&[(2., 0.), (6., 0.)]);
            line(&[(4., -2.), (6., 0.), (4., 2.)]);
        }
        Icon::WhatIf => {
            line(&[(-5., 6.), (-5., 1.), (0., 1.), (0., -5.), (5., -5.)]);
            line(&[(0., 1.), (5., 1.)]);
            line(&[(3., -7.), (5., -5.), (3., -3.)]);
            line(&[(3., -1.), (5., 1.), (3., 3.)]);
        }
        Icon::RemoveDuplicates => {
            line(&[(-6., 5.), (-6., -6.), (-2., -6.), (-2., 5.), (-6., 5.)]);
            line(&[(-6., -2.), (-2., -2.)]);
            line(&[(1., 1.), (1., -6.), (5., -6.), (5., 0.)]);
            line(&[(1., -2.), (5., -2.)]);
            line(&[(1.5, 1.5), (6., 6.)]);
            line(&[(6., 1.5), (1.5, 6.)]);
        }
        Icon::DecimalsMore | Icon::DecimalsLess => {
            let direction = if matches!(icon, Icon::DecimalsLess) {
                1.
            } else {
                -1.
            };
            line(&[(-5., 0.), (5., 0.)]);
            line(&[
                (2. * direction, -3.),
                (5. * direction, 0.),
                (2. * direction, 3.),
            ]);
        }
        Icon::FontMore | Icon::FontLess => {
            line(&[(-7., 5.), (-3.5, -5.), (0., 5.)]);
            line(&[(-5.9, 2.), (-1.2, 2.)]);
            let direction = if matches!(icon, Icon::FontMore) {
                -1.
            } else {
                1.
            };
            painter.add(egui::Shape::convex_polygon(
                [
                    center + Vec2::new(2., 1. - 2. * direction) * scale,
                    center + Vec2::new(8., 1. - 2. * direction) * scale,
                    center + Vec2::new(5., 1. + 3. * direction) * scale,
                ]
                .to_vec(),
                color,
                Stroke::NONE,
            ));
        }
    }
}

pub(super) fn resize_window_from_border(ctx: &egui::Context) {
    if !CUSTOM_WINDOW_CHROME {
        return;
    }
    let (pos, pressed) = ctx.input(|input| {
        let viewport = input.viewport();
        let normal = viewport.inner_rect.is_some()
            && viewport.maximized != Some(true)
            && viewport.fullscreen != Some(true);
        (
            input.pointer.interact_pos().filter(|_| normal),
            input.pointer.primary_pressed(),
        )
    });
    let Some(pos) = pos else { return };
    let bounds = ctx.viewport_rect();
    if !bounds.contains(pos) {
        return;
    }
    let edge = |p: f32, first: f32, last: f32| {
        if p <= first + 4. {
            -1
        } else if p >= last - 4. {
            1
        } else {
            0
        }
    };
    use egui::{CursorIcon, ResizeDirection as Direction, ViewportCommand};
    let (direction, cursor) = match (
        edge(pos.x, bounds.left(), bounds.right()),
        edge(pos.y, bounds.top(), bounds.bottom()),
    ) {
        (-1, -1) => (Direction::NorthWest, CursorIcon::ResizeNorthWest),
        (1, -1) => (Direction::NorthEast, CursorIcon::ResizeNorthEast),
        (-1, 1) => (Direction::SouthWest, CursorIcon::ResizeSouthWest),
        (1, 1) => (Direction::SouthEast, CursorIcon::ResizeSouthEast),
        (0, -1) => (Direction::North, CursorIcon::ResizeNorth),
        (0, 1) => (Direction::South, CursorIcon::ResizeSouth),
        (-1, 0) => (Direction::West, CursorIcon::ResizeWest),
        (1, 0) => (Direction::East, CursorIcon::ResizeEast),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

pub(super) fn configure(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.window_fill = Color32::WHITE;
    visuals.panel_fill = PAPER;
    visuals.extreme_bg_color = Color32::WHITE;
    visuals.faint_bg_color = HEADER;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT_BG;
    visuals.selection.stroke = Stroke::new(1_f32, ACCENT);
    visuals.window_stroke = Stroke::new(1_f32, CHROME_LINE);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, CHROME_LINE);
    visuals.widgets.noninteractive.fg_stroke.color = INK;
    visuals.widgets.inactive.fg_stroke.color = INK;
    visuals.widgets.inactive.bg_fill = Color32::WHITE;
    visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, CHROME_LINE);
    visuals.widgets.hovered.fg_stroke.color = ACCENT;
    visuals.widgets.hovered.bg_fill = ACCENT_BG;
    visuals.widgets.hovered.weak_bg_fill = ACCENT_BG;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, ACCENT);
    visuals.widgets.active.fg_stroke.color = ACCENT;
    visuals.widgets.active.bg_fill = ACCENT_BG;
    visuals.widgets.active.weak_bg_fill = ACCENT_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1_f32, ACCENT);
    visuals.widgets.open.bg_fill = ACCENT_BG;
    visuals.widgets.open.weak_bg_fill = ACCENT_BG;
    visuals.widgets.open.bg_stroke = Stroke::new(1_f32, CHROME_LINE);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(4);
        widget.expansion = 0.;
    }
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.interact_size.y = 25.;
        style.spacing.button_padding = Vec2::new(8., 3.);
        style.spacing.item_spacing = Vec2::new(7., 6.);
        style.spacing.scroll.bar_width = 10.;
    });
}

pub(super) fn band(fill: Color32, vertical: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(12, vertical))
        .stroke(Stroke::new(1_f32, CHROME_LINE))
}

const TAB_DIVIDER_WIDTH: f32 = 14.;

fn sheet_step(ui: &mut egui::Ui, enabled: bool, can_scroll: bool, next: bool) -> egui::Response {
    let label = if next {
        "Rolar abas para a direita"
    } else {
        "Rolar abas para a esquerda"
    };
    let end = if next { "última" } else { "primeira" };
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .min_size(Vec2::new(20., 25.))
                .frame_when_inactive(false),
        )
        .on_hover_text(format!(
            "{label}\nCtrl+clique para ir à {end} aba\nBotão direito para listar as planilhas"
        ));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let center = response.rect.center();
    let direction = if next { 1. } else { -1. };
    let stroke = if can_scroll {
        ui.style().interact(&response).fg_stroke
    } else {
        Stroke::new(1_f32, DISABLED_INK)
    };
    ui.painter().add(egui::Shape::line(
        vec![
            center + Vec2::new(-2. * direction, -4.),
            center + Vec2::new(2. * direction, 0.),
            center + Vec2::new(-2. * direction, 4.),
        ],
        stroke,
    ));
    response
}

impl App {
    pub(super) fn show_sheet_tabs(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        editable: bool,
        editing: bool,
        pointing: bool,
    ) {
        let Some(book) = &self.model else { return };
        let sheets = &book.workbook.worksheets;
        let visible: Vec<_> = sheets
            .iter()
            .enumerate()
            .filter(|(_, sheet)| sheet.state == SheetState::Visible)
            .map(|(index, sheet)| (index as u32, sheet))
            .collect();
        let can_select = !editing || pointing;
        let can_edit = editable && !editing;
        let can_move = can_edit && visible.len() > 1;
        let first_scrollable = self.frozen_panes().1 + 1;
        let can_unhide = sheets.iter().any(|sheet| sheet.state == SheetState::Hidden);
        let (pointer, down, released) = ctx.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.primary_down(),
                input.pointer.primary_released(),
            )
        });
        let cancelled = self.tab_drag.is_some()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if !can_move || cancelled {
            self.tab_drag = None;
        }
        let mut request = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let mut choose_sheet = |ui: &mut egui::Ui| {
                ui.set_min_width(168.);
                ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                    for (index, sheet) in &visible {
                        if ui
                            .selectable_label(self.sheet == *index, &sheet.name)
                            .clicked()
                        {
                            request = Some(TabRequest::Select(*index));
                            ui.close();
                        }
                    }
                });
            };
            let mut scroll_tabs = None;
            for next in [false, true] {
                let can_scroll = self.tab_overflow[usize::from(next)];
                let arrow = sheet_step(ui, can_select, can_scroll, next);
                if can_scroll && arrow.clicked() {
                    scroll_tabs = Some((next, ctx.input(|input| input.modifiers.command)));
                }
                if can_select {
                    arrow.context_menu(&mut choose_sheet);
                }
            }
            let tabs = ui
                .add_enabled(can_select, egui::Button::new("Abas").frame_when_inactive(false))
                .on_hover_text("Abrir lista de planilhas");
            egui::Popup::menu(&tabs).show(choose_sheet);

            let active = (self.sheet, sheets[self.sheet as usize].sheet_id);
            let reveal = self.revealed_tab.replace(active) != Some(active);
            let restore = std::mem::take(&mut self.restore_tab_strip);
            let restore_id = restore.then_some(self.tab_strip_view.first_sheet_id).flatten();
            let strip_space = (ui.available_width()
                - 30.
                - TAB_DIVIDER_WIDTH
                - 3. * ui.spacing().item_spacing.x)
                .max(0.);
            let min_tab_width = strip_space.min(76.);
            let max_tab_width = (strip_space - 110.).max(min_tab_width);
            let tab_width = (strip_space * f32::from(self.tab_strip_view.ratio) / 1000.)
                .clamp(min_tab_width, max_tab_width);
            let area = ScrollArea::horizontal()
                .id_salt("sheet_tabs")
                .max_width(tab_width)
                .min_scrolled_width(tab_width)
                .auto_shrink([true, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .animated(false)
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: false,
                    ..Default::default()
                });
            let area = if restore { area.horizontal_scroll_offset(0.) } else { area };
            let mut tab_origin = 0.;
            let mut tab_rects = Vec::new();
            let scroll = area.show_viewport(ui, |ui, viewport| {
                    tab_origin = ui.max_rect().left();
                    let left = tab_origin + viewport.min.x;
                    let right = left + viewport.width();
                    let clip = ui.clip_rect();
                    ui.set_clip_rect(
                        egui::Rect::from_x_y_ranges(left..=right, clip.y_range()).intersect(clip),
                    );
                    let tabs = ui.horizontal(|ui| {
                        let mut tabs = Vec::with_capacity(visible.len());
                        for &(index, sheet) in &visible {
                            let current = self.sheet == index;
                            let color = sheet.color.is_some().then(|| {
                                grid_style::resolve_color(
                                    &sheet.color,
                                    &book.workbook.theme,
                                    ACCENT,
                                )
                            });
                            let label = if current {
                                RichText::new(&sheet.name)
                                    .font(grid_style::bold_font(12.))
                                    .color(ACCENT)
                            } else {
                                RichText::new(&sheet.name).color(MUTED)
                            };
                            let mut button = egui::Button::selectable(
                                current || self.tab_drag == Some(index),
                                label,
                            )
                            .min_size(Vec2::new(75., 25.))
                            .frame_when_inactive(current);
                            if current && self.tab_drag != Some(index) {
                                button = button
                                    .fill(Color32::WHITE)
                                    .stroke(Stroke::new(1_f32, CHROME_LINE));
                            } else if let Some(color) = color {
                                button = button
                                    .fill(CHROME.lerp_to_gamma(color, 0.28))
                                    .frame_when_inactive(true);
                            }
                            if can_move {
                                button = button.sense(Sense::click_and_drag());
                            }
                            let tab = ui.add_enabled(can_select, button);
                            if let Some(line) = color.or(current.then_some(ACCENT)) {
                                ui.painter().hline(
                                    (tab.rect.left() + 6.)..=(tab.rect.right() - 6.),
                                    tab.rect.bottom() - 1.,
                                    Stroke::new(2_f32, line),
                                );
                            }
                            if current && reveal && restore_id.is_none() && scroll_tabs.is_none() {
                                tab.scroll_to_me(None);
                            }
                            if can_move
                                && !cancelled
                                && tab.drag_started_by(egui::PointerButton::Primary)
                            {
                                self.tab_drag = Some(index);
                            }
                            if can_edit && tab.double_clicked() {
                                request = Some(TabRequest::Rename(index));
                            } else if tab.clicked() {
                                request = Some(TabRequest::Select(index));
                            }
                            if can_edit {
                                tab.context_menu(|ui| {
                                    for (enabled, label, item) in [
                                        (true, "Renomear…", TabRequest::Rename(index)),
                                        (can_move, "Mover…", TabRequest::Move(index)),
                                        (true, "Duplicar", TabRequest::Duplicate(index)),
                                        (visible.len() > 1, "Ocultar", TabRequest::Hide(index)),
                                        (can_unhide, "Reexibir…", TabRequest::Unhide),
                                    ] {
                                        if ui
                                            .add_enabled(enabled, egui::Button::new(label))
                                            .clicked()
                                        {
                                            request = Some(item);
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    if let Some(action) = tab_color_menu(
                                        ui,
                                        index,
                                        &sheet.color,
                                        &book.workbook.theme,
                                    ) {
                                        request = Some(action);
                                    }
                                });
                            }
                            tabs.push((index, tab.rect));
                        }
                        tabs
                    });
                    if let Some(id) = restore_id
                        && let Some((_, rect)) = tabs.inner.iter().find(|(index, _)| {
                            sheets[*index as usize].sheet_id == id
                        })
                    {
                        ui.scroll_with_delta_animation(
                            Vec2::new(left - rect.left(), 0.),
                            egui::style::ScrollAnimation::none(),
                        );
                    } else if let Some((next, to_end)) = scroll_tabs {
                        let target = match (next, to_end) {
                            (false, true) => tabs.inner.first(),
                            (true, true) => tabs.inner.last(),
                            (false, false) => tabs.inner.iter().rfind(|(_, tab)| tab.left() < left - 1.),
                            (true, false) => tabs.inner.iter().find(|(_, tab)| tab.right() > right + 1.),
                        };
                        if let Some((_, rect)) = target {
                            let delta = if next { right - rect.right() } else { left - rect.left() };
                            ui.scroll_with_delta_animation(
                                Vec2::new(delta, 0.),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                    }
                    tab_rects = tabs.inner;
                    let (Some(source), Some(pointer)) = (self.tab_drag, pointer) else {
                        return;
                    };
                    let rect = tabs.response.rect;
                    let clip = ui.clip_rect();
                    let strip = egui::Rect::from_x_y_ranges(clip.x_range(), rect.y_range());
                    if !strip.contains(pointer) {
                        return;
                    }
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    let slot = tab_rects
                        .partition_point(|(_, rect)| rect.center().x < pointer.x);
                    if tab_rects
                        .get(slot)
                        .is_none_or(|&(index, _)| index != source)
                        && (slot == 0 || tab_rects[slot - 1].0 != source)
                    {
                        let (before, edge) = tab_rects.get(slot).map_or_else(
                            || (sheets.len() as u32, rect.right()),
                            |&(index, target)| (index, target.left()),
                        );
                        let x = edge.clamp(
                            strip.left() + 1.,
                            (strip.right() - 1.).max(strip.left() + 1.),
                        );
                        ui.painter_at(strip).vline(
                            x,
                            (strip.top() + 2.)..=(strip.bottom() - 2.),
                            Stroke::new(2_f32, ACCENT),
                        );
                        if released {
                            request = Some(TabRequest::MoveBefore {
                                sheet: source,
                                before,
                            });
                        }
                    }
                    if down {
                        let step = if pointer.x < strip.left() + 18. && rect.left() < strip.left() {
                            12.
                        } else if pointer.x > strip.right() - 18. && rect.right() > strip.right() {
                            -12.
                        } else {
                            0.
                        };
                        if step != 0. {
                            ui.scroll_with_delta_animation(
                                Vec2::new(step, 0.),
                                egui::style::ScrollAnimation::none(),
                            );
                            ctx.request_repaint();
                        }
                    }
                });
            let effective_left = tab_origin + scroll.state.offset.x;
            self.tab_strip_view.first_sheet_id = tab_rects
                .iter()
                .find(|(_, rect)| rect.right() > effective_left + 1.)
                .map(|(index, _)| sheets[*index as usize].sheet_id);
            let overflow = [
                scroll.state.offset.x > 1.,
                scroll.content_size.x - scroll.inner_rect.width() - scroll.state.offset.x > 1.,
            ];
            if self.tab_overflow != overflow {
                self.tab_overflow = overflow;
                ctx.request_repaint();
            }

            let add = ui
                .add_enabled(
                    can_edit,
                    egui::Button::new("")
                        .min_size(Vec2::new(28., 25.))
                        .frame_when_inactive(false),
                )
                .on_hover_text("Adicionar planilha");
            add.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, can_edit, "Adicionar planilha")
            });
            let center = add.rect.center();
            let stroke = ui.style().interact(&add).fg_stroke;
            ui.painter()
                .hline((center.x - 4.)..=(center.x + 4.), center.y, stroke);
            ui.painter()
                .vline(center.x, (center.y - 4.)..=(center.y + 4.), stroke);
            if add.clicked() {
                request = Some(TabRequest::Add);
            }
            ui.add_space((tab_width - scroll.content_size.x).max(0.));
            let (rect, divider) = ui.allocate_exact_size(
                Vec2::new(TAB_DIVIDER_WIDTH, 25.),
                Sense::click_and_drag(),
            );
            let divider = divider
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
                .on_hover_text("Arraste para ajustar o espaço das abas\nClique duas vezes para restaurar a largura");
            divider.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Ajustar espaço das abas")
            });
            if let Some(press) = ctx.input(super::primary_pointer_press).filter(|press| {
                rect.intersect(ui.clip_rect()).contains(*press)
                    && ctx.layer_id_at(*press) == Some(ui.layer_id())
            }) {
                self.tab_divider_drag = Some((press.x, tab_width));
            }
            let resizing = self.tab_divider_drag.is_some();
            let dragged_width = self
                .tab_divider_drag
                .zip(pointer)
                .map(|((origin, initial_width), pointer)| initial_width + pointer.x - origin);
            if resizing {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if !down {
                self.tab_divider_drag = None;
            }
            let color = if divider.hovered() || resizing || divider.has_focus() {
                ACCENT
            } else {
                MUTED
            };
            for offset in [-4., 0., 4.] {
                ui.painter().circle_filled(rect.center() + Vec2::new(0., offset), 1.15, color);
            }
            let (keyboard_delta, restore) = if divider.has_focus() {
                ctx.input_mut(|input| {
                    let right = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
                    let left = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
                    let home = input.consume_key(egui::Modifiers::NONE, egui::Key::Home);
                    (14. * (i32::from(right) - i32::from(left)) as f32, home)
                })
            } else {
                (0., false)
            };
            if restore || divider.double_clicked() {
                self.tab_strip_view.ratio = super::book::DEFAULT_TAB_STRIP_RATIO;
                ctx.request_repaint();
            } else if strip_space > 0. {
                let width = (dragged_width.unwrap_or(tab_width) + keyboard_delta)
                    .clamp(min_tab_width, max_tab_width);
                if width != tab_width {
                    let ratio = (width / strip_space * 1000.).round() as u16;
                    if self.tab_strip_view.ratio != ratio {
                        self.tab_strip_view.ratio = ratio;
                        ctx.request_repaint();
                    }
                }
            }
            let width = ui.available_width().max(40.);
            workspace_slider(
                ui,
                !editing && !resizing,
                &mut self.first_col,
                first_scrollable..=16_384,
                width,
                SliderAppearance::Columns,
            )
            .on_hover_text("Rolar pelas colunas");
        });
        if !down {
            self.tab_drag = None;
        }
        if let Some(request) = request {
            self.tab_request(ctx, request);
        }
    }
}

#[derive(Clone, Copy)]
enum SliderAppearance {
    Columns,
    StatusZoom,
}

fn workspace_slider<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    enabled: bool,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    width: f32,
    appearance: SliderAppearance,
) -> egui::Response {
    use SliderAppearance::*;
    let [start, end] = [range.start().to_f64(), range.end().to_f64()];
    let shape = match appearance {
        Columns => egui::style::HandleShape::Rect {
            aspect_ratio: (width / 50.).clamp(1., 13.),
        },
        _ => egui::style::HandleShape::Circle,
    };
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().interact_size.y = match appearance {
                Columns => 12.,
                StatusZoom => 18.,
            };
            let widgets = &mut ui.visuals_mut().widgets;
            for widget in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.noninteractive,
            ] {
                widget.bg_fill = Color32::TRANSPARENT;
                widget.fg_stroke = Stroke::NONE;
            }
            ui.add_enabled(
                enabled,
                egui::Slider::new(value, range)
                    .logarithmic(true)
                    .trailing_fill(false)
                    .show_value(false)
                    .handle_shape(shape),
            )
        })
        .inner;
    let rect = response.rect;
    let ratio = if start < end {
        (value.to_f64() / start).ln() / (end / start).ln()
    } else {
        0.
    }
    .clamp(0., 1.) as f32;
    // Use the same travel as egui's interactive handle, including its end insets.
    let interaction_radius = rect.height() / 2.5;
    let aspect_ratio = match shape {
        egui::style::HandleShape::Rect { aspect_ratio } => aspect_ratio,
        _ => 1.,
    };
    let inset = (interaction_radius * aspect_ratio).min(rect.width() / 2.);
    let x = egui::lerp(rect.left() + inset..=rect.right() - inset, ratio);
    let center = egui::pos2(x, rect.center().y);
    let thickness = match appearance {
        Columns => 9.,
        StatusZoom => 4.,
    };
    let rail = egui::Rect::from_center_size(rect.center(), Vec2::new(rect.width(), thickness));
    let painter = ui.painter_at(rect);
    let track = match appearance {
        Columns => SCROLL_TRACK,
        _ => CHROME_LINE,
    };
    painter.rect_filled(rail, thickness / 2., track);
    let knob = match appearance {
        Columns if response.dragged() => ACCENT,
        Columns => SCROLL_THUMB,
        StatusZoom => MUTED,
    };
    let knob = if response.enabled() {
        knob
    } else {
        CHROME_LINE
    };
    match appearance {
        Columns => {
            let thumb = egui::Rect::from_center_size(center, Vec2::new(inset * 2., 6.));
            painter.rect_filled(thumb, 3., knob);
        }
        StatusZoom => {
            painter.circle_filled(center, 5., knob);
        }
    }
    if response.has_focus() {
        painter.rect_stroke(
            rail.expand(1.5),
            3.,
            Stroke::new(1_f32, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    response
}

pub(super) enum ZoomAction {
    Level(u16),
    Dialog,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoomChoice {
    Level(u16),
    Selection,
    Custom,
}

pub(super) struct ZoomDialog {
    choice: ZoomChoice,
    percent: String,
    focus: bool,
}

const ZOOM_LEVELS: [u16; 7] = [200, 150, 125, 100, 75, 50, 25];

impl ZoomDialog {
    fn new(zoom: u16) -> Self {
        let choice = if ZOOM_LEVELS.contains(&zoom) {
            ZoomChoice::Level(zoom)
        } else {
            ZoomChoice::Custom
        };
        Self {
            choice,
            percent: zoom.to_string(),
            focus: true,
        }
    }
}

pub(super) fn status_sheet_view(ui: &mut egui::Ui, preview: bool, enabled: bool) -> Option<bool> {
    fn button(ui: &mut egui::Ui, icon: Icon, text: &str, selected: bool, enabled: bool) -> bool {
        let response = ui.add_enabled(
            enabled,
            egui::Button::new("")
                .selected(selected)
                .min_size(Vec2::new(25., 18.)),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, text)
        });
        paint_icon(
            ui.painter(),
            response.rect.center(),
            icon,
            if selected { ACCENT } else { MUTED },
        );
        let response = response.on_hover_text(text);
        response.clicked() && !selected
    }

    let normal = button(ui, Icon::Grid, "Normal", !preview, enabled);
    let breaks = button(
        ui,
        Icon::PageBreakView,
        "Visualização da Quebra de Página",
        preview,
        enabled,
    );
    if normal {
        Some(false)
    } else if breaks {
        Some(true)
    } else {
        None
    }
}

pub(super) fn status_zoom_controls(
    ui: &mut egui::Ui,
    zoom: u16,
    enabled: bool,
) -> Option<ZoomAction> {
    ui.spacing_mut().interact_size.y = 18.;
    ui.spacing_mut().button_padding = Vec2::new(5., 0.);
    ui.spacing_mut().item_spacing.x = 5.;
    ui.visuals_mut().extreme_bg_color = CHROME_LINE;
    let mut requested = None;
    if ui
        .add_enabled(
            enabled && zoom > MIN_ZOOM,
            egui::Button::new("−").frame_when_inactive(false),
        )
        .on_hover_text("Diminuir zoom em 10 pontos")
        .clicked()
    {
        requested = Some(ZoomAction::Level(zoom.saturating_sub(10).max(MIN_ZOOM)));
    }
    ui.add_enabled_ui(enabled, |ui| {
        let key = ui.id().with("zoom_draft");
        let mut draft = ui.data(|data| data.get_temp::<u16>(key)).unwrap_or(zoom);
        let response = workspace_slider(
            ui,
            enabled,
            &mut draft,
            MIN_ZOOM..=MAX_ZOOM,
            95.,
            SliderAppearance::StatusZoom,
        )
        .on_hover_text(format!("Zoom · {draft}%"));
        if response.dragged() {
            ui.data_mut(|data| data.insert_temp(key, draft));
        } else {
            ui.data_mut(|data| data.remove::<u16>(key));
            if (response.changed() || response.drag_stopped()) && draft != zoom {
                requested = Some(ZoomAction::Level(draft));
            }
        }
        if ui
            .add_enabled(
                zoom < MAX_ZOOM,
                egui::Button::new("+").frame_when_inactive(false),
            )
            .on_hover_text("Aumentar zoom em 10 pontos")
            .clicked()
        {
            requested = Some(ZoomAction::Level((zoom + 10).min(MAX_ZOOM)));
        }
        if ui
            .add(egui::Button::new(format!("{zoom}%")).frame_when_inactive(false))
            .on_hover_text("Escolher zoom da planilha")
            .clicked()
        {
            requested = Some(ZoomAction::Dialog);
        }
    });
    requested
}

#[derive(Clone, Copy)]
pub(super) struct HeaderResize {
    pub(super) dimension: Dimension,
    start_pointer: f32,
    edge: f32,
    initial_pixels: f32,
    zoom: f32,
}

impl HeaderResize {
    pub(super) fn interact(
        ui: &mut egui::Ui,
        rect: egui::Rect,
        dimension: Dimension,
        zoom: f32,
        press: Option<egui::Pos2>,
    ) -> (Option<Self>, bool) {
        let (mut grip, size, edge, cursor) = match dimension {
            Dimension::Row(_) => (
                rect,
                rect.height(),
                rect.bottom(),
                egui::CursorIcon::ResizeVertical,
            ),
            Dimension::Column(_) => (
                rect,
                rect.width(),
                rect.right(),
                egui::CursorIcon::ResizeHorizontal,
            ),
        };
        let reach = (size * 0.3).min(7.);
        let outside = reach.min(3.);
        match dimension {
            Dimension::Row(_) => {
                grip.min.y = edge - reach;
                grip.max.y = edge + outside;
            }
            Dimension::Column(_) => {
                grip.min.x = edge - reach;
                grip.max.x = edge + outside;
            }
        }
        if !ui.is_rect_visible(grip) {
            return (None, false);
        }
        let response = ui.interact(
            grip,
            ui.id().with(("resize_grid_header", dimension)),
            egui::Sense::click_and_drag(),
        );
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        let inside_grip = |position| {
            grip.contains(position)
                && ui.clip_rect().contains(position)
                && ui.ctx().layer_id_at(position) == Some(ui.layer_id())
        };
        let fit = response.double_clicked_by(egui::PointerButton::Primary);
        response.on_hover_text(match dimension {
            Dimension::Row(_) => {
                "Arraste para ajustar a altura. Clique duas vezes para ajustar ao conteúdo."
            }
            Dimension::Column(_) => {
                "Arraste para ajustar a largura. Clique duas vezes para ajustar ao conteúdo."
            }
        });
        // The press and release can reach the same frame on a fast drag.
        let start = press
            .filter(|&position| inside_grip(position))
            .map(|origin| Self {
                dimension,
                start_pointer: match dimension {
                    Dimension::Row(_) => origin.y,
                    Dimension::Column(_) => origin.x,
                },
                edge,
                initial_pixels: size / zoom,
                zoom,
            });
        (start, fit)
    }

    pub(super) fn preview(self, ui: &mut egui::Ui, grid: egui::Rect, pointer: egui::Pos2) -> f32 {
        let (position, cursor) = match self.dimension {
            Dimension::Row(_) => (pointer.y, egui::CursorIcon::ResizeVertical),
            Dimension::Column(_) => (pointer.x, egui::CursorIcon::ResizeHorizontal),
        };
        let pixels = self
            .dimension
            .clamp_pixels(self.initial_pixels + (position - self.start_pointer) / self.zoom);
        let edge = self.edge + (pixels - self.initial_pixels) * self.zoom;
        ui.ctx().set_cursor_icon(cursor);
        let painter = ui.painter_at(grid);
        let stroke = Stroke::new(1.5_f32, ACCENT);
        match self.dimension {
            Dimension::Row(_) => painter.hline(grid.x_range(), edge, stroke),
            Dimension::Column(_) => painter.vline(edge, grid.y_range(), stroke),
        };
        let measure = painter.layout_no_wrap(
            format!("{pixels:.0} px"),
            egui::FontId::proportional(12.),
            INK,
        );
        let size = measure.size() + Vec2::new(12., 6.);
        let position = egui::pos2(
            (pointer.x + 10.).clamp(grid.left(), (grid.right() - size.x).max(grid.left())),
            (pointer.y + 10.).clamp(grid.top(), (grid.bottom() - size.y).max(grid.top())),
        );
        painter.rect_filled(egui::Rect::from_min_size(position, size), 4., ACCENT_BG);
        painter.galley(position + Vec2::new(6., 3.), measure, INK);
        pixels
    }

    pub(super) fn changed(self, pixels: f32) -> bool {
        (pixels - self.initial_pixels).abs() >= 0.5
    }
}

fn dropdown_button(
    ui: &mut egui::Ui,
    enabled: bool,
    text: &str,
    label: &str,
    width: f32,
) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("").min_size(Vec2::new(width, 22.)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let text_area = egui::Rect::from_min_max(
        response.rect.left_top() + Vec2::new(7., 0.),
        response.rect.right_bottom() - Vec2::new(20., 0.),
    );
    let color = if enabled { INK } else { MUTED };
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(12.),
        color,
        text_area.width(),
    );
    job.wrap.max_rows = 1;
    let text = ui.painter().layout_job(job);
    ui.painter_at(text_area).galley(
        text_area.left_center() - Vec2::new(0., text.size().y / 2.),
        text,
        color,
    );
    paint_icon(
        ui.painter(),
        response.rect.right_center() - Vec2::new(11., 0.),
        Icon::Down,
        MUTED,
    );
    response.on_hover_text(label)
}

fn workspace_check(ui: &mut egui::Ui, enabled: bool, value: &mut bool, label: &str) -> bool {
    ui.scope(|ui| {
        ui.spacing_mut().icon_width = 16.;
        ui.spacing_mut().icon_width_inner = 8.;
        if *value && enabled && ui.is_enabled() {
            let states = &mut ui.visuals_mut().widgets;
            for widget in [
                &mut states.inactive,
                &mut states.hovered,
                &mut states.active,
            ] {
                widget.bg_fill = ACCENT;
                widget.bg_stroke = Stroke::NONE;
                widget.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
                widget.corner_radius = CornerRadius::same(2);
            }
        }
        ui.add_enabled(
            enabled,
            egui::Checkbox::new(
                value,
                RichText::new(label).color(if enabled { INK } else { MUTED }),
            ),
        )
        .changed()
    })
    .inner
}

fn ribbon_group(
    ui: &mut egui::Ui,
    title: &str,
    width: f32,
    centered_controls_width: Option<f32>,
    controls: impl FnOnce(&mut egui::Ui),
) {
    let compact = ui.ctx().content_rect().width() < 900.;
    let width = match centered_controls_width {
        Some(controls_width) if compact => (width * 0.78).max(controls_width + 12.),
        _ => width,
    };
    let height = if compact {
        COMPACT_RIBBON_HEIGHT
    } else {
        RIBBON_HEIGHT
    };
    let size = Vec2::new(width, height);
    if ui.available_size_before_wrap().x < size.x {
        ui.end_row();
    }
    let group = ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing = Vec2::new(4., 3.);
        let top = ui.next_widget_position();
        let inset = centered_controls_width.map_or(10., |controls_width| {
            ((width - controls_width) / 2.).max(4.)
        });
        let controls_layout = if centered_controls_width.is_some() {
            Layout::left_to_right(Align::Center)
        } else {
            Layout::top_down(Align::Min)
        };
        let control_rect = egui::Rect::from_min_size(
            top + Vec2::new(inset, 0.),
            Vec2::new(
                (width - inset - 4.).max(1.),
                if compact { 55. } else { 67. },
            ),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(control_rect)
                .layout(controls_layout),
        );
        controls(&mut child);
        ui.painter().text(
            top + Vec2::new(width / 2., size.y - 2.),
            egui::Align2::CENTER_BOTTOM,
            title,
            egui::FontId::proportional(11.5),
            MUTED,
        );
    });
    let rect = group.response.rect;
    ui.painter().vline(
        rect.right() + 2.,
        (rect.top() + 3.)..=(rect.bottom() - 2.),
        Stroke::new(1_f32, RIBBON_SEPARATOR),
    );
}

fn tab_button(ui: &egui::Ui, label: &str, selected: bool) -> egui::Button<'static> {
    let font = grid_style::bold_font(13.);
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), INK)
        .size()
        .x;
    let text = RichText::new(label.to_owned()).size(13.);
    let text = if selected {
        text.font(font).color(ACCENT)
    } else {
        text
    };
    let button = egui::Button::new(text)
        .min_size(Vec2::new(
            text_width + 2. * ui.spacing().button_padding.x,
            28.,
        ))
        .frame_when_inactive(selected);
    if selected {
        button
            .fill(ACCENT_BG)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
    } else {
        button
    }
}

impl App {
    pub(super) fn show_workspace_chrome(
        &mut self,
        ctx: &egui::Context,
        ready: bool,
        editable: bool,
        editing: bool,
    ) -> Option<egui::Rect> {
        let quick_actions_below = self.preferences.quick_actions_below;
        let enabled = ready
            && !editing
            && self.formula_names.is_none()
            && self.pending_transition.is_none()
            && self.delete_dialog.is_none()
            && self.merge_confirmation.is_none();
        let use_name = editable
            && self.formula_names.is_none()
            && (enabled
                || self
                    .cell_editor
                    .as_ref()
                    .is_some_and(|editor| editor.insertion_range(ctx).is_some()));
        egui::TopBottomPanel::top("document")
            .frame(band(CHROME, 6))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(28.);
                    ui.spacing_mut().item_spacing.x = 4.;
                    let wide = ui.available_width() > 760.;
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(24.), Sense::hover());
                    ui.painter_at(mark).image(
                        self.brand_icon.id(),
                        mark,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        Color32::WHITE,
                    );
                    if wide {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.;
                            ui.label(RichText::new("Salvamento automático").size(12.).color(INK));
                            let (toggle, response) =
                                ui.allocate_exact_size(Vec2::new(35., 17.), Sense::hover());
                            response.on_hover_text("Salvamento automático indisponível.");
                            let painter = ui.painter_at(toggle);
                            painter.rect_filled(toggle, 8., Color32::WHITE);
                            painter.rect_stroke(
                                toggle,
                                8.,
                                Stroke::new(1_f32, CHROME_LINE),
                                egui::StrokeKind::Inside,
                            );
                            painter.circle_filled(
                                toggle.left_center() + Vec2::new(9., 0.),
                                6.,
                                DISABLED_INK,
                            );
                        });
                        ui.separator();
                    }
                    if !quick_actions_below {
                        self.show_quick_actions(ui, ctx, enabled, editable);
                        ui.separator();
                    }
                    let left = ui.available_width();
                    let window_width = if CUSTOM_WINDOW_CHROME { 130. } else { 0. };
                    let search_width = if left > 310. {
                        (left * 0.40).clamp(154., 288.)
                    } else {
                        29.
                    };
                    let search_start =
                        ctx.content_rect().left() + ctx.content_rect().width() * 0.51;
                    let title_width = (search_start - ui.next_widget_position().x)
                        .clamp(42., (left - window_width - search_width - 12.).max(42.));
                    let title_sense = if CUSTOM_WINDOW_CHROME {
                        Sense::click_and_drag()
                    } else {
                        Sense::hover()
                    };
                    let (caption, title_response) =
                        ui.allocate_exact_size(Vec2::new(title_width, 28.), title_sense);
                    let mut title_text = egui::text::LayoutJob::default();
                    title_text.wrap.max_width = title_width;
                    let font = grid_style::bold_font(12.5);
                    title_text.append(
                        &format!("{} · ", self.title),
                        0.,
                        egui::TextFormat::simple(font.clone(), INK),
                    );
                    title_text.append("RUSTCEL", 0., egui::TextFormat::simple(font, BRAND));
                    if self.history.is_dirty() {
                        title_text.append(
                            " · Alterações pendentes",
                            0.,
                            egui::TextFormat::simple(egui::FontId::proportional(12.), MUTED),
                        );
                    }
                    title_text.wrap.max_rows = 1;
                    let galley = ui.painter().layout_job(title_text);
                    ui.painter_at(caption).galley(
                        caption.left_center() - Vec2::new(0., galley.size().y / 2.),
                        galley,
                        INK,
                    );
                    let title = title_response.on_hover_text(&self.title);
                    let maximized = ctx.input(|input| input.viewport().maximized == Some(true));
                    if CUSTOM_WINDOW_CHROME {
                        if title.double_clicked_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        } else if title.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                    }
                    let search = if search_width > 40. {
                        ui.scope(|ui| {
                            ui.spacing_mut().interact_size.x = search_width;
                            inline_action(
                                ui,
                                enabled,
                                Icon::Search,
                                "Pesquisar na planilha (Ctrl+F)",
                                true,
                            )
                            .on_hover_text("Localizar na planilha")
                        })
                        .inner
                    } else {
                        icon_button(ui, enabled, Icon::Search, "Localizar · Ctrl+F")
                    };
                    if search.clicked() {
                        self.open_find_dialog(false);
                    }
                    if CUSTOM_WINDOW_CHROME {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 5.;
                            let size = Vec2::new(38., 28.);
                            if flat_icon(
                                ui,
                                self.task.is_none(),
                                Icon::Cancel,
                                "Fechar janela",
                                size,
                            )
                            .clicked()
                            {
                                self.request_window_close(ctx);
                            }
                            let (icon, label) = if maximized {
                                (Icon::Restore, "Restaurar janela")
                            } else {
                                (Icon::Maximize, "Maximizar janela")
                            };
                            if flat_icon(ui, true, icon, label, size).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                            }
                            if flat_icon(ui, true, Icon::Minimize, "Minimizar janela", size)
                                .clicked()
                            {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                        });
                    }
                });
            });

        if self.ribbon == Ribbon::Temporary
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.ribbon = Ribbon::Collapsed;
        }
        let tabs = egui::TopBottomPanel::top("command_tabs")
            .frame(band(CHROME, 0).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.;
                    ui.spacing_mut().button_padding.x = 10.;
                    let file = ui.add_enabled(
                        enabled || self.can_recover_view(),
                        tab_button(ui, "Arquivo", false),
                    );
                    egui::Popup::menu(&file)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| self.show_file_actions(ui, ctx, editable));
                    for (section, label) in Commands::SECTIONS {
                        let selected = self.commands == section;
                        let response = ui.add_enabled(enabled, tab_button(ui, label, selected));
                        if selected {
                            ui.painter().hline(
                                response.rect.x_range(),
                                response.rect.bottom() - 1.,
                                Stroke::new(2_f32, ACCENT),
                            );
                        }
                        if response.clicked() {
                            self.commands = section;
                            if self.ribbon == Ribbon::Collapsed {
                                self.ribbon = Ribbon::Temporary;
                            }
                        }
                    }
                    let detailed = ui.available_width() > 144.;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (icon, label) = match self.ribbon {
                            Ribbon::Expanded => (Icon::Up, "Recolher faixa"),
                            _ => (Icon::Down, "Fixar faixa expandida"),
                        };
                        let response = if detailed {
                            inline_action(ui, enabled, icon, label, false)
                        } else {
                            icon_button(ui, enabled, icon, label)
                        };
                        if response.clicked() {
                            self.ribbon = match self.ribbon {
                                Ribbon::Expanded => Ribbon::Collapsed,
                                _ => Ribbon::Expanded,
                            };
                        }
                    });
                });
            });

        let backing = egui::Frame::new()
            .fill(CHROME)
            .inner_margin(egui::Margin::symmetric(7, 1));
        let frame = band(RIBBON, 3)
            .inner_margin(egui::Margin::symmetric(5, 3))
            .corner_radius(6.);
        let overlay = match self.ribbon {
            Ribbon::Expanded => {
                egui::TopBottomPanel::top("command_groups")
                    .frame(backing)
                    .show(ctx, |ui| {
                        frame.show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            self.show_command_groups(ui, ctx, enabled, editable, use_name);
                        });
                    });
                None
            }
            Ribbon::Collapsed => None,
            Ribbon::Temporary => {
                let tab_rect = tabs.response.rect;
                let overlay = egui::Area::new(egui::Id::new("temporary_command_groups"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(tab_rect.left_bottom())
                    .default_size(Vec2::new(tab_rect.width(), 0.))
                    .constrain(false)
                    .fade_in(false)
                    .show(ctx, |ui| {
                        ui.set_width(tab_rect.width());
                        backing.show(ui, |ui| {
                            frame.show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                self.show_command_groups(ui, ctx, enabled, editable, use_name);
                            });
                        });
                    });
                let ribbon_rect = tab_rect.union(overlay.response.rect);
                let outside = ctx.input(|input| {
                    input.pointer.any_released()
                        && input
                            .pointer
                            .interact_pos()
                            .is_some_and(|pos| !ribbon_rect.contains(pos))
                });
                if outside && !egui::Popup::is_any_open(ctx) {
                    self.ribbon = Ribbon::Collapsed;
                    ctx.request_repaint();
                }
                Some(overlay.response.rect)
            }
        };
        if quick_actions_below {
            egui::TopBottomPanel::top("quick_access_below")
                .frame(band(CHROME, 2).inner_margin(egui::Margin::symmetric(8, 2)))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        self.show_quick_actions(ui, ctx, enabled, editable);
                    });
                });
        }
        overlay
    }

    fn show_command_groups(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        enabled: bool,
        editable: bool,
        use_name: bool,
    ) {
        ui.add_enabled_ui(enabled || self.commands == Commands::Formulas, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4., 5.);
                match self.commands {
                    Commands::Planilha => self.show_sheet_commands(ui, ctx, editable),
                    Commands::Inserir => self.show_insert_commands(ui, ctx, editable),
                    Commands::Pagina => self.show_page_commands(ui, editable),
                    Commands::Formulas => {
                        self.show_formula_commands(ui, ctx, enabled, editable && enabled, use_name)
                    }
                    Commands::Dados => self.show_data_commands(ui, ctx, editable),
                    Commands::Exibicao => self.show_view_commands(ui, editable),
                }
            });
        });
    }

    fn show_quick_actions(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        enabled: bool,
        editable: bool,
    ) {
        let actions = [
            ("Novo", Icon::New, enabled),
            ("Abrir", Icon::Open, enabled),
            ("Salvar", Icon::Save, enabled && editable),
            (
                "Desfazer",
                Icon::Undo,
                enabled && editable && self.history.available(false),
            ),
            (
                "Refazer",
                Icon::Redo,
                enabled && editable && self.history.available(true),
            ),
        ];
        for (index, (label, icon, available)) in actions.into_iter().enumerate() {
            if self.preferences.quick_actions[index]
                && icon_button(ui, available, icon, label).clicked()
            {
                match icon {
                    Icon::New => self.replace_book(ctx, BookSource::Blank),
                    Icon::Open => self.choose_file(ctx),
                    Icon::Save => self.save_current(ctx),
                    Icon::Undo => self.history(ctx, false),
                    Icon::Redo => self.history(ctx, true),
                    _ => unreachable!(),
                }
            }
        }
        let menu = icon_button(ui, enabled, Icon::Down, "Acesso rápido");
        egui::Popup::menu(&menu).show(|ui| {
            ui.set_min_width(210.);
            ui.label(RichText::new("Personalizar acesso rápido").strong());
            ui.separator();
            ui.spacing_mut().item_spacing.y = 5.;
            for (shown, (label, _, _)) in self.preferences.quick_actions.iter_mut().zip(actions) {
                workspace_check(ui, true, shown, label);
            }
            ui.separator();
            let placement = if self.preferences.quick_actions_below {
                "Mostrar acima da faixa"
            } else {
                "Mostrar abaixo da faixa"
            };
            if ui.button(placement).clicked() {
                self.preferences.quick_actions_below = !self.preferences.quick_actions_below;
                ui.close();
                ctx.request_repaint();
            }
            if ui.button("Restaurar acesso rápido").clicked() {
                self.preferences.quick_actions = super::ui_preferences::DEFAULT_QUICK_ACTIONS;
                self.preferences.quick_actions_below = false;
                ui.close();
                ctx.request_repaint();
            }
        });
    }

    fn show_file_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        ui.set_min_width(174.);
        ui.label(RichText::new("Arquivo").strong());
        ui.separator();
        for (label, icon, enabled) in [
            ("Novo", Icon::New, true),
            ("Abrir .xlsx", Icon::Open, true),
            ("Abrir exemplo", Icon::Grid, true),
            ("Salvar", Icon::Save, editable),
            ("Salvar como…", Icon::SaveAs, editable),
            (
                "Desfazer",
                Icon::Undo,
                editable && self.history.available(false),
            ),
            (
                "Refazer",
                Icon::Redo,
                editable && self.history.available(true),
            ),
        ] {
            if matches!(icon, Icon::Grid) {
                self.show_recent_files(ui, ctx);
            }
            if matches!(icon, Icon::Undo) {
                if inline_action(
                    ui,
                    self.task.is_none() && self.model.is_some(),
                    Icon::SaveAs,
                    "Exportar texto/CSV…",
                    false,
                )
                .clicked()
                {
                    self.open_text_export();
                    ui.close();
                }
                if inline_action(
                    ui,
                    self.task.is_none() && self.model.is_some(),
                    Icon::Print,
                    "Visualizar impressão",
                    false,
                )
                .on_hover_text("Ctrl+P")
                .clicked()
                {
                    self.open_print_preview();
                    ui.close();
                }
                ui.separator();
            }
            if inline_action(ui, enabled, icon, label, false).clicked() {
                match icon {
                    Icon::New => self.replace_book(ctx, BookSource::Blank),
                    Icon::Open => self.choose_file(ctx),
                    Icon::Grid => self.replace_book(ctx, BookSource::Example),
                    Icon::Save => self.save_current(ctx),
                    Icon::SaveAs => self.save_as(ctx),
                    Icon::Undo => self.history(ctx, false),
                    Icon::Redo => self.history(ctx, true),
                    _ => unreachable!(),
                }
                ui.close();
            }
        }
    }

    fn show_recent_files(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::CollapsingHeader::new("Arquivos recentes").show(ui, |ui| {
            if self.recent_files.is_empty() {
                ui.label("Nenhum arquivo recente.");
                return;
            }

            let mut open = None;
            let mut remove = None;
            egui::ScrollArea::vertical()
                .max_height(210.)
                .show(ui, |ui| {
                    for path in &self.recent_files {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.horizontal(|ui| {
                            let file = egui::Button::new(name.as_ref()).truncate();
                            if ui
                                .add_sized([204., 24.], file)
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                open = Some(path.clone());
                            }
                            if flat_icon(
                                ui,
                                true,
                                Icon::Cancel,
                                &format!("Remover {name} da lista"),
                                Vec2::new(24., 24.),
                            )
                            .clicked()
                            {
                                remove = Some(path.clone());
                            }
                        });
                    }
                });
            if let Some(path) = remove {
                self.change_recent(super::RecentAction::Remove(path));
            }
            if ui.button("Limpar lista").clicked() {
                self.change_recent(super::RecentAction::Clear);
            }
            if let Some(path) = open {
                self.replace_book(ctx, BookSource::File(path));
                ui.close_kind(egui::UiKind::Menu);
            }
        });
    }

    fn show_sheet_commands(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        let wide = ui.available_width() >= 1100.;
        let font_width = if wide { 112. } else { 98. };
        ui.spacing_mut().item_spacing.x = 3.;
        ribbon_group(ui, "Área de transferência", 135., None, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    if ribbon_tile(ui, editable, Icon::Clipboard, "Colar", ACCENT)
                        .on_hover_text("Ctrl+V")
                        .clicked()
                    {
                        self.paste_from_system(ctx, true);
                    }
                    let paste = flat_icon(
                        ui,
                        editable,
                        Icon::Down,
                        "Opções de colagem",
                        Vec2::new(52., 13.),
                    );
                    egui::Popup::menu(&paste).show(|ui| {
                        for (label, formatted) in [("Colar", true), ("Colar sem formatação", false)]
                        {
                            if ui.button(label).clicked() {
                                self.paste_from_system(ctx, formatted);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Transpor").clicked() {
                            self.paste_copied_cells_with(
                                ctx,
                                super::PasteChoice::All,
                                crate::book::PasteOptions {
                                    transpose: true,
                                    ..Default::default()
                                },
                                None,
                            );
                            ui.close();
                        }
                        if ui.button("Colar fórmulas").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::Formulas);
                            ui.close();
                        }
                        if ui.button("Colar valores").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::Values);
                            ui.close();
                        }
                        if ui.button("Colar fórmulas e formatos de número").clicked() {
                            self.paste_copied_cells(
                                ctx,
                                super::PasteChoice::FormulasAndNumberFormats,
                            );
                            ui.close();
                        }
                        if ui.button("Colar valores e formatos de número").clicked() {
                            self.paste_copied_cells(
                                ctx,
                                super::PasteChoice::ValuesAndNumberFormats,
                            );
                            ui.close();
                        }
                        if ui.button("Colar formatos").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::Formats);
                            ui.close();
                        }
                        if ui.button("Colar tudo, exceto bordas").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::AllExceptBorders);
                            ui.close();
                        }
                        if ui.button("Colar validação").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::Validation);
                            ui.close();
                        }
                        if ui.button("Colar larguras de coluna").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::ColumnWidths);
                            ui.close();
                        }
                        if ui.button("Colar vínculo").clicked() {
                            self.paste_copied_cells(ctx, super::PasteChoice::Link);
                            ui.close();
                        }
                        if ui
                            .button("Colar especial…")
                            .on_hover_text("Ctrl+Alt+V")
                            .clicked()
                        {
                            self.open_paste_special();
                            ui.close();
                        }
                    });
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let copy = inline_action(ui, true, Icon::Copy, "Copiar", false)
                        .on_hover_text("Ctrl+C");
                    if copy.clicked() {
                        self.copy_cells(ctx, self.selection(), false);
                    }
                    let options = flat_icon(
                        ui,
                        true,
                        Icon::Down,
                        "Opções de cópia",
                        Vec2::new(copy.rect.width(), 18.),
                    );
                    egui::Popup::menu(&options).show(|ui| {
                        if copy_visible_menu_item(ui).clicked() {
                            self.copy_cells(ctx, self.selection(), true);
                            ui.close();
                        }
                    });
                });
            });
        });
        let style = self.model.as_ref().and_then(|book| {
            book.get_style_for_cell(self.sheet, self.active.0, self.active.1)
                .ok()
        });
        ribbon_group(ui, "Fonte", font_width + 112., None, |ui| {
            if let Some(style) = &style {
                self.show_font_controls(ui, ctx, editable, &style.font, font_width);
            }
        });
        ribbon_group(ui, "Alinhamento", 128., None, |ui| {
            let alignment = style.as_ref().and_then(|style| style.alignment.as_ref());
            self.show_alignment_controls(ui, ctx, editable, alignment);
            self.show_merge_controls(ui, ctx, editable);
        });
        ribbon_group(ui, "Número", 143., None, |ui| {
            self.show_number_controls(
                ui,
                ctx,
                editable,
                style.as_ref().map(|style| style.num_fmt.as_str()),
            );
        });
        let (conditional, styles_width) = if wide {
            ("Formatação Condicional", 186.)
        } else {
            ("Condicional", 142.)
        };
        ribbon_group(ui, "Estilos", styles_width, None, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ribbon_menu_row(
                ui,
                self.model.is_some(),
                Icon::Conditional,
                conditional,
                |ui| {
                    for (label, mode) in [
                        ("Realçar por valor…", super::HighlightMode::Value),
                        ("Valores Duplicados…", super::HighlightMode::Frequency),
                        ("Nova Regra por Fórmula…", super::HighlightMode::Formula),
                    ] {
                        if ui.add_enabled(editable, egui::Button::new(label)).clicked() {
                            self.conditional_dialog = Some(super::ConditionalDialog::highlight(
                                self.selection(),
                                self.selection_areas.as_deref(),
                                mode,
                            ));
                            ui.close();
                        }
                    }
                    if ui.button("Gerenciar regras…").clicked() {
                        self.conditional_dialog = Some(super::ConditionalDialog::manage(None));
                        ui.close();
                    }
                },
            );
            ribbon_menu_row(ui, editable, Icon::CellStyles, "Estilos de Célula", |ui| {
                if let Some(style) = cell_style_gallery(ui) {
                    self.format_selection(ctx, self.selection(), style.patch());
                    ui.close();
                }
            });
        });
        self.show_home_cell_commands(ui, ctx, editable);
        ribbon_group(ui, "Edição", 113., None, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            if ribbon_action_row(ui, editable, Icon::Function, "AutoSoma", false)
                .on_hover_text("Alt+=")
                .clicked()
            {
                self.autosum(ctx);
            }
            ribbon_menu_row(ui, editable, Icon::Fill, "Preencher", |ui| {
                for (label, shortcut, direction) in [
                    ("Para baixo", "Ctrl+D", FillDirection::Down),
                    ("À direita", "Ctrl+R", FillDirection::Right),
                    ("Para cima", "", FillDirection::Up),
                    ("À esquerda", "", FillDirection::Left),
                ] {
                    if ui
                        .add(egui::Button::new(label).shortcut_text(shortcut))
                        .clicked()
                    {
                        self.fill_selection(ctx, direction);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Série…").clicked() {
                    self.open_series_dialog();
                    ui.close();
                }
            });
            ribbon_menu_row(ui, true, Icon::Search, "Localizar", |ui| {
                if ui
                    .add(egui::Button::new("Localizar…").shortcut_text("Ctrl+F"))
                    .clicked()
                {
                    self.open_find_dialog(false);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new("Substituir…").shortcut_text("Ctrl+H"),
                    )
                    .clicked()
                {
                    self.open_find_dialog(true);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Ir para…").shortcut_text("Ctrl+G"))
                    .clicked()
                {
                    self.address_draft = None;
                    self.go_to_dialog = Some(super::go_to::Dialog::new(String::new(), None));
                    ui.close();
                }
                if ui.button("Ir para especial…").clicked() {
                    self.address_draft = None;
                    self.go_to_dialog = Some(super::go_to::Dialog::special(
                        SpecialSelection::CurrentRegion,
                        None,
                    ));
                    ui.close();
                }
            });
        });
    }

    fn show_home_cell_commands(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        let range = self.selection();
        let has_visible_rows = self
            .filter_at_selection()
            .is_some_and(|filter| self.filter_visible_count(&filter) > 0);
        ribbon_group(ui, "Células", 104., None, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ribbon_menu_row(ui, editable, Icon::Rows, "Inserir", |ui| {
                if ui.button("Inserir linhas acima").clicked() {
                    self.edit_structure(
                        ctx,
                        StructureAxis::Rows,
                        range.top,
                        range.bottom,
                        StructureAction::Insert,
                    );
                    ui.close();
                }
                if ui.button("Inserir colunas à esquerda").clicked() {
                    self.edit_structure(
                        ctx,
                        StructureAxis::Columns,
                        range.left,
                        range.right,
                        StructureAction::Insert,
                    );
                    ui.close();
                }
                ui.separator();
                if ui.button("Nova planilha").clicked() {
                    self.tab_request(ctx, TabRequest::Add);
                    ui.close();
                }
            });
            ribbon_menu_row(ui, editable, Icon::Delete, "Excluir", |ui| {
                if ui.button("Excluir linhas da planilha").clicked() {
                    self.edit_structure(
                        ctx,
                        StructureAxis::Rows,
                        range.top,
                        range.bottom,
                        StructureAction::Delete,
                    );
                    ui.close();
                }
                if ui.button("Excluir colunas da planilha").clicked() {
                    self.edit_structure(
                        ctx,
                        StructureAxis::Columns,
                        range.left,
                        range.right,
                        StructureAction::Delete,
                    );
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        has_visible_rows,
                        egui::Button::new("Excluir linhas visíveis…"),
                    )
                    .clicked()
                {
                    self.open_delete_dialog();
                    ui.close();
                }
            });
            ribbon_menu_row(ui, editable, Icon::Borders, "Formatar", |ui| {
                if ui
                    .add(egui::Button::new("Formatar células…").shortcut_text("Ctrl+1"))
                    .clicked()
                {
                    self.open_format_dialog();
                    ui.close();
                }
                ui.separator();
                if ui.button("Altura da linha…").clicked() {
                    self.open_dimension_dialog(Dimension::Row(range.top), range.bottom);
                    ui.close();
                }
                if ui.button("AutoAjuste da Altura da Linha").clicked() {
                    self.fit_row_selection(ctx, None);
                    ui.close();
                }
                if ui.button("Largura da coluna…").clicked() {
                    self.open_dimension_dialog(Dimension::Column(range.left), range.right);
                    ui.close();
                }
                if ui.button("Ajustar largura da coluna").clicked() {
                    self.fit_column(ctx, self.active.1);
                    ui.close();
                }
                ui.separator();
                if ui.button("Ocultar linhas").clicked() {
                    self.edit_row_visibility(ctx, range.top, range.bottom, true);
                    ui.close();
                }
                if let Some((first, last)) = self.rows_to_reveal(range.top, range.bottom)
                    && ui.button("Reexibir linhas").clicked()
                {
                    self.edit_row_visibility(ctx, first, last, false);
                    ui.close();
                }
                if ui.button("Ocultar colunas").clicked() {
                    self.edit_column_visibility(range.left, range.right, true);
                    ui.close();
                }
                if let Some((first, last)) = self
                    .model
                    .as_ref()
                    .and_then(|book| book.columns_to_reveal(self.sheet, range.left, range.right))
                    && ui.button("Reexibir colunas").clicked()
                {
                    self.edit_column_visibility(first, last, false);
                    ui.close();
                }
            });
        });
    }

    fn show_font_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        editable: bool,
        font: &Font,
        name_width: f32,
    ) {
        let mut patch = FormatPatch::default();
        ui.horizontal(|ui| {
            let name = dropdown_button(ui, editable, &font.name, "Fonte da célula", name_width);
            egui::Popup::menu(&name).show(|ui| {
                for name in grid_style::WORKSHEET_FONTS {
                    if ui.selectable_label(font.name == name, name).clicked() {
                        patch.font_name = Some(name.into());
                        ui.close();
                    }
                }
            });
            let size = dropdown_button(ui, editable, &font.sz.to_string(), "Tamanho da fonte", 39.);
            egui::Popup::menu(&size).show(|ui| {
                for size in [6, 8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48, 72] {
                    if ui
                        .selectable_label(font.sz == size, size.to_string())
                        .clicked()
                    {
                        patch.font_size = Some(size);
                        ui.close();
                    }
                }
            });
            for (icon, tooltip, step) in [
                (Icon::FontMore, "Aumentar fonte", 1),
                (Icon::FontLess, "Diminuir fonte", -1),
            ] {
                let next = font.sz.saturating_add(step).clamp(6, 72);
                if flat_icon(
                    ui,
                    editable && next != font.sz,
                    icon,
                    tooltip,
                    Vec2::new(21., 23.),
                )
                .clicked()
                {
                    patch.font_size = Some(next);
                }
            }
        });
        ui.horizontal(|ui| {
            for (text, title, selected, target) in [
                (
                    RichText::new("N").font(grid_style::bold_font(13.)),
                    "Negrito",
                    font.b,
                    &mut patch.bold,
                ),
                (
                    RichText::new("I").italics(),
                    "Itálico",
                    font.i,
                    &mut patch.italic,
                ),
                (
                    RichText::new("S").underline(),
                    "Sublinhado",
                    font.u,
                    &mut patch.underline,
                ),
            ] {
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::selectable(selected, text)
                            .min_size(Vec2::new(22., 23.))
                            .frame_when_inactive(selected),
                    )
                    .on_hover_text(title)
                    .clicked()
                {
                    *target = Some(!selected);
                }
            }
            ui.separator();
            let borders = flat_icon(ui, editable, Icon::Borders, "Bordas", Vec2::new(24., 23.));
            egui::Popup::menu(&borders).show(|ui| {
                for (label, borders) in [
                    ("Todas as bordas", CellBorders::All),
                    ("Sem bordas", CellBorders::None),
                ] {
                    if ui.button(label).clicked() {
                        patch.borders = Some(borders);
                        ui.close();
                    }
                }
            });
            let fill = flat_icon(
                ui,
                editable,
                Icon::Paint,
                "Preenchimento",
                Vec2::new(24., 23.),
            );
            egui::Popup::menu(&fill).show(|ui| {
                for (label, color) in [
                    ("Sem preenchimento", ""),
                    ("Verde claro", "#E4F0E9"),
                    ("Amarelo claro", "#FFF2CC"),
                    ("Cinza claro", "#E8EAE3"),
                ] {
                    if ui.button(label).clicked() {
                        patch.fill = Some(color.into());
                        ui.close();
                    }
                }
            });
        });
        if !patch.is_empty() {
            self.format_selection(ctx, self.selection(), patch);
        }
    }

    fn show_alignment_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        editable: bool,
        alignment: Option<&ironcalc::base::types::Alignment>,
    ) {
        use HorizontalAlignment::*;
        let current = alignment.map(|style| &style.horizontal);
        let current_orientation =
            TextOrientation::from_xlsx(alignment.map_or(0, |style| style.text_rotation));
        let choices = [
            ("Alinhar à esquerda", Icon::AlignLeft, Left),
            ("Centralizar", Icon::AlignCenter, Center),
            ("Alinhar à direita", Icon::AlignRight, Right),
        ];
        let mut requested = None;
        let mut orientation = None;
        ui.horizontal(|ui| {
            for (label, icon, alignment) in &choices {
                let response = icon_button(ui, editable, *icon, label);
                if current == Some(alignment) {
                    ui.painter().rect_stroke(
                        response.rect.shrink(0.5),
                        2.,
                        Stroke::new(1_f32, ACCENT),
                        egui::StrokeKind::Inside,
                    );
                }
                if response.clicked() {
                    requested = Some(alignment.clone());
                }
            }
            let orient = icon_button(ui, editable, Icon::TextOrientation, "Orientação do texto");
            egui::Popup::menu(&orient).show(|ui| {
                use TextOrientation::*;
                for (label, mode) in [
                    ("Inclinar para cima", Degrees(45)),
                    ("Inclinar para baixo", Degrees(-45)),
                    ("Texto vertical", Stacked),
                    ("Girar texto para cima", Degrees(90)),
                    ("Girar texto para baixo", Degrees(-90)),
                    ("Horizontal", Degrees(0)),
                ] {
                    if ui
                        .selectable_label(mode == current_orientation, label)
                        .clicked()
                    {
                        orientation = Some(mode);
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .selectable_label(
                        current.is_none() || current == Some(&General),
                        "Alinhamento geral",
                    )
                    .clicked()
                {
                    requested = Some(General);
                    ui.close();
                }
                for (label, _, alignment) in choices {
                    if ui
                        .selectable_label(current == Some(&alignment), label)
                        .clicked()
                    {
                        requested = Some(alignment);
                        ui.close();
                    }
                }
                if ui.button("Formatar alinhamento…").clicked() {
                    self.open_format_dialog();
                    ui.close();
                }
            });
        });
        if requested.is_some() || orientation.is_some() {
            self.format_selection(
                ctx,
                self.selection(),
                FormatPatch {
                    alignment: requested,
                    orientation,
                    ..Default::default()
                },
            );
        }
    }

    fn show_merge_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        let range = self.selection();
        let width = range.right - range.left + 1;
        let height = range.bottom - range.top + 1;
        let mut matches = self
            .merged_cells()
            .iter()
            .filter(|merge| merge.intersects(range.top, range.left, width, height));
        let first = matches.next();
        let can_merge = first.is_none() && (width > 1 || height > 1);
        let single_merge = first.is_some_and(|merge| {
            (merge.row, merge.column, merge.width, merge.height)
                == (range.top, range.left, width, height)
        });
        let can_unmerge = first.is_some();
        let (label, tooltip, primary) = if single_merge {
            ("Desmesclar", "Desmesclar células", MergeAction::Unmerge)
        } else {
            ("Mesclar", "Mesclar e centralizar", MergeAction::Center)
        };
        ui.horizontal(|ui| {
            if inline_action(
                ui,
                editable && (can_merge || single_merge),
                Icon::Merge,
                label,
                false,
            )
            .on_hover_text(tooltip)
            .clicked()
            {
                self.merge_selection(ctx, primary);
            }
            let options = icon_button(ui, editable, Icon::Down, "Opções de mesclagem");
            egui::Popup::menu(&options).show(|ui| {
                for (label, action, enabled) in [
                    ("Mesclar e centralizar", MergeAction::Center, can_merge),
                    (
                        "Mesclar por linha",
                        MergeAction::Across,
                        can_merge && width > 1,
                    ),
                    ("Mesclar células", MergeAction::Cells, can_merge),
                    ("Desmesclar células", MergeAction::Unmerge, can_unmerge),
                ] {
                    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                        self.merge_selection(ctx, action);
                        ui.close();
                    }
                }
            });
        });
    }

    fn show_number_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        editable: bool,
        code: Option<&str>,
    ) {
        let current = code.and_then(NumberFormat::from_code);
        let label = current.as_ref().map_or("Personalizado", |format| {
            format_ui::preset_name(format.preset)
        });
        let mut patch = FormatPatch::default();
        let menu = dropdown_button(ui, editable, label, "Formato de número", 111.);
        egui::Popup::menu(&menu).show(|ui| {
            for (preset, decimals) in [
                (NumberPreset::General, 0),
                (NumberPreset::Number, 2),
                (NumberPreset::Currency, 2),
                (NumberPreset::Percentage, 0),
                (NumberPreset::Date, 0),
                (NumberPreset::DateTime, 0),
                (NumberPreset::Time, 0),
                (NumberPreset::Text, 0),
            ] {
                if ui
                    .selectable_label(
                        current
                            .as_ref()
                            .is_some_and(|format| format.preset == preset),
                        format_ui::preset_name(preset),
                    )
                    .clicked()
                {
                    patch.number = Some(NumberFormat {
                        preset,
                        decimals,
                        grouping: false,
                    });
                    ui.close();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 3.;
            for (text, tooltip, preset, decimals) in [
                ("R$", "Moeda", NumberPreset::Currency, 2),
                ("%", "Porcentagem", NumberPreset::Percentage, 0),
                (
                    ",00",
                    "Número com duas casas decimais",
                    NumberPreset::Number,
                    2,
                ),
            ] {
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new(text)
                            .min_size(Vec2::new(21., 23.))
                            .frame_when_inactive(false),
                    )
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    patch.number = Some(NumberFormat {
                        preset,
                        decimals,
                        grouping: false,
                    });
                }
            }
            ui.separator();
            for (icon, tooltip, adjustment) in [
                (
                    Icon::DecimalsMore,
                    "Aumentar casas decimais",
                    DecimalPlaces::Increase,
                ),
                (
                    Icon::DecimalsLess,
                    "Diminuir casas decimais",
                    DecimalPlaces::Decrease,
                ),
            ] {
                let available = current
                    .clone()
                    .and_then(|format| format.shifted_decimals(adjustment))
                    .is_some();
                if flat_icon(
                    ui,
                    editable && available,
                    icon,
                    tooltip,
                    Vec2::new(19., 23.),
                )
                .clicked()
                {
                    patch.decimal_places = Some(adjustment);
                }
            }
        });
        if !patch.is_empty() {
            self.format_selection(ctx, self.selection(), patch);
        }
    }

    fn show_insert_commands(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        ui.add_enabled_ui(editable, |ui| {
            ribbon_group(ui, "Tabelas", 151., Some(101.), |ui| {
                if ribbon_tile(ui, true, Icon::Grid, "Criar tabela…", ACCENT)
                    .on_hover_text("Ctrl+T")
                    .clicked()
                {
                    self.open_table_dialog(ctx);
                }
            });
            ribbon_group(ui, "Células", 170., Some(155.), |ui| {
                self.show_structure_commands(ui)
            });
            ribbon_group(ui, "Pasta de trabalho", 154., Some(103.), |ui| {
                if ribbon_tile(ui, true, Icon::New, "Nova planilha", INK).clicked() {
                    self.tab_request(ctx, TabRequest::Add);
                }
            });
            ribbon_group(ui, "Texto", 171., Some(150.), |ui| {
                if ribbon_tile(ui, true, Icon::Print, "Cabeçalho e Rodapé", ACCENT).clicked() {
                    self.open_page_setup(super::page_setup_ui::Tab::HeaderFooter);
                }
            });
        });
    }

    fn show_page_commands(&mut self, ui: &mut egui::Ui, editable: bool) {
        ribbon_group(ui, "Configuração da página", 570., Some(557.), |ui| {
            if ribbon_tile(ui, editable, Icon::Print, "Configurar Página", ACCENT).clicked() {
                self.open_page_setup(super::page_setup_ui::Tab::Page);
            }
            ribbon_menu(ui, true, Icon::Borders, "Área de impressão", |ui| {
                ui.set_max_width(330.);
                let area = self
                    .model
                    .as_ref()
                    .and_then(|book| book.print_area_reference(self.sheet));
                ui.label(area.as_deref().unwrap_or("Planilha inteira"));
                ui.separator();
                if ui
                    .add_enabled(editable, egui::Button::new("Definir área de impressão"))
                    .clicked()
                {
                    self.change_print_area(Some(self.selection()));
                    ui.close();
                }
                if ui
                    .add_enabled(
                        editable && area.is_some(),
                        egui::Button::new("Limpar área de impressão"),
                    )
                    .clicked()
                {
                    self.change_print_area(None);
                    ui.close();
                }
            });
            ribbon_menu(ui, editable, Icon::Print, "Quebras", |ui| {
                let has_manual = self.model.as_ref().is_some_and(|book| {
                    let (rows, columns) = book.page_breaks(self.sheet);
                    rows.iter().chain(columns).any(|entry| entry.manual)
                });
                for (text, action, available) in [
                    ("Inserir quebra de página", PageBreakAction::Insert, true),
                    (
                        "Remover quebra de página",
                        PageBreakAction::Remove,
                        has_manual,
                    ),
                    (
                        "Redefinir todas as quebras",
                        PageBreakAction::Reset,
                        has_manual,
                    ),
                ] {
                    if ui.add_enabled(available, egui::Button::new(text)).clicked() {
                        self.change_page_breaks(action);
                        ui.close();
                    }
                }
            });
            if ribbon_tile(ui, editable, Icon::Grid, "Imprimir Títulos", ACCENT).clicked() {
                self.open_print_titles();
            }
            ribbon_menu(ui, true, Icon::Print, "Impressão salva", |ui| {
                let print = self
                    .model
                    .as_ref()
                    .and_then(|book| book.print_settings(self.sheet));
                match print {
                    Some((area, titles)) => {
                        ui.label("Configuração preservada no arquivo");
                        ui.label(if area {
                            "Área de impressão definida"
                        } else {
                            "Área de impressão automática"
                        });
                        ui.label(if titles {
                            "Títulos de impressão definidos"
                        } else {
                            "Sem títulos de impressão"
                        });
                    }
                    None => {
                        ui.label("Nenhuma configuração de impressão na aba.");
                    }
                }
            });
        });
        ribbon_group(ui, "Opções da planilha", 201., Some(133.), |ui| {
            ui.vertical(|ui| {
                self.show_grid_option(ui, editable);
                self.show_heading_option(ui, editable);
            });
        });
    }

    fn show_formula_commands(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        enabled: bool,
        editable: bool,
        use_name: bool,
    ) {
        let width = ui.ctx().content_rect().width();
        let compact = width < 1100.;
        let library_width = if compact { 199. } else { 229. };
        ribbon_group(
            ui,
            "Biblioteca de funções",
            library_width,
            Some(185.),
            |ui| {
                let insert = ribbon_tile(ui, editable, Icon::Formula, "Inserir função", ACCENT);
                self.show_insert_function_menu(ctx, &insert);
                if ribbon_tile(ui, editable, Icon::Function, "AutoSoma", ACCENT)
                    .on_hover_text("Alt+=")
                    .clicked()
                {
                    self.autosum(ctx);
                }
            },
        );
        ribbon_group(ui, "Nomes definidos", 318., None, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    if inline_action(ui, enabled, Icon::Names, "Gerenciador de Nomes", false)
                        .on_hover_text("Ctrl+F3")
                        .clicked()
                    {
                        self.open_names(false);
                    }
                    if inline_action(ui, editable, Icon::Names, "Definir Nome", false).clicked() {
                        self.open_names(true);
                    }
                    if inline_action(ui, editable, Icon::Grid, "Criar a partir da Seleção", false)
                        .on_hover_text("Ctrl+Shift+F3")
                        .clicked()
                    {
                        self.open_selection_names();
                    }
                });
                if ribbon_tile(ui, use_name, Icon::Names, "Usar em Fórmula", ACCENT)
                    .on_hover_text("F3")
                    .clicked()
                {
                    self.open_formula_names(ctx);
                }
            });
        });
        ribbon_group(ui, "Auditoria de fórmulas", 311., None, |ui| {
            let height = if ui.ctx().content_rect().width() < 900. {
                13.
            } else {
                16.
            };
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(172., height * 4.),
                    Layout::top_down(Align::Min),
                    |ui| self.show_formula_trace_commands(ui, ctx, enabled, height),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().interact_size.y = height;
                    ui.spacing_mut().item_spacing.y = 0.;
                    ui.spacing_mut().button_padding.y = 0.;
                    if height == 13. {
                        ui.style_mut().override_font_id = Some(egui::FontId::proportional(11.5));
                    }
                    let mut show = self
                        .model
                        .as_ref()
                        .is_some_and(|book| book.sheet_shows_formulas(self.sheet));
                    if workspace_check(ui, enabled, &mut show, "Mostrar fórmulas") {
                        self.toggle_sheet_formulas();
                    }
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new("Janela de Inspeção")
                                .selected(self.watch_window.open),
                        )
                        .on_hover_text("Acompanhar valores e fórmulas de outras abas")
                        .clicked()
                    {
                        self.watch_window.open = !self.watch_window.open;
                    }
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new("Verificar erros…")
                                .wrap_mode(egui::TextWrapMode::Extend),
                        )
                        .on_hover_text("Abrir Verificação de Erros na aba atual")
                        .clicked()
                    {
                        self.start_formula_check(ctx, self.sheet);
                    }
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new("Avaliar fórmula…")
                                .wrap_mode(egui::TextWrapMode::Extend),
                        )
                        .on_hover_text("Acompanhar o cálculo da fórmula da célula ativa")
                        .clicked()
                    {
                        self.start_formula_evaluation(
                            ctx,
                            super::CellReferenceIndex {
                                sheet: self.sheet,
                                row: self.active.0,
                                column: self.active.1,
                            },
                            false,
                        );
                    }
                });
            });
        });
        let compact_calculation = width < 1160.;
        if !compact_calculation {
            let small_tiles = width < 1280.;
            let (edit_width, centering) = if small_tiles {
                (151., None)
            } else {
                (211., Some(178.))
            };
            ribbon_group(ui, "Edição de fórmulas", edit_width, centering, |ui| {
                let action = |ui: &mut egui::Ui, enabled, icon, label| {
                    if small_tiles {
                        inline_action(ui, enabled, icon, label, false)
                    } else {
                        let color = if matches!(icon, Icon::Formula) {
                            ACCENT
                        } else {
                            INK
                        };
                        ribbon_tile(ui, enabled, icon, label, color)
                    }
                };
                if action(ui, editable, Icon::Formula, "Editar fórmula")
                    .on_hover_text("F2")
                    .clicked()
                {
                    self.begin_cell_editor(ctx, super::EditorStart::Existing(None));
                }
                if action(ui, enabled, Icon::GoTo, "Ir para…")
                    .on_hover_text("Endereços e nomes definidos · Ctrl+G")
                    .clicked()
                {
                    self.go_to_dialog = Some(super::go_to::Dialog::new(String::new(), None));
                }
            });
        }
        ribbon_group(ui, "Cálculo", 151., None, |ui| {
            ui.vertical(|ui| {
                self.show_calculation_commands(ui, ctx, enabled, editable, compact_calculation)
            });
        });
    }

    fn show_calculation_commands(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        enabled: bool,
        editable: bool,
        compact: bool,
    ) {
        use rustcel::book::CalculationMode;
        ui.spacing_mut().item_spacing.y = 0.;
        let height = if ui.ctx().content_rect().width() < 900. {
            17.
        } else {
            20.
        };
        let calculation_commands = [
            ("Calcular agora", "F9", None),
            ("Calcular planilha", "Shift+F9", Some(self.sheet)),
        ];
        let menu = ribbon_action_row_at_height(
            ui,
            editable,
            Icon::Function,
            "Opções de cálculo",
            true,
            height,
        );
        if let Some(mut options) = self.model.as_ref().map(|book| book.calculation_options()) {
            egui::Popup::menu(&menu).show(|ui| {
                for (mode, label) in [
                    (CalculationMode::Automatic, "Automático"),
                    (
                        CalculationMode::Partial,
                        "Parcial (exceto tabelas de dados)",
                    ),
                    (CalculationMode::Manual, "Manual"),
                ] {
                    if ui.selectable_label(options.mode == mode, label).clicked() {
                        options.mode = mode;
                        self.change_calculation_options(ctx, options);
                        ui.close();
                    }
                }
                ui.separator();
                if workspace_check(
                    ui,
                    options.mode == CalculationMode::Manual,
                    &mut options.on_save,
                    "Recalcular antes de salvar",
                ) {
                    self.change_calculation_options(ctx, options);
                    ui.close();
                }
                if compact {
                    ui.separator();
                    for (label, shortcut, sheet) in calculation_commands {
                        if ui.button(label).on_hover_text(shortcut).clicked() {
                            self.calculate_now(ctx, sheet);
                            ui.close();
                        }
                    }
                }
            });
        }
        if compact {
            if ribbon_action_row_at_height(
                ui,
                editable,
                Icon::Formula,
                "Editar fórmula",
                false,
                height,
            )
            .on_hover_text("F2")
            .clicked()
            {
                self.begin_cell_editor(ctx, super::EditorStart::Existing(None));
            }
            if ribbon_action_row_at_height(ui, enabled, Icon::GoTo, "Ir para…", false, height)
                .on_hover_text("Endereços e nomes definidos · Ctrl+G")
                .clicked()
            {
                self.go_to_dialog = Some(super::go_to::Dialog::new(String::new(), None));
            }
            return;
        }
        for (label, shortcut, sheet) in calculation_commands {
            if ribbon_action_row_at_height(ui, enabled, Icon::Function, label, false, height)
                .on_hover_text(shortcut)
                .clicked()
            {
                self.calculate_now(ctx, sheet);
            }
        }
    }

    fn show_formula_trace_commands(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        enabled: bool,
        height: f32,
    ) {
        use rustcel::book::AuditDirection;
        ui.spacing_mut().item_spacing.y = 0.;
        ui.spacing_mut().interact_size.y = height;
        ui.spacing_mut().button_padding.y = 0.;
        for (icon, label, direction) in [
            (
                Icon::TraceIn,
                "Rastrear precedentes",
                AuditDirection::Precedents,
            ),
            (
                Icon::TraceOut,
                "Rastrear dependentes",
                AuditDirection::Dependents,
            ),
        ] {
            if ribbon_action_row_at_height(ui, enabled, icon, label, false, height).clicked() {
                self.trace_formula(ctx, direction);
            }
        }
        let available = enabled && self.formula_audit.visible_at(self.history.current);
        let remove = ribbon_action_row_at_height(
            ui,
            available,
            Icon::TraceRemove,
            "Remover setas",
            true,
            height,
        );
        egui::Popup::menu(&remove).show(|ui| {
            if ui.button("Remover todas as setas").clicked() {
                self.formula_audit.remove(None);
                ui.close();
            }
            if ui.button("Remover setas precedentes").clicked() {
                self.formula_audit.remove(Some(AuditDirection::Precedents));
                ui.close();
            }
            if ui.button("Remover setas dependentes").clicked() {
                self.formula_audit.remove(Some(AuditDirection::Dependents));
                ui.close();
            }
        });
        if ribbon_action_row_at_height(
            ui,
            available,
            Icon::GoTo,
            "Referências rastreadas…",
            false,
            height,
        )
        .clicked()
        {
            self.formula_audit.open_links();
        }
    }

    pub(super) fn show_insert_function_menu(
        &mut self,
        ctx: &egui::Context,
        button: &egui::Response,
    ) {
        egui::Popup::menu(button).show(|ui| {
            let Some(language) = self
                .model
                .as_ref()
                .and_then(|book| ironcalc::base::language::get_language(&book.get_language()).ok())
            else {
                return;
            };
            let functions = &language.functions;
            for (label, function) in [
                ("Soma", &functions.sum),
                ("Média", &functions.average),
                ("Se", &functions.r#if),
            ] {
                if ui.button(label).clicked() {
                    self.begin_cell_editor(ctx, super::EditorStart::Typed(format!("={function}(")));
                    ui.close();
                }
            }
        });
    }

    fn show_structure_commands(&mut self, ui: &mut egui::Ui) {
        let range = self.selection();
        for (label, icon, axis, first, last) in [
            (
                "Linhas…",
                Icon::Rows,
                StructureAxis::Rows,
                range.top,
                range.bottom,
            ),
            (
                "Colunas…",
                Icon::Columns,
                StructureAxis::Columns,
                range.left,
                range.right,
            ),
        ] {
            if ribbon_tile(ui, true, icon, label, INK).clicked() {
                self.structure_dialog = Some((axis, first, last));
            }
        }
    }

    fn show_outline_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("Subtotal…").clicked() {
            ui.close();
            self.open_subtotal_dialog(ctx);
            return;
        }
        ui.separator();
        let range = self.selection();
        let Some(book) = &self.model else { return };
        let outline = &book.workbook.worksheets[self.sheet as usize].outline;
        let mut request = None;
        for (axis, label, first, last, active) in [
            (
                OutlineAxis::Rows,
                "linhas",
                range.top,
                range.bottom,
                self.active.0,
            ),
            (
                OutlineAxis::Columns,
                "colunas",
                range.left,
                range.right,
                self.active.1,
            ),
        ] {
            let list = axis.list(outline);
            let after = axis.summary_after(outline);
            if ui.button(format!("Agrupar {label}")).clicked() {
                request = Some((axis, OutlineAction::Group(first, last)));
            }
            if ui
                .add_enabled(
                    list.max_depth() > 0,
                    egui::Button::new(format!("Desagrupar {label}")),
                )
                .clicked()
            {
                request = Some((axis, OutlineAction::Ungroup(first, last)));
            }
            if !list.groups().is_empty() {
                ui.menu_button(format!("Níveis de {label}"), |ui| {
                    for level in 1..=list.max_depth() + 1 {
                        if ui.button(format!("Mostrar nível {level}")).clicked() {
                            request = Some((axis, OutlineAction::ShowLevel(level)));
                        }
                    }
                    if let Some(group) = list.groups().iter().rev().copied().find(|group| {
                        group.summary(after) == active
                            || (group.first..=group.last).contains(&active)
                    }) {
                        let label = if group.collapsed {
                            "Expandir grupo da seleção"
                        } else {
                            "Recolher grupo da seleção"
                        };
                        if ui.button(label).clicked() {
                            request = Some((axis, OutlineAction::Toggle(group)));
                        }
                    }
                    if ui.button(format!("Limpar estrutura de {label}")).clicked() {
                        request = Some((axis, OutlineAction::Clear));
                    }
                });
            }
        }
        if let Some((axis, action)) = request {
            self.change_outline(ctx, axis, action);
            ui.close();
        }
    }

    fn show_data_commands(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, editable: bool) {
        ui.add_enabled_ui(editable, |ui| {
            let compact_import = ui.ctx().content_rect().width() < 1280.;
            if !compact_import {
                ribbon_group(ui, "Obter Dados", 130., Some(107.), |ui| {
                    if ribbon_tile(ui, true, Icon::Open, "De Texto/CSV…", ACCENT).clicked() {
                        self.pick_text_import(ctx);
                    }
                });
            }
            let filter = self.filter_at_selection();
            let visible = filter
                .as_ref()
                .map_or(0, |filter| self.filter_visible_count(filter));
            ribbon_group(ui, "Classificar e filtrar", 318., Some(232.), |ui| {
                if ribbon_tile(ui, true, Icon::Sort, "Classificar…", INK).clicked() {
                    self.open_sort_dialog(ctx);
                }
                let filter_icon = if filter.is_some() {
                    Icon::Filtered
                } else {
                    Icon::Filter
                };
                ribbon_menu(ui, true, filter_icon, "Filtrar", |ui| {
                    ui.horizontal(|ui| {
                        let input = ui.add(
                            egui::TextEdit::singleline(&mut self.filter_text)
                                .hint_text("Valor exato")
                                .desired_width(115.),
                        );
                        if ui.button("Aplicar").clicked()
                            || input.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            self.apply_exact_filter(ctx);
                            ui.close();
                        }
                    });
                    if ui.button("Escolher valores…").clicked() {
                        self.load_filter_values(ctx, false);
                        ui.close();
                    }
                    if ui.button("Filtrar por cor…").clicked() {
                        self.open_color_filter(ctx, None);
                        ui.close();
                    }
                    if ui.button("Condição…").clicked() {
                        self.open_condition_dialog();
                        ui.close();
                    }
                    if ui.button("Filtro Avançado…").clicked() {
                        self.open_advanced_filter(ctx);
                        ui.close();
                    }
                    self.show_active_filter_areas(ui);
                    ui.separator();
                    let (row, column) = self.active;
                    let has_auto_filter = self
                        .model
                        .as_ref()
                        .is_some_and(|book| book.auto_filter_enabled_at(self.sheet, row, column));
                    let label = if has_auto_filter {
                        "Remover AutoFiltro"
                    } else {
                        "Ativar AutoFiltro"
                    };
                    if ui
                        .add(egui::Button::new(label).shortcut_text("Ctrl+Shift+L"))
                        .clicked()
                    {
                        self.toggle_auto_filter(ctx);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            filter.is_some(),
                            egui::Button::new("Reaplicar filtro").shortcut_text("Ctrl+Alt+L"),
                        )
                        .clicked()
                    {
                        self.reapply_filter(ctx);
                        ui.close();
                    }
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let clear = ribbon_tile(
                        ui,
                        filter.is_some(),
                        Icon::ClearFilter,
                        "Limpar filtro",
                        INK,
                    )
                    .on_hover_text("Limpar o filtro da área selecionada");
                    if clear.clicked() {
                        self.clear_filter(ctx);
                    }
                    let has_active = self
                        .model
                        .as_ref()
                        .is_some_and(|book| book.has_active_filters(self.sheet));
                    let options = flat_icon(
                        ui,
                        has_active,
                        Icon::Down,
                        "Opções de limpeza de filtros",
                        Vec2::new(clear.rect.width(), 14.),
                    );
                    egui::Popup::menu(&options).show(|ui| {
                        if ui.button("Limpar todos os filtros da aba").clicked() {
                            self.clear_sheet_filters(ctx);
                            ui.close();
                        }
                    });
                });
            });
            let compact_outline = ui.ctx().content_rect().width() < 1450.;
            if !compact_outline {
                ribbon_group(ui, "Estrutura de Tópicos", 154., Some(110.), |ui| {
                    ribbon_menu(ui, true, Icon::Rows, "Agrupar", |ui| {
                        self.show_outline_menu(ui, ctx)
                    });
                });
            }
            let tables_title = if compact_outline {
                "Tabelas e estrutura"
            } else {
                "Tabelas"
            };
            ribbon_group(ui, tables_title, 231., Some(164.), |ui| {
                let table = self
                    .model
                    .as_ref()
                    .and_then(|book| book.totals_info(self.sheet, self.active.0, self.active.1));
                let tile_height = if ui.ctx().content_rect().width() < 900. {
                    13.
                } else {
                    16.
                };
                let action = |ui: &mut egui::Ui, enabled, icon, label| {
                    if compact_import || compact_outline {
                        ribbon_action_row_at_height(ui, enabled, icon, label, false, tile_height)
                    } else {
                        ribbon_tile(ui, enabled, icon, label, INK)
                    }
                };
                let buttons = |app: &mut App, ui: &mut egui::Ui| {
                    if action(ui, table.is_some(), Icon::Totals, "Totais…").clicked()
                        && let Some(table) = table
                    {
                        app.totals_dialog = Some(TotalsDialog {
                            visible: table.visible,
                            table,
                            anchor: app.active,
                            choice: None,
                        });
                    }
                    if action(ui, true, Icon::Grid, "Criar tabela…").clicked() {
                        app.open_table_dialog(ctx);
                    }
                    if compact_import && action(ui, true, Icon::Open, "De Texto/CSV…").clicked() {
                        app.pick_text_import(ctx);
                    }
                };
                if compact_outline || compact_import {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        buttons(self, ui);
                        if compact_outline {
                            let outline = ribbon_action_row_at_height(
                                ui,
                                true,
                                Icon::Rows,
                                "Estrutura de Tópicos",
                                true,
                                tile_height,
                            );
                            egui::Popup::menu(&outline).show(|ui| self.show_outline_menu(ui, ctx));
                        }
                    });
                } else {
                    buttons(self, ui);
                }
            });
            let has_filter = filter.is_some();
            let width = if has_filter { 305. } else { 206. };
            let controls_width = if has_filter { 293. } else { 161. };
            ribbon_group(ui, "Registros", width, Some(controls_width), |ui| {
                if ribbon_tile(
                    ui,
                    visible > 0,
                    Icon::Delete,
                    "Excluir linhas visíveis",
                    DELETE_INK,
                )
                .clicked()
                {
                    self.open_delete_dialog();
                }
                if has_filter {
                    let count = if visible == 1 {
                        "1 linha visível".to_owned()
                    } else {
                        format!("{visible} linhas visíveis")
                    };
                    let text = ui.painter().layout_no_wrap(
                        count.clone(),
                        egui::FontId::proportional(12.),
                        MUTED,
                    );
                    let (rect, response) =
                        ui.allocate_exact_size(text.size() + Vec2::new(14., 4.), Sense::hover());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, count.as_str())
                    });
                    ui.painter().rect_filled(rect, 3., HEADER);
                    ui.painter()
                        .galley(rect.min + Vec2::new(7., 2.), text, MUTED);
                }
            });
            ribbon_group(ui, "Ferramentas de Dados", 206., None, |ui| {
                let height = if ui.ctx().content_rect().width() < 900. {
                    14.
                } else {
                    16.
                };
                let spacing = ui.spacing_mut();
                spacing.item_spacing.y = 1.;
                spacing.interact_size.y = height;
                spacing.button_padding.y = 0.;
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new((ui.available_width() - 26.).max(100.), height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if ribbon_action_row_at_height(
                                ui,
                                true,
                                Icon::Validation,
                                "Validação de Dados",
                                false,
                                height,
                            )
                            .clicked()
                            {
                                self.open_validation_setup();
                            }
                        },
                    );
                    let menu = ui.add(
                        egui::Button::new("")
                            .min_size(Vec2::new(20., height))
                            .frame_when_inactive(false),
                    );
                    menu.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            true,
                            "Opções de validação de dados",
                        )
                    });
                    paint_icon_sized(ui.painter(), menu.rect.center(), Icon::Down, INK, 0.75);
                    let has_rules = self
                        .model
                        .as_ref()
                        .is_some_and(|book| book.has_validation(self.sheet));
                    let has_circles = self
                        .validation_sheet_id()
                        .is_some_and(|id| self.validation_circles.contains_key(&id));
                    egui::Popup::menu(&menu).show(|ui| {
                        if ui.button("Validação de Dados…").clicked() {
                            self.open_validation_setup();
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_rules, egui::Button::new("Circular Dados Inválidos"))
                            .clicked()
                        {
                            self.start_validation_check(ctx, true);
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                has_circles,
                                egui::Button::new("Limpar Círculos de Validação"),
                            )
                            .clicked()
                        {
                            self.clear_validation_circles();
                            ui.close();
                        }
                    });
                });
                for (icon, label) in [
                    (Icon::TextColumns, "Texto para Colunas"),
                    (Icon::RemoveDuplicates, "Remover Duplicatas"),
                ] {
                    if ribbon_action_row_at_height(ui, true, icon, label, false, height).clicked() {
                        match icon {
                            Icon::TextColumns => self.open_text_columns(),
                            Icon::RemoveDuplicates => self.open_duplicates_dialog(ctx),
                            _ => unreachable!(),
                        }
                    }
                }
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(88., height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if ribbon_action_row_at_height(
                                ui,
                                true,
                                Icon::Consolidate,
                                "Consolidar",
                                false,
                                height,
                            )
                            .clicked()
                            {
                                self.open_consolidation();
                            }
                        },
                    );
                    let hypotheses = ribbon_action_row_at_height(
                        ui,
                        true,
                        Icon::WhatIf,
                        "Hipóteses",
                        true,
                        height,
                    )
                    .on_hover_text("Análise de Hipóteses");
                    egui::Popup::menu(&hypotheses).show(|ui| {
                        if ui.button("Gerenciador de Cenários…").clicked() {
                            self.open_scenarios();
                            ui.close();
                        }
                        if ui.button("Atingir Meta…").clicked() {
                            self.open_goal_seek();
                            ui.close();
                        }
                        if ui.button("Tabela de Dados…").clicked() {
                            self.open_data_table();
                            ui.close();
                        }
                    });
                });
            });
        });
    }

    fn show_active_filter_areas(&mut self, ui: &mut egui::Ui) {
        let Some(book) = &self.model else { return };
        let areas = book.active_filter_areas(self.sheet);
        let clicked = ui
            .add_enabled_ui(!areas.is_empty(), |ui| {
                ui.menu_button("Filtros ativos", |ui| {
                    ui.set_width(255.);
                    ScrollArea::vertical()
                        .max_height(240.)
                        .show(ui, |ui| {
                            let mut target = None;
                            for area in areas {
                                let range = area.range;
                                let anchor = (range.top, area.active_column);
                                let label =
                                    filter_area_label(area.table.unwrap_or("AutoFiltro"), range);
                                let current = (range.top..=range.bottom).contains(&self.active.0)
                                    && (range.left..=range.right).contains(&self.active.1);
                                if ui
                                    .add(egui::Button::selectable(current, &label).truncate())
                                    .on_hover_text(label)
                                    .clicked()
                                {
                                    let range = GridRange::between(anchor, anchor);
                                    target = Some(go_to::Target {
                                        sheet: self.sheet,
                                        range,
                                    });
                                    ui.close();
                                }
                            }
                            target
                        })
                        .inner
                })
                .inner
                .flatten()
            })
            .inner;
        if let Some(target) = clicked {
            if let Err(error) = self.go_to_target(target) {
                self.status = error;
            }
            ui.close();
        }
    }

    fn show_grid_option(&mut self, ui: &mut egui::Ui, editable: bool) {
        let (zoom, mut grid_lines) = self.sheet_view();
        if workspace_check(ui, editable, &mut grid_lines, "Linhas de grade") {
            self.change_sheet_view(zoom, grid_lines);
        }
    }

    fn show_heading_option(&mut self, ui: &mut egui::Ui, editable: bool) {
        let mut headings = self
            .model
            .as_ref()
            .is_none_or(|book| book.sheet_headings(self.sheet));
        if workspace_check(ui, editable, &mut headings, "Títulos") {
            self.change_sheet_headings(headings);
        }
    }

    pub(super) fn open_zoom_dialog(&mut self) {
        self.zoom_dialog = Some(ZoomDialog::new(self.sheet_view().0));
    }

    pub(super) fn show_zoom_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.zoom_dialog else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::new("worksheet_zoom")).show(ctx, |ui| {
            ui.set_width(268.);
            ui.heading("Zoom da planilha");
            ui.separator();
            for level in ZOOM_LEVELS {
                ui.radio_value(
                    &mut dialog.choice,
                    ZoomChoice::Level(level),
                    format!("{level}%"),
                );
            }
            ui.radio_value(
                &mut dialog.choice,
                ZoomChoice::Selection,
                "Ajustar à seleção",
            );
            ui.horizontal(|ui| {
                let label = ui.radio_value(&mut dialog.choice, ZoomChoice::Custom, "Personalizado");
                let field = ui
                    .add(egui::TextEdit::singleline(&mut dialog.percent).desired_width(55.))
                    .labelled_by(label.id);
                if std::mem::take(&mut dialog.focus) || label.clicked() {
                    field.request_focus();
                    super::go_to::select_text(&field, &dialog.percent);
                }
                if field.changed() {
                    dialog.choice = ZoomChoice::Custom;
                }
                ui.label("%");
            });
            let chosen = match dialog.choice {
                ZoomChoice::Custom => {
                    let value = dialog.percent.trim();
                    value
                        .strip_suffix('%')
                        .unwrap_or(value)
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|value| (MIN_ZOOM..=MAX_ZOOM).contains(value))
                        .map(ZoomChoice::Level)
                }
                choice => Some(choice),
            };
            if chosen.is_none() {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Informe um valor de {MIN_ZOOM}% a {MAX_ZOOM}%."),
                );
            }
            ui.separator();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let apply = ui
                    .add_enabled(chosen.is_some(), egui::Button::new("OK"))
                    .clicked();
                let cancel = ui.button("Cancelar").clicked();
                let confirmed = apply || ui.input(|input| input.key_pressed(egui::Key::Enter));
                (chosen.filter(|_| confirmed && !cancel), cancel)
            })
            .inner
        });
        let (choice, cancel) = modal.inner;
        if cancel || modal.should_close() {
            self.zoom_dialog = None;
        } else if let Some(choice) = choice {
            self.zoom_dialog = None;
            match choice {
                ZoomChoice::Selection => self.zoom_to_selection(),
                ZoomChoice::Level(level) => self.change_sheet_view(level, self.sheet_view().1),
                ZoomChoice::Custom => unreachable!("custom values have been parsed"),
            }
        }
    }

    fn show_view_commands(&mut self, ui: &mut egui::Ui, editable: bool) {
        ribbon_group(ui, "Modos de Exibição", 200., Some(155.), |ui| {
            let preview = self.page_break_view_enabled();
            let enabled = self.model.is_some() && self.task.is_none() && self.cell_editor.is_none();
            for (icon, label, mode) in [
                (Icon::Grid, "Normal", false),
                (Icon::PageBreakView, "Quebra de Página", true),
            ] {
                let color = if mode == preview { ACCENT } else { INK };
                let response = ribbon_tile(ui, enabled, icon, label, color);
                if mode == preview {
                    ui.painter().line_segment(
                        [
                            response.rect.left_bottom() + Vec2::new(10., -4.),
                            response.rect.right_bottom() + Vec2::new(-10., -4.),
                        ],
                        Stroke::new(2_f32, ACCENT),
                    );
                }
                if response.clicked() {
                    self.set_page_break_view(mode);
                }
            }
        });
        ribbon_group(ui, "Mostrar", 184., Some(145.), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().interact_size.y = 17.;
                ui.spacing_mut().item_spacing.y = 2.;
                workspace_check(
                    ui,
                    true,
                    &mut self.preferences.formula_bar_visible,
                    "Barra de fórmulas",
                );
                self.show_grid_option(ui, editable);
                self.show_heading_option(ui, editable);
            });
        });
        ribbon_group(ui, "Zoom", 272., Some(234.), |ui| {
            if ribbon_tile(ui, editable, Icon::Search, "Zoom", ACCENT)
                .on_hover_text("Escolher zoom da planilha")
                .clicked()
            {
                self.open_zoom_dialog();
            }
            if ribbon_tile(ui, editable, Icon::Zoom100, "100%", ACCENT)
                .on_hover_text("Voltar ao tamanho normal")
                .clicked()
            {
                self.change_sheet_view(rustcel::book::DEFAULT_ZOOM, self.sheet_view().1);
            }
            if ribbon_tile(ui, editable, Icon::ZoomSelection, "Zoom na Seleção", ACCENT)
                .on_hover_text("Enquadrar as células selecionadas na grade")
                .clicked()
            {
                self.zoom_to_selection();
            }
        });
        ribbon_group(ui, "Janela", 158., Some(126.), |ui| {
            let (rows, columns) = self.frozen_panes();
            let panes = ribbon_tile(ui, editable, Icon::FreezePanes, "Congelar Painéis", ACCENT)
                .on_hover_text("Manter linhas e colunas visíveis ao rolar a planilha");
            paint_icon_sized(
                ui.painter(),
                egui::pos2(panes.rect.center().x, panes.rect.bottom() - 4.),
                Icon::Down,
                if editable { MUTED } else { DISABLED_INK },
                0.7,
            );
            egui::Popup::menu(&panes).show(|ui| {
                let (row, column) = self.active;
                let mut action = if rows > 0 || columns > 0 {
                    ui.button("Descongelar painéis").clicked().then_some((0, 0))
                } else {
                    ui.add_enabled(
                        (row, column) != (1, 1),
                        egui::Button::new("Congelar acima e à esquerda"),
                    )
                    .clicked()
                    .then_some((row - 1, column - 1))
                };
                if ui.button("Congelar linha superior").clicked() {
                    action = Some((1, 0));
                }
                if ui.button("Congelar primeira coluna").clicked() {
                    action = Some((0, 1));
                }
                if let Some((rows, columns)) = action {
                    self.set_frozen_panes(rows, columns);
                    ui.close();
                }
            });
        });
        ribbon_group(ui, "Navegação", 120., Some(64.), |ui| {
            if ribbon_tile(ui, true, Icon::GoTo, "Ir para…", INK)
                .on_hover_text("Ctrl+G ou F5")
                .clicked()
            {
                self.go_to_dialog = Some(super::go_to::Dialog::new(String::new(), None));
            }
        });
    }
}
