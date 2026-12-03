use super::{App, Finished, save_dialog};
use eframe::egui::{self, Align, Color32, Key, Modifiers, Rect, Sense, Vec2};
use rustcel::{
    book::{Book, FileRevision, PrintPreview},
    pdf_export::{self, PdfOptions},
    print_render::PageDrawing,
};
use std::{
    collections::HashMap,
    fs, io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

enum Action {
    Close,
    Export(RangeInclusive<usize>),
}

pub(super) struct Dialog {
    sheet: u32,
    result: Result<Arc<PrintPreview>, String>,
    page: usize,
    reading_zoom: bool,
    export_pages: Option<(usize, usize)>,
    pub(super) pdf_notice: Option<Result<String, String>>,
}

impl App {
    pub(super) fn open_print_preview(&mut self) {
        if self.task.is_none()
            && let Some(book) = &self.model
        {
            self.print_preview = Some(Dialog {
                sheet: self.sheet,
                result: book.print_preview(self.sheet).map(Arc::new),
                page: 0,
                reading_zoom: false,
                export_pages: None,
                pdf_notice: None,
            });
        }
    }

    pub(super) fn show_print_preview(&mut self, ctx: &egui::Context) {
        if self.pending_transition.is_some() {
            return;
        }
        if let (Some(dialog), Some(book)) = (&mut self.print_preview, &self.model) {
            match dialog.show(
                ctx,
                book,
                &self.title,
                self.file.as_deref(),
                &self.row_styles,
            ) {
                Some(Action::Close) => self.print_preview = None,
                Some(Action::Export(pages)) => self.choose_pdf_destination(ctx, pages),
                None => {}
            }
        }
    }

    fn choose_pdf_destination(&mut self, ctx: &egui::Context, pages: RangeInclusive<usize>) {
        let Some(dialog) = &mut self.print_preview else {
            return;
        };
        let Some(sheet) = self
            .model
            .as_ref()
            .and_then(|book| book.workbook.worksheet(dialog.sheet).ok())
        else {
            return;
        };
        let name = sheet
            .name
            .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
        let directory = self.file.as_deref().and_then(Path::parent);
        match save_dialog::select_pdf(&name, directory) {
            Ok(Some(path)) => self.start_pdf_export(ctx, path, pages),
            Ok(None) => {}
            Err(error) => dialog.pdf_notice = Some(Err(error)),
        }
    }

    fn start_pdf_export(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        pages: RangeInclusive<usize>,
    ) {
        let Some(dialog) = &mut self.print_preview else {
            return;
        };
        let Ok(preview) = &dialog.result else { return };
        let expected = match fs::symlink_metadata(&path) {
            Ok(_) => FileRevision::read(&path).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        };
        let expected = match expected {
            Ok(expected) => expected,
            Err(error) => {
                dialog.pdf_notice = Some(Err(error.to_string()));
                return;
            }
        };
        let Some(book) = self.model.take() else {
            return;
        };
        let preview = Arc::clone(preview);
        let title = self.title.clone();
        let workbook = self.file.clone();
        dialog.pdf_notice = None;
        let progress = Arc::new(AtomicU8::new(0));
        self.text_file_progress = Some(Arc::clone(&progress));
        let repaint = ctx.clone();
        self.start(ctx.clone(), "Exportando PDF…", move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pdf_export::export(
                    &book,
                    &preview,
                    PdfOptions {
                        pages,
                        workbook_name: &title,
                        workbook_path: workbook.as_deref(),
                    },
                    &path,
                    expected,
                    |percent| {
                        if progress.swap(percent, Ordering::Relaxed) != percent {
                            repaint.request_repaint();
                        }
                    },
                )
            }))
            .unwrap_or_else(|_| Err("A exportação do PDF foi interrompida.".into()));
            Finished::PdfExported(book, path, result)
        });
    }
}

