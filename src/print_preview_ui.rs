use super::{App, Finished, save_dialog};
use eframe::egui::{self, Align, Color32, Key, Modifiers, Rect, Sense, Vec2};
use rustcel::{
    book::{Book, FileRevision, GridRange, PrintDocument, PrintScope},
    pdf_export::{self, PdfOptions},
    print_render::PageDrawing,
};
use std::{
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
    Rebuild,
    Export(RangeInclusive<usize>),
    #[cfg(windows)]
    Print,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    ActiveSheet,
    Selection,
    Workbook,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::ActiveSheet => "Aba ativa",
            Self::Selection => "Seleção",
            Self::Workbook => "Pasta de trabalho inteira",
        }
    }
}

pub(super) struct Dialog {
    sheet: u32,
    selection: Arc<[GridRange]>,
    scope: Scope,
    ignore_area: bool,
    result: Result<Arc<PrintDocument>, String>,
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
            let selection = self.selection_areas.as_ref().map_or_else(
                || Arc::from([self.selection()]),
                |areas| areas.rectangles().collect::<Arc<[_]>>(),
            );
            self.print_preview = Some(Dialog {
                sheet: self.sheet,
                selection,
                scope: Scope::ActiveSheet,
                ignore_area: false,
                result: book
                    .print_document(PrintScope::ActiveSheet(self.sheet), false)
                    .map(Arc::new),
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
            match dialog.show(ctx, book, &self.title, self.file.as_deref()) {
                Some(Action::Close) => self.print_preview = None,
                Some(Action::Rebuild) => self.rebuild_print_document(ctx),
                Some(Action::Export(pages)) => self.choose_pdf_destination(ctx, pages),
                #[cfg(windows)]
                Some(Action::Print) => self.choose_printer(ctx),
                None => {}
            }
        }
    }

