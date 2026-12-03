use super::{App, Finished, book, save_dialog};
use book::{
    Delimiter, GridRange, TextEncoding, TextExportArea, TextExportOptions, TextExportValues,
};
use eframe::egui::{self, ComboBox};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Sheet,
    Selection,
    Filter,
}

pub(super) struct Dialog {
    sheet: u32,
    name: String,
    scope: Scope,
    selection: TextExportArea,
    filter: Option<GridRange>,
    options: TextExportOptions,
    pub(super) error: Option<String>,
}

impl App {
    pub(super) fn open_text_export(&mut self) {
        let Some(book) = &self.model else {
            return;
        };
        let Ok(worksheet) = book.workbook.worksheet(self.sheet) else {
            return;
        };
        let filter = book.text_export_filter_area(self.sheet, self.active);
        let filter_active = filter.is_some()
            && book
                .filter_at(self.sheet, self.active.0, self.active.1)
                .is_some();
        let selection = self.selection_areas.as_ref().map_or_else(
            || TextExportArea::Range(self.selection()),
            |areas| TextExportArea::Selection(Arc::clone(areas)),
        );
        self.text_export_dialog = Some(Dialog {
            sheet: self.sheet,
            name: worksheet.name.clone(),
            scope: if filter_active {
                Scope::Filter
            } else {
                Scope::Sheet
            },
            options: TextExportOptions {
                visible_only: filter_active,
                ..Default::default()
            },
            selection,
            filter,
            error: None,
        });
    }

    fn select_text_export_file(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.text_export_dialog else {
            return;
        };
        let name = dialog
            .name
            .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
        let suggested = format!("{} - exportação", name.trim());
        let directory = self.file.as_deref().and_then(Path::parent);
        match save_dialog::select_text(
            &suggested,
            directory,
            dialog.options.delimiter == Delimiter::Tab,
        ) {
            Ok(Some(path)) => self.start_text_export(ctx, path),
            Ok(None) => {}
            Err(error) => dialog.error = Some(error),
        }
    }

    pub(super) fn start_text_export(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(dialog) = &mut self.text_export_dialog else {
            return;
        };
        let expected = match fs::symlink_metadata(&path) {
            Ok(_) => match book::FileRevision::read(&path) {
                Ok(revision) => Some(revision),
                Err(error) => {
                    dialog.error = Some(error.to_string());
                    return;
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                dialog.error = Some(error.to_string());
                return;
            }
        };
        let mut options = dialog.options.clone();
        options.area = match dialog.scope {
            Scope::Sheet => TextExportArea::Sheet,
            Scope::Selection => dialog.selection.clone(),
            Scope::Filter => TextExportArea::Range(dialog.filter.unwrap()),
        };
        let sheet = dialog.sheet;
        dialog.error = None;
        let Some(book) = self.model.take() else {
            return;
        };
        let progress = Arc::new(AtomicU8::new(0));
        self.text_file_progress = Some(Arc::clone(&progress));
        let repaint = ctx.clone();
        self.start(ctx.clone(), "Exportando texto…", move || {
            let result = book::export_text(&book, sheet, &options, &path, expected, |percent| {
                if progress.swap(percent, Ordering::Relaxed) != percent {
                    repaint.request_repaint();
                }
            });
            Finished::TextExported(book, path, result)
        });
    }

    pub(super) fn show_text_export(&mut self, ctx: &egui::Context) {
        let available = self.task.is_none();
        let pending = self
            .model
            .as_ref()
            .is_some_and(|book| book.calculation_pending());
        let Some(dialog) = &mut self.text_export_dialog else {
            return;
        };
        let mut open = true;
        let mut export = false;
        let mut cancel = false;
        egui::Window::new("Exportar texto ou CSV")
            .id(egui::Id::new("text_export"))
            .default_width(460.)
            .collapsible(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.heading(&dialog.name);
                ui.add_enabled_ui(available, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut dialog.scope, Scope::Sheet, "Aba ativa");
                        ui.radio_value(&mut dialog.scope, Scope::Selection, "Seleção");
                        if dialog.filter.is_some() {
                            ui.radio_value(
                                &mut dialog.scope,
                                Scope::Filter,
                                "Tabela ou filtro atual",
                            );
                        }
                    });
                    ui.checkbox(
                        &mut dialog.options.visible_only,
                        "Somente linhas e colunas visíveis",
                    );
                    ui.horizontal_wrapped(|ui| {
                        ComboBox::from_id_salt("text_export_delimiter")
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
                        ComboBox::from_id_salt("text_export_encoding")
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
                        if dialog.options.encoding == TextEncoding::Utf8 {
                            ui.checkbox(&mut dialog.options.utf8_bom, "UTF-8 com BOM");
                        }
                    });
                    ComboBox::from_id_salt("text_export_values")
                        .selected_text(match dialog.options.values {
                            TextExportValues::Formatted => "Valores formatados",
                            TextExportValues::Unformatted => "Números sem formatação",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut dialog.options.values,
                                TextExportValues::Formatted,
                                "Valores formatados",
                            );
                            ui.selectable_value(
                                &mut dialog.options.values,
                                TextExportValues::Unformatted,
                                "Números sem formatação",
                            )
                            .on_hover_text("Usa ponto decimal e números de série para datas");
                        });
                });
                if pending {
                    ui.label(
                        "Cálculo pendente. A exportação usa os resultados que estão na planilha.",
                    );
                }
                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    export = ui
                        .add_enabled(available, egui::Button::new("Escolher destino…"))
                        .clicked();
                    cancel = ui
                        .add_enabled(available, egui::Button::new("Cancelar"))
                        .clicked();
                });
            });
        if (!open || cancel) && available {
            self.text_export_dialog = None;
        } else if export {
            self.select_text_export_file(ctx);
        }
    }
}
