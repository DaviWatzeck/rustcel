use super::{
    egui,
    filter_ui::{icon_label, icon_sample},
    number_to_column,
};
use rustcel::{
    book::{SortAppearance, SortDirection, SortLevel, SortOrder, SortOrientation, SortTarget},
    filter::{ColorFilterKind, IconFilter},
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Value,
    Fill,
    Font,
    Icon,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Value => "Valores de célula",
            Self::Fill => "Cor da célula",
            Self::Font => "Cor da fonte",
            Self::Icon => "Ícone de célula",
        }
    }

    fn color_kind(self) -> ColorFilterKind {
        if self == Self::Fill {
            ColorFilterKind::Fill
        } else {
            ColorFilterKind::Font
        }
    }
}

#[derive(Clone)]
struct LevelDraft {
    column: i32,
    mode: Mode,
    direction: SortDirection,
    rgb: Option<Option<u32>>,
    icon: Option<IconFilter>,
    last: bool,
}

impl LevelDraft {
    fn new(column: i32) -> Self {
        Self {
            column,
            mode: Mode::Value,
            direction: SortDirection::Ascending,
            rgb: None,
            icon: None,
            last: false,
        }
    }

    fn saved(level: SortLevel) -> Self {
        let mut draft = Self::new(level.column);
        match level.order {
            SortOrder::Value(direction) => draft.direction = direction,
            SortOrder::Color { kind, rgb, last } => {
                draft.mode = if kind == ColorFilterKind::Fill {
                    Mode::Fill
                } else {
                    Mode::Font
                };
                draft.rgb = Some(rgb);
                draft.last = last;
            }
            SortOrder::Icon { icon, last } => {
                draft.mode = Mode::Icon;
                draft.icon = Some(icon);
                draft.last = last;
            }
        }
        draft
    }

    fn complete(&self) -> Option<SortLevel> {
        let order = match self.mode {
            Mode::Value => SortOrder::Value(self.direction),
            Mode::Fill | Mode::Font => SortOrder::Color {
                kind: self.mode.color_kind(),
                rgb: self.rgb?,
                last: self.last,
            },
            Mode::Icon => SortOrder::Icon {
                icon: self.icon?,
                last: self.last,
            },
        };
        Some(SortLevel {
            column: self.column,
            order,
        })
    }

    fn show_order(
        &mut self,
        ui: &mut egui::Ui,
        options: Option<&SortAppearance>,
        horizontal: bool,
    ) {
        if self.mode == Mode::Value {
            let label = |direction| {
                if direction == SortDirection::Ascending {
                    "Crescente"
                } else {
                    "Decrescente"
                }
            };
            egui::ComboBox::from_id_salt("ordem_valor")
                .width(144.)
                .selected_text(label(self.direction))
                .show_ui(ui, |ui| {
                    for direction in [SortDirection::Ascending, SortDirection::Descending] {
                        ui.selectable_value(&mut self.direction, direction, label(direction));
                    }
                });
            return;
        }
        let Some(options) = options else {
            ui.spinner();
            return;
        };
        if self.mode == Mode::Icon {
            self.icon = self.icon.or_else(|| options.icons.first().copied());
            let label = self
                .icon
                .map_or_else(|| "Nenhum ícone disponível".into(), icon_label);
            egui::ComboBox::from_id_salt("ordem_icone")
                .width(144.)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for &icon in &options.icons {
                        ui.horizontal(|ui| {
                            icon_sample(ui, icon);
                            ui.selectable_value(&mut self.icon, Some(icon), icon_label(icon));
                        });
                    }
                });
        } else {
            let kind = self.mode.color_kind();
            let colors = if kind == ColorFilterKind::Fill {
                &options.fills
            } else {
                &options.fonts
            };
            self.rgb = self
                .rgb
                .or_else(|| colors.iter().copied().find(Option::is_some))
                .or_else(|| colors.first().copied());
            let label = self.rgb.map_or_else(
                || "Nenhuma cor disponível".into(),
                |rgb| color_label(kind, rgb),
            );
            egui::ComboBox::from_id_salt("ordem_cor")
                .width(144.)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(212.).show_rows(
                        ui,
                        23.,
                        colors.len(),
                        |ui, rows| {
                            for &rgb in &colors[rows] {
                                ui.horizontal(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(18., 14.),
                                        egui::Sense::hover(),
                                    );
                                    let fill = rgb.map_or(egui::Color32::WHITE, |rgb| {
                                        egui::Color32::from_rgb(
                                            (rgb >> 16) as u8,
                                            (rgb >> 8) as u8,
                                            rgb as u8,
                                        )
                                    });
                                    ui.painter().rect(
                                        rect,
                                        2.,
                                        fill,
                                        egui::Stroke::new(1., super::workspace_ui::CHROME_LINE),
                                        egui::StrokeKind::Inside,
                                    );
                                    ui.selectable_value(
                                        &mut self.rgb,
                                        Some(rgb),
                                        color_label(kind, rgb),
                                    );
                                });
                            }
                        },
                    );
                });
        }
        let (first, last) = if horizontal {
            ("À esquerda", "À direita")
        } else {
            ("No topo", "No final")
        };
        egui::ComboBox::from_id_salt("posicao")
            .width(86.)
            .selected_text(if self.last { last } else { first })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.last, false, first);
                ui.selectable_value(&mut self.last, true, last);
            });
    }
}