    #[cfg(windows)]
    fn choose_printer(&mut self, ctx: &egui::Context) {
        use rustcel::native_print;
        let Some(dialog) = &mut self.print_preview else {
            return;
        };
        let Ok(document) = &dialog.result else { return };
        let choice = match native_print::choose_printer(document.page_count()) {
            Ok(Some(choice)) => choice,
            Ok(None) => return,
            Err(error) => {
                dialog.pdf_notice = Some(Err(error));
                return;
            }
        };
        let Some(book) = self.model.take() else {
            return;
        };
        let document = Arc::clone(document);
        let title = self.title.clone();
        let source = self.file.clone();
        dialog.pdf_notice = None;
        let progress = Arc::new(AtomicU8::new(0));
        self.text_file_progress = Some(Arc::clone(&progress));
        let repaint = ctx.clone();
        self.start(ctx.clone(), "Enviando para a impressora…", move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                native_print::submit(
                    &book,
                    &document,
                    &title,
                    source.as_deref(),
                    choice,
                    None,
                    |value| {
                        if progress.swap(value, Ordering::Relaxed) != value {
                            repaint.request_repaint();
                        }
                    },
                )
            }))
            .unwrap_or_else(|_| Err("O envio para a impressora foi interrompido.".into()));
            Finished::PrintSubmitted(book, result)
        });
    }

    fn rebuild_print_document(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.print_preview else {
            return;
        };
        let Some(book) = self.model.take() else {
            return;
        };
        let sheet = dialog.sheet;
        let selection = Arc::clone(&dialog.selection);
        let scope = dialog.scope;
        let ignore_area = dialog.ignore_area;
        self.start(ctx.clone(), "Preparando páginas…", move || {
            let scope = match scope {
                Scope::ActiveSheet => PrintScope::ActiveSheet(sheet),
                Scope::Selection => PrintScope::Selection {
                    sheet,
                    areas: &selection,
                },
                Scope::Workbook => PrintScope::Workbook,
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                book.print_document(scope, ignore_area)
            }))
            .unwrap_or_else(|_| Err("A preparação das páginas foi interrompida.".into()));
            Finished::PrintDocumentPrepared(book, result)
        });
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
        let name = if dialog.scope == Scope::Workbook {
            self.file
                .as_deref()
                .and_then(Path::file_stem)
                .and_then(|stem| stem.to_str())
                .unwrap_or(&self.title)
        } else {
            &sheet.name
        }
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
                pdf_export::export_document(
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
    pub(super) fn set_document(&mut self, result: Result<PrintDocument, String>) {
        self.result = result.map(Arc::new);
        self.page = 0;
        self.export_pages = None;
        self.pdf_notice = None;
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        book: &Book,
        title: &str,
        path: Option<&Path>,
    ) -> Option<Action> {
        let mut close = false;
        let mut rebuild = false;
        let mut export = None;
        #[cfg(windows)]
        let mut print = false;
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
            let controls = ui.horizontal_wrapped(|ui| {
                let previous = self.scope;
                egui::ComboBox::from_id_salt("print_scope")
                    .selected_text(self.scope.label())
                    .show_ui(ui, |ui| {
                        for scope in [Scope::ActiveSheet, Scope::Selection, Scope::Workbook] {
                            ui.selectable_value(&mut self.scope, scope, scope.label());
                        }
                    });
                rebuild |= self.scope != previous;
                rebuild |= ui
                    .add_enabled(
                        self.scope != Scope::Selection,
                        egui::Checkbox::new(&mut self.ignore_area, "Ignorar área de impressão"),
                    )
                    .changed();
            });
            if rebuild {
                return;
            }
            let document = match &self.result {
                Ok(document) if document.page_count() > 0 => document,
                Ok(_) => {
                    ui.separator();
                    ui.label("Nenhuma página para imprimir neste escopo.");
                    return;
                }
                Err(error) => {
                    ui.separator();
                    ui.label(error);
                    return;
                }
            };

            let count = document.page_count();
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
                #[cfg(windows)]
                if ui.button("Imprimir…").clicked() {
                    print = true;
                }
            });

            let Some(page) = document.page(self.page) else {
                return;
            };
            let preview = page.preview;
            let Ok(sheet) = book.workbook.worksheet(preview.sheet()) else {
                return;
            };
            let paper_info = ui.label(format!(
                "{}  ·  {}  ·  {:.0}%",
                sheet.name,
                preview.paper_name,
                preview.scale * 100.
            ));
            let mut controls_height = controls.response.rect.height() + paper_info.rect.height();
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
                    page,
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
        } else if rebuild {
            Some(Action::Rebuild)
        } else {
            #[cfg(windows)]
            if print {
                return Some(Action::Print);
            }
            export.map(Action::Export)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Pos2;
    use std::time::{Duration, Instant};

    fn finish_print_task(app: &mut App, ctx: &egui::Context) {
        assert!(app.task.is_some());
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.task.is_some() {
            assert!(
                Instant::now() < deadline,
                "impressão de teste demorou demais"
            );
            app.receive(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(windows)]
    #[test]
    fn print_button_routes_to_the_windows_printer_flow() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.model
            .as_mut()
            .unwrap()
            .set_user_input(0, 1, 1, "Imprimir".into())
            .unwrap();
        app.open_print_preview();
        let dialog = app.print_preview.as_mut().unwrap();
        let book = app.model.as_ref().unwrap();
        let mut frame = |events| {
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 730.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    action = dialog.show(ctx, book, "Teste", None);
                },
            );
            (output, action)
        };
        frame(vec![]);
        let (output, _) = frame(vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.text() == "Imprimir…"
                {
                    Some(text.pos + text.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .expect("comando de impressão visível");
        let click = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(position), click(true)]);
        let (_, action) = frame(vec![click(false)]);
        assert!(matches!(action, Some(Action::Print)));
    }

    #[test]
    fn switching_document_scope_rebuilds_only_the_preview_and_resets_the_page_interval() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        let book = app.model.as_mut().unwrap();
        book.set_user_input(0, 1, 1, "Primeira aba".into()).unwrap();
        book.set_user_input(0, 3, 2, "Selecionada".into()).unwrap();
        book.add_sheet("Segunda").unwrap();
        book.set_user_input(1, 1, 1, "Outra aba".into()).unwrap();
        app.active = (3, 2);
        app.selection_end = (3, 2);
        app.open_print_preview();
        let dialog = app.print_preview.as_mut().unwrap();
        dialog.scope = Scope::Workbook;
        dialog.export_pages = Some((1, 1));
        app.rebuild_print_document(&ctx);
        finish_print_task(&mut app, &ctx);
        let dialog = app.print_preview.as_mut().unwrap();
        let document = dialog.result.as_ref().unwrap();
        assert_eq!(document.page_count(), 2);
        assert_eq!(document.page(1).unwrap().preview.sheet(), 1);
        assert!(dialog.export_pages.is_none());
        dialog.page = 1;
        dialog.scope = Scope::Selection;
        app.rebuild_print_document(&ctx);
        finish_print_task(&mut app, &ctx);
        let dialog = app.print_preview.as_ref().unwrap();
        assert_eq!(dialog.page, 0);
        let page = dialog.result.as_ref().unwrap().page(0).unwrap();
        let body = page.preview.page(page.index).unwrap().body;
        assert_eq!(body, GridRange::between((3, 2), (3, 2)));
        assert_eq!(app.sheet, 0);
        assert_eq!(app.active, (3, 2));
    }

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
        finish_print_task(&mut app, &ctx);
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
