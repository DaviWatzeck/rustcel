use eframe::egui::{self, TextBuffer, TextEdit};
use rustcel::book::{HeaderFooterSections, HeaderFooterSettings};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Pages {
    #[default]
    Regular,
    Even,
    First,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Area {
    #[default]
    Header,
    Footer,
}

const SECTIONS: [&str; 3] = ["Esquerda", "Centro", "Direita"];
const FIELDS: [(&str, &str); 8] = [
    ("Número da página", "&P"),
    ("Total de páginas", "&N"),
    ("Página X de Y", "Página &P de &N"),
    ("Data", "&D"),
    ("Hora", "&T"),
    ("Nome do arquivo", "&F"),
    ("Caminho do arquivo", "&Z"),
    ("Nome da planilha", "&A"),
];

pub(super) struct Editor {
    pub(super) settings: HeaderFooterSettings,
    pages: Pages,
    area: Area,
    section: usize,
}

impl Editor {
    pub(super) fn new(settings: HeaderFooterSettings) -> Self {
        Self {
            settings,
            pages: Pages::Regular,
            area: Area::Header,
            section: 1,
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .checkbox(
                    &mut self.settings.different_first,
                    "Primeira página diferente",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut self.settings.different_even,
                    "Pares e ímpares diferentes",
                )
                .changed();
        });
        if (self.pages == Pages::First && !self.settings.different_first)
            || (self.pages == Pages::Even && !self.settings.different_even)
        {
            self.pages = Pages::Regular;
        }
        if self.settings.different_first || self.settings.different_even {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut self.pages,
                    Pages::Regular,
                    if self.settings.different_even {
                        "Páginas ímpares"
                    } else {
                        "Páginas seguintes"
                    },
                );
                if self.settings.different_even {
                    ui.selectable_value(&mut self.pages, Pages::Even, "Páginas pares");
                }
                if self.settings.different_first {
                    ui.selectable_value(&mut self.pages, Pages::First, "Primeira página");
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.area, Area::Header, "Cabeçalho");
            ui.selectable_value(&mut self.area, Area::Footer, "Rodapé");
        });
        let content = match self.pages {
            Pages::Regular => &mut self.settings.regular,
            Pages::Even => &mut self.settings.even,
            Pages::First => &mut self.settings.first,
        };
        let HeaderFooterSections {
            left,
            center,
            right,
        } = match self.area {
            Area::Header => &mut content.header,
            Area::Footer => &mut content.footer,
        };
        let mut sections = [left, center, right];
        let ids = std::array::from_fn::<_, 3, _>(|index| {
            ui.id()
                .with(("header_footer_section", self.pages, self.area, index))
        });
        ui.columns(3, |columns| {
            for (index, column) in columns.iter_mut().enumerate() {
                let label = column.label(SECTIONS[index]);
                let field = egui::ScrollArea::vertical()
                    .id_salt(ids[index])
                    .max_height(96.)
                    .show(column, |ui| {
                        ui.add(
                            TextEdit::multiline(sections[index])
                                .id(ids[index])
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(label.id)
                    })
                    .inner;
                if field.has_focus() {
                    self.section = index;
                }
                changed |= field.changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("Inserir campo", |ui| {
                for (label, code) in FIELDS {
                    if ui.button(label).clicked() {
                        insert_field(ui.ctx(), ids[self.section], sections[self.section], code);
                        changed = true;
                        ui.close();
                    }
                }
            });
            let position = ["à esquerda", "no centro", "à direita"][self.section];
            ui.label(format!("Inserir {position}"));
        });
        ui.label("Use && para imprimir um &.");
        ui.separator();
        changed |= ui
            .checkbox(
                &mut self.settings.align_with_margins,
                "Alinhar com as margens",
            )
            .changed();
        changed |= ui
            .checkbox(
                &mut self.settings.scale_with_document,
                "Dimensionar com a planilha",
            )
            .changed();
        changed
    }
}

fn insert_field(ctx: &egui::Context, id: egui::Id, text: &mut String, code: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let length = text.chars().count();
    let start = if let Some(selection) = state.cursor.char_range() {
        let [first, last] = selection.sorted_cursors();
        let start = first.index.min(length);
        text.delete_char_range(start..last.index.min(length));
        start
    } else {
        length
    };
    let inserted = text.insert_text(code, start);
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(start + inserted),
        )));
    TextEdit::store_state(ctx, id, state);
    ctx.memory_mut(|memory| memory.request_focus(id));
}