fn color_label(kind: ColorFilterKind, rgb: Option<u32>) -> String {
    rgb.map_or_else(
        || {
            if kind == ColorFilterKind::Fill {
                "Sem preenchimento".into()
            } else {
                "Automática".into()
            }
        },
        |rgb| format!("#{rgb:06X}"),
    )
}

pub(super) type AppearanceKey = (i32, bool, SortOrientation);

pub(super) struct SortDialog {
    pub target: SortTarget,
    columns: Vec<(i32, String)>,
    active: (i32, i32),
    rows: Vec<LevelDraft>,
    selected: usize,
    appearance: HashMap<AppearanceKey, SortAppearance>,
}

pub(super) enum Action {
    Apply(Vec<SortLevel>),
    Load(AppearanceKey),
    Cancel,
}

impl SortDialog {
    pub fn new(
        mut target: SortTarget,
        columns: Vec<(i32, String)>,
        active: (i32, i32),
        saved: Option<Vec<SortLevel>>,
    ) -> Self {
        if target.area.top == target.area.bottom && target.allows_horizontal() {
            target.orientation = SortOrientation::Columns;
        }
        let key = match target.orientation {
            SortOrientation::Rows => active.1.clamp(target.area.left, target.area.right),
            SortOrientation::Columns => active.0.clamp(target.area.top, target.area.bottom),
        };
        let rows = saved.map_or_else(
            || vec![LevelDraft::new(key)],
            |levels| levels.into_iter().map(LevelDraft::saved).collect(),
        );
        Self {
            target,
            columns,
            active,
            rows,
            selected: 0,
            appearance: HashMap::new(),
        }
    }