impl Dialog {
    fn show(
        &mut self,
        ctx: &egui::Context,
        book: &Book,
        title: &str,
        path: Option<&Path>,
        row_styles: &HashMap<i32, i32>,
    ) -> Option<Action> {
        let Ok(worksheet) = book.workbook.worksheet(self.sheet) else {
            return Some(Action::Close);
        };
        let mut close = false;
        let mut export = None;
        let previous_page = self.page;
        let window = ctx.content_rect();
        let modal = egui::Modal::new(egui::Id::new("print_preview")).show(ctx, |ui| {
            ui.set_width((window.width() - 34.).clamp(225., 680.));
            ui.horizontal(|ui| {
                ui.heading("Prévia de impressão");
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Fechar").clicked();
                });
            });
            ui.label(&worksheet.name);
            let preview = match &self.result {
                Ok(preview) if preview.page_count() > 0 => preview,
                Ok(_) => {
                    ui.separator();
                    ui.label("Nenhuma célula visível na área de impressão desta aba.");
                    return;
                }
                Err(error) => {
                    ui.separator();
                    ui.label(error);
                    return;
                }
            };

            let count = preview.page_count();
            if !ctx.wants_keyboard_input() {
                let delta = ctx.input_mut(|input| {
                    if input.consume_key(Modifiers::NONE, Key::PageDown) {
                        1
                    } else if input.consume_key(Modifiers::NONE, Key::PageUp) {
                        -1
                    } else {
                        0
                    }
                });
                self.page = self.page.saturating_add_signed(delta).min(count - 1);
            }

            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.page > 0, egui::Button::new("‹  Anterior"))
                    .on_hover_text("Page Up")
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.label("Página");
                let mut page = self.page + 1;
                if ui
                    .add(egui::DragValue::new(&mut page).range(1..=count))
                    .on_hover_text("Digite um número para ir à página")
                    .changed()
                {
                    self.page = page - 1;
                }
                ui.label(format!("de {count}"));
                if ui
                    .add_enabled(self.page + 1 < count, egui::Button::new("Próxima  ›"))
                    .on_hover_text("Page Down")
                    .clicked()
                {
                    self.page += 1;
                }
                ui.separator();
                ui.weak(format!(
                    "{}  ·  {:.0}%",
                    preview.paper_name,
                    preview.scale * 100.
                ));
                if ui
                    .button(if self.reading_zoom {
                        "Ajustar à página"
                    } else {
                        "Ampliar para leitura"
                    })
                    .clicked()
                {
                    self.reading_zoom = !self.reading_zoom;
                }
                if ui.button("Exportar PDF").clicked() {
                    self.export_pages = if self.export_pages.is_some() {
                        None
                    } else {
                        Some((1, count))
                    };
                    self.pdf_notice = None;
                }
            });

            let mut controls_height = 0.;
            if let Some((first, last)) = &mut self.export_pages {
                let controls = ui.horizontal_wrapped(|ui| {
                    ui.label("Páginas");
                    ui.add(egui::DragValue::new(first).range(1..=*last));
                    ui.label("a");
                    ui.add(egui::DragValue::new(last).range(*first..=count));
                    if ui.button("Salvar PDF…").clicked() {
                        export = Some(*first..=*last);
                    }
                });
                controls_height += controls.response.rect.height() + ui.spacing().item_spacing.y;
            }
            if let Some(notice) = &self.pdf_notice {
                let status = match notice {
                    Ok(message) => ui.label(message),
                    Err(error) => ui.colored_label(ui.visuals().error_fg_color, error),
                };
                controls_height += status.rect.height() + ui.spacing().item_spacing.y;
            }

            let viewport = Vec2::new(
                ui.available_width(),
                (window.height() - 148. - controls_height).clamp(96., 585.),
            );
            let draw = |ui: &mut egui::Ui| {
                let logical_size =
                    Vec2::new(preview.paper_size[0] as f32, preview.paper_size[1] as f32);
                let width_zoom = (viewport.x - 28.) / logical_size.x;
                let height_zoom = (viewport.y - 20.) / logical_size.y;
                let fit = width_zoom.min(height_zoom);
                let zoom = if self.reading_zoom {
                    (fit * 1.5).max(1.)
                } else {
                    fit
                };
                let size = viewport.max(logical_size * zoom + Vec2::splat(20.));
                let (stage, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter()
                    .rect_filled(stage, 5., Color32::from_rgb(230, 235, 232));
                let paper = Rect::from_center_size(stage.center(), logical_size * zoom);
                ui.painter().rect_filled(
                    paper.translate(Vec2::new(2., 3.)),
                    1.,
                    Color32::from_gray(178),
                );
                ui.painter().rect_filled(paper, 0., Color32::WHITE);
                PageDrawing {
                    book,
                    preview,
                    index: self.page,
                    row_styles,
                    title,
                    path,
                    timestamp: &chrono::Local::now(),
                }
                .paint(ui, paper, zoom);
            };
            if self.reading_zoom {
                ui.allocate_ui(viewport, |ui| {
                    let scroll = egui::ScrollArea::both()
                        .id_salt("print_preview_paper")
                        .max_width(viewport.x)
                        .max_height(viewport.y)
                        .auto_shrink([false; 2]);
                    let scroll = if self.page != previous_page {
                        scroll.scroll_offset(Vec2::ZERO)
                    } else {
                        scroll
                    };
                    scroll.show(ui, draw);
                });
            } else {
                draw(ui);
            }
            ui.weak("A paginação pode variar conforme a impressora.");
        });
        if close || modal.should_close() {
            Some(Action::Close)
        } else {
            export.map(Action::Export)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Pos2;
    use std::time::{Duration, Instant};

    #[test]
    fn pdf_background_job_returns_to_the_same_workbook_without_dirtying_it() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.model
            .as_mut()
            .unwrap()
            .set_user_input(0, 1, 1, "Visível".into())
            .unwrap();
        app.open_print_preview();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Saída.pdf");
        let revision = app.history.current;
        app.start_pdf_export(&ctx, path.clone(), 1..=1);
        assert!(app.task.is_some());
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.task.is_some() {
            assert!(Instant::now() < deadline, "PDF de teste demorou demais");
            app.receive(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.history.current, revision);
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 1, 1)
                .unwrap(),
            "Visível"
        );
        assert!(
            app.print_preview
                .as_ref()
                .unwrap()
                .pdf_notice
                .as_ref()
                .unwrap()
                .is_ok()
        );
        assert!(std::fs::read(path).unwrap().starts_with(b"%PDF-"));
    }

    #[test]
    fn shortcut_opens_the_active_sheet_preview_and_page_keys_navigate() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let model = app.model.as_mut().unwrap();
        model.set_user_input(0, 1, 1, "Primeira".into()).unwrap();
        model.set_user_input(0, 99, 1, "Última".into()).unwrap();
        let run = |app: &mut App, key, modifiers| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 730.))),
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ctx| app.update_view(ctx),
            );
        };
        run(&mut app, Key::P, Modifiers::CTRL);
        assert_eq!(app.print_preview.as_ref().unwrap().page, 0);
        run(&mut app, Key::PageDown, Modifiers::NONE);
        assert_eq!(app.print_preview.as_ref().unwrap().page, 1);
        run(&mut app, Key::PageUp, Modifiers::NONE);
        assert_eq!(app.print_preview.as_ref().unwrap().page, 0);
        run(&mut app, Key::Escape, Modifiers::NONE);
        assert!(app.print_preview.is_none());
        assert_eq!(
            app.model
                .as_ref()
                .unwrap()
                .get_formatted_cell_value(0, 99, 1)
                .unwrap(),
            "Última"
        );
    }
}
