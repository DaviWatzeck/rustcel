use super::{App, Finished, book};
use book::{
    DelimitedSource, Delimiter, TextColumn, TextEncoding, TextImportOptions, TextLocale,
    TextPreview,
};
use eframe::egui::{self, ComboBox, Grid, RichText, ScrollArea};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

pub(super) struct Dialog {
    source: DelimitedSource,
    options: TextImportOptions,
    preview: TextPreview,
    error: Option<String>,
}

impl Dialog {
    pub(super) fn new(
        source: DelimitedSource,
        options: TextImportOptions,
        preview: TextPreview,
    ) -> Self {
        Self {
            source,
            options,
            preview,
            error: None,
        }
    }

    pub(super) fn set_preview(&mut self, result: book::Result<TextPreview>) {
        match result {
            Ok(preview) => {
                self.preview = preview;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn failed(&mut self, error: String) {
        self.error = Some(error);
    }
}

impl App {
    pub(super) fn pick_text_import(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Importar texto ou CSV")
            .add_filter("Texto delimitado", &["csv", "tsv", "txt"])
            .pick_file()
        {
            self.start_text_import(ctx, path);
        }
    }

    pub(super) fn start_text_import(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.limitations.is_empty() {
            return;
        }
        let Some(book) = self.model.take() else {
            return;
        };
        self.start(ctx.clone(), "Preparando prévia do arquivo…", move || {
            let result = DelimitedSource::open(path);
            Finished::TextPreview(book, result)
        });
    }

    fn update_text_preview(
        &mut self,
        ctx: &egui::Context,
        source: DelimitedSource,
        options: TextImportOptions,
    ) {
        let Some(book) = self.model.take() else {
            return;
        };
        self.start(
            ctx.clone(),
            "Atualizando prévia do arquivo…",
            move || {
                let result = source.preview(&options);
                Finished::TextPreviewUpdated(book, result)
            },
        );
    }

    fn load_text_import(
        &mut self,
        ctx: &egui::Context,
        source: DelimitedSource,
        options: TextImportOptions,
    ) {
        self.remember_sheet_position();
        let Some(mut book) = self.model.take() else {
            return;
        };
        let previous_id = book.workbook.worksheets[self.sheet as usize].sheet_id;
        let progress = Arc::new(AtomicU8::new(0));
        self.text_import_progress = Some(Arc::clone(&progress));
        let repaint = ctx.clone();
        self.start(ctx.clone(), "Importando texto…", move || {
            let result = book.import_delimited_text(&source, &options, |percent| {
                if progress.swap(percent, Ordering::Relaxed) != percent {
                    repaint.request_repaint();
                }
            });
            Finished::TextImported(book, result, previous_id)
        });
    }

    pub(super) fn show_text_import(&mut self, ctx: &egui::Context) {
        let available = self.task.is_none();
        let Some(dialog) = &mut self.text_import_dialog else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut import = false;
        let current = (dialog.options.delimiter, dialog.options.encoding);
        egui::Window::new("Importar texto ou CSV")
            .id(egui::Id::new("text_import"))
            .default_width(730.)
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.heading(dialog.source.filename());
                ui.add_enabled_ui(available, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ComboBox::from_id_salt("delimiter")
                            .selected_text(dialog.options.delimiter.label())
                            .show_ui(ui, |ui| {
                                for delimiter in Delimiter::ALL {
                                    ui.selectable_value(
                                        &mut dialog.options.delimiter,
                                        delimiter,
                                        delimiter.label(),
                                    );
                                }
                            })
                            .response
                            .on_hover_text("Separador de campos");
                        ComboBox::from_id_salt("encoding")
                            .selected_text(dialog.options.encoding.label())
                            .show_ui(ui, |ui| {
                                for encoding in TextEncoding::ALL {
                                    ui.selectable_value(
                                        &mut dialog.options.encoding,
                                        encoding,
                                        encoding.label(),
                                    );
                                }
                            })
                            .response
                            .on_hover_text("Codificação do arquivo");
                        ComboBox::from_id_salt("text_locale")
                            .selected_text(match dialog.options.locale {
                                TextLocale::Brazil => "Português (Brasil)",
                                TextLocale::UnitedStates => "Inglês (EUA)",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut dialog.options.locale,
                                    TextLocale::Brazil,
                                    "Português (Brasil)",
                                );
                                ui.selectable_value(
                                    &mut dialog.options.locale,
                                    TextLocale::UnitedStates,
                                    "Inglês (EUA)",
                                );
                            })
                            .response
                            .on_hover_text("Formato de números e datas do arquivo");
                        ui.checkbox(
                            &mut dialog.options.has_headers,
                            "Primeira linha contém cabeçalhos",
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Tipo padrão");
                        ComboBox::from_id_salt("default_text_type")
                            .selected_text(dialog.options.default_kind.label())
                            .show_ui(ui, |ui| {
                                for kind in TextColumn::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut dialog.options.default_kind,
                                            kind,
                                            kind.label(),
                                        )
                                        .clicked()
                                    {
                                        dialog.options.columns.clear();
                                    }
                                }
                            });
                    });
                    let is_header = dialog.options.has_headers;
                    let preview = &dialog.preview;
                    let samples = preview.rows.len().saturating_sub(usize::from(is_header));
                    let max_height = (ctx.content_rect().height() - 246.).clamp(105., 300.);
                    ScrollArea::both()
                        .id_salt("text_import_columns")
                        .max_height(max_height)
                        .show_rows(ui, 28., preview.width, |ui, range| {
                            Grid::new(("text_import_preview", range.start))
                                .min_col_width(104.)
                                .striped(true)
                                .show(ui, |ui| {
                                    for column in range {
                                        let name = is_header
                                            .then(|| preview.rows[0].get(column))
                                            .flatten()
                                            .filter(|cell| !cell.is_empty())
                                            .cloned()
                                            .unwrap_or_else(|| format!("Coluna {}", column + 1));
                                        ui.add_sized(
                                            [132., 28.],
                                            egui::Label::new(RichText::new(name).strong())
                                                .truncate(),
                                        );
                                        let mut kind = dialog
                                            .options
                                            .columns
                                            .get(&column)
                                            .copied()
                                            .unwrap_or(dialog.options.default_kind);
                                        let previous = kind;
                                        ComboBox::from_id_salt(("text_column_type", column))
                                            .width(99.)
                                            .selected_text(kind.label())
                                            .show_ui(ui, |ui| {
                                                for item in TextColumn::ALL {
                                                    ui.selectable_value(
                                                        &mut kind,
                                                        item,
                                                        item.label(),
                                                    );
                                                }
                                            });
                                        if kind != previous {
                                            dialog.options.columns.insert(column, kind);
                                        }
                                        for row in preview
                                            .rows
                                            .iter()
                                            .skip(usize::from(is_header))
                                            .take(samples.min(4))
                                        {
                                            ui.add_sized(
                                                [118., 28.],
                                                egui::Label::new(
                                                    row.get(column).map_or("", String::as_str),
                                                )
                                                .truncate(),
                                            );
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                });
                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    import = ui
                        .add_enabled(
                            available && dialog.error.is_none(),
                            egui::Button::new("Carregar em nova aba"),
                        )
                        .clicked();
                    cancel = ui
                        .add_enabled(available, egui::Button::new("Cancelar"))
                        .clicked();
                });
            });
        if (!open || cancel) && available {
            self.text_import_dialog = None;
        } else if import {
            let source = dialog.source.clone();
            let options = dialog.options.clone();
            self.load_text_import(ctx, source, options);
        } else if current != (dialog.options.delimiter, dialog.options.encoding) {
            dialog.options.columns.clear();
            let source = dialog.source.clone();
            let options = dialog.options.clone();
            self.update_text_preview(ctx, source, options);
        }
    }
}