    pub fn load(&mut self, key: AppearanceKey, appearance: SortAppearance) {
        self.appearance.insert(key, appearance);
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("sort_values")).show(ctx, |ui| {
            ui.set_width(676.);
            let area = self.target.area;
            let left = number_to_column(area.left).unwrap();
            let right = number_to_column(area.right).unwrap();
            ui.heading(format!(
                "Classificar {left}{}:{right}{}",
                area.top, area.bottom
            ));
            let previous = self.target.orientation;
            if self.target.allows_horizontal() {
                ui.horizontal(|ui| {
                    ui.label("Orientação");
                    egui::ComboBox::from_id_salt("orientacao")
                        .selected_text(if self.target.orientation == SortOrientation::Columns {
                            "Da esquerda para a direita"
                        } else {
                            "De cima para baixo"
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.target.orientation,
                                SortOrientation::Rows,
                                "De cima para baixo",
                            );
                            ui.selectable_value(
                                &mut self.target.orientation,
                                SortOrientation::Columns,
                                "Da esquerda para a direita",
                            );
                        });
                });
            }
            let horizontal = self.target.orientation == SortOrientation::Columns;
            if previous != self.target.orientation {
                let key = if horizontal {
                    self.active.0.clamp(area.top, area.bottom)
                } else {
                    self.active.1.clamp(area.left, area.right)
                };
                self.rows = vec![LevelDraft::new(key)];
                self.selected = 0;
            }
            if (horizontal && self.target.grouped_columns)
                || (!horizontal && self.target.grouped_rows)
            {
                ui.label("Os resumos definem a ordem. Os detalhes acompanham o grupo.");
            }
            if !horizontal
                && ui
                    .add_enabled(
                        !self.target.fixed_header,
                        egui::Checkbox::new(
                            &mut self.target.has_header,
                            "A primeira linha é o cabeçalho",
                        ),
                    )
                    .changed()
            {
                for row in &mut self.rows {
                    row.rgb = None;
                    row.icon = None;
                }
            }
            let has_header = !horizontal && (self.target.has_header || self.target.fixed_header);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Adicionar nível").clicked() {
                    let current = self.rows[self.selected].column;
                    let mut keys = if horizontal {
                        area.top..=area.bottom
                    } else {
                        area.left..=area.right
                    };
                    let next = keys
                        .find(|key| !self.rows.iter().any(|row| row.column == *key))
                        .unwrap_or(current);
                    self.rows.insert(self.selected + 1, LevelDraft::new(next));
                    self.selected += 1;
                }
                if ui.button("Copiar nível").clicked() {
                    self.rows
                        .insert(self.selected + 1, self.rows[self.selected].clone());
                    self.selected += 1;
                }
                if ui
                    .add_enabled(self.rows.len() > 1, egui::Button::new("Excluir nível"))
                    .clicked()
                {
                    self.rows.remove(self.selected);
                    self.selected = self.selected.min(self.rows.len() - 1);
                }
                if ui
                    .add_enabled(self.selected > 0, egui::Button::new("Subir nível"))
                    .clicked()
                {
                    self.rows.swap(self.selected, self.selected - 1);
                    self.selected -= 1;
                }
                if ui
                    .add_enabled(
                        self.selected + 1 < self.rows.len(),
                        egui::Button::new("Descer nível"),
                    )
                    .clicked()
                {
                    self.rows.swap(self.selected, self.selected + 1);
                    self.selected += 1;
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(290.)
                .show(ui, |ui| {
                    for (index, level) in self.rows.iter_mut().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.horizontal(|ui| {
                                let title = if index == 0 {
                                    "Classificar por"
                                } else {
                                    "Depois por"
                                };
                                if ui
                                    .add(
                                        egui::Button::selectable(self.selected == index, title)
                                            .min_size(egui::vec2(96., 20.)),
                                    )
                                    .clicked()
                                {
                                    self.selected = index;
                                }
                                let previous = (level.column, level.mode);
                                let title = if horizontal {
                                    format!("Linha {}", level.column)
                                } else {
                                    self.columns
                                        .iter()
                                        .find(|(column, _)| *column == level.column)
                                        .map_or_else(String::new, |(column, name)| {
                                            if has_header || name.is_empty() {
                                                name.clone()
                                            } else {
                                                number_to_column(*column).unwrap()
                                            }
                                        })
                                };
                                egui::ComboBox::from_id_salt("coluna")
                                    .selected_text(title)
                                    .width(132.)
                                    .show_ui(ui, |ui| {
                                        if horizontal {
                                            let row_count = (area.bottom - area.top + 1) as usize;
                                            egui::ScrollArea::vertical()
                                                .max_height(250.)
                                                .show_rows(ui, 20., row_count, |ui, indices| {
                                                    for index in indices {
                                                        let row = area.top + index as i32;
                                                        ui.selectable_value(
                                                            &mut level.column,
                                                            row,
                                                            format!("Linha {row}"),
                                                        );
                                                    }
                                                });
                                        } else {
                                            for (column, name) in &self.columns {
                                                let label = if has_header {
                                                    name.clone()
                                                } else {
                                                    number_to_column(*column).unwrap()
                                                };
                                                ui.selectable_value(
                                                    &mut level.column,
                                                    *column,
                                                    label,
                                                );
                                            }
                                        }
                                    });
                                egui::ComboBox::from_id_salt("tipo")
                                    .selected_text(level.mode.label())
                                    .width(122.)
                                    .show_ui(ui, |ui| {
                                        for mode in
                                            [Mode::Value, Mode::Fill, Mode::Font, Mode::Icon]
                                        {
                                            ui.selectable_value(
                                                &mut level.mode,
                                                mode,
                                                mode.label(),
                                            );
                                        }
                                    });
                                if previous != (level.column, level.mode) {
                                    level.rgb = None;
                                    level.icon = None;
                                    self.selected = index;
                                }
                                let key = (level.column, has_header, self.target.orientation);
                                let options = self.appearance.get(&key);
                                level.show_order(ui, options, horizontal);
                                if level.mode != Mode::Value
                                    && options.is_none()
                                    && action.is_none()
                                {
                                    action = Some(Action::Load(key));
                                }
                            });
                        });
                    }
                });
            ui.separator();
            let levels = self
                .rows
                .iter()
                .map(LevelDraft::complete)
                .collect::<Option<Vec<_>>>();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        levels.is_some()
                            && action.is_none()
                            && (horizontal || self.target.data_area().top < area.bottom),
                        egui::Button::new("Classificar"),
                    )
                    .clicked()
                {
                    action = levels.map(Action::Apply);
                }
                if ui.button("Cancelar").clicked() {
                    action = Some(Action::Cancel);
                }
            });
        });
        if modal.should_close() {
            Some(Action::Cancel)
        } else {
            action
        }
    }
}
