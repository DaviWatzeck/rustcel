use super::{ACCENT, App, Book, Preferences, blank_workspace, grid_style, mascot, ui_preferences};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2, ViewportCommand, ViewportInfo, vec2,
};
use rustcel::book::OpenProgress;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

pub(super) const SPLASH_SIZE: Vec2 = vec2(560., 320.);
const WORKSPACE_SIZE: Vec2 = vec2(1280., 760.);
const WORKSPACE_MIN: Vec2 = vec2(620., 460.);
const SURFACE: Color32 = Color32::from_rgb(255, 248, 241);
const BORDER: Color32 = Color32::from_rgb(229, 216, 204);
const TRACK: Color32 = Color32::from_rgb(249, 221, 205);
const HIGHLIGHT: Color32 = Color32::from_rgb(235, 116, 52);
const INK: Color32 = Color32::from_rgb(54, 34, 25);

type Profile = (ui_preferences::Store, Preferences, Vec<PathBuf>);

enum Preparation {
    Stage(OpenProgress),
    Ready(Box<Workspace>),
}

struct Workspace {
    fonts: egui::FontDefinitions,
    profile: Option<Profile>,
    book: Book,
}

#[derive(Clone, Copy)]
struct WindowGeometry {
    outer_position: Pos2,
    size: Vec2,
}

impl WindowGeometry {
    fn current(viewport: &ViewportInfo) -> Option<Self> {
        let size = viewport.inner_rect?.size();
        ((size - SPLASH_SIZE).length() > 2.).then_some(Self {
            outer_position: viewport.outer_rect?.min,
            size,
        })
    }
}

struct WorkspaceWindow {
    geometry: Option<WindowGeometry>,
    maximized: bool,
    fullscreen: bool,
}

impl WorkspaceWindow {
    fn resize_for_loading(&self, ctx: &egui::Context) {
        let center = ctx.input(|input| input.viewport().outer_rect.map(|rect| rect.center()));
        if self.fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if self.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::ZERO));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(SPLASH_SIZE));
        ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
        if let Some(center) = center {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(center - SPLASH_SIZE / 2.));
        }
    }

    fn restore(self, ctx: &egui::Context) {
        let (monitor, current) = ctx.input(|input| {
            let viewport = input.viewport();
            (viewport.monitor_size, viewport.outer_rect)
        });
        let available = monitor.map_or(WORKSPACE_SIZE, |size| {
            (size - Vec2::splat(48.)).max(Vec2::splat(1.))
        });
        let size = self
            .geometry
            .map_or(WORKSPACE_SIZE.min(available), |window| window.size);
        let position = self
            .geometry
            .map(|window| window.outer_position)
            .or_else(|| current.map(|rect| rect.center() - size / 2.));
        ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(WORKSPACE_MIN.min(available)));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some(position) = position {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(position));
        }
        if self.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        if self.fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
        ctx.request_repaint();
    }
}

struct Loading {
    progress: OpenProgress,
    filename: Option<String>,
    previous_window: Option<WorkspaceWindow>,
    first_frame: bool,
    failed: bool,
}

impl Loading {
    fn new(filename: Option<String>, previous_window: Option<WorkspaceWindow>) -> Self {
        let stage = if previous_window.is_some() {
            "Preparando o arquivo"
        } else {
            "Carregando fontes…"
        };
        Self {
            progress: OpenProgress { percent: 0, stage },
            filename,
            previous_window,
            first_frame: true,
            failed: false,
        }
    }

    fn preparation(&mut self, mut progress: OpenProgress) {
        if self.filename.is_some() {
            progress.percent = (u16::from(progress.percent) * 15 / 100) as u8;
        }
        self.progress = progress;
    }

    fn workbook(&mut self, mut progress: OpenProgress) {
        // Wait for the loaded workbook before presenting 100%.
        progress.percent = progress.percent.min(99);
        if self.previous_window.is_none() {
            progress.percent = 15 + (u16::from(progress.percent) * 85 / 100) as u8;
        }
        if progress.percent >= self.progress.percent {
            self.progress = progress;
        }
    }

    fn complete(&mut self) {
        self.progress = OpenProgress {
            percent: 100,
            stage: if self.filename.is_some() {
                "Planilha aberta"
            } else {
                "Pronto"
            },
        };
    }

    fn restore(self, ctx: &egui::Context) {
        self.previous_window
            .unwrap_or(WorkspaceWindow {
                geometry: None,
                maximized: false,
                fullscreen: false,
            })
            .restore(ctx);
    }
}

pub(super) struct Startup {
    icon: egui::TextureHandle,
    path: Option<PathBuf>,
    measurement: Option<PathBuf>,
    worker: Option<Receiver<Preparation>>,
    app: Option<App>,
    loading: Option<Loading>,
    normal_geometry: Option<WindowGeometry>,
}

impl Startup {
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>, measurement: Option<PathBuf>) -> Self {
        let filename = path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        Self {
            icon: super::brand_texture(ctx),
            path,
            measurement,
            worker: None,
            app: None,
            loading: Some(Loading::new(filename, None)),
            normal_geometry: None,
        }
    }

    fn begin(&mut self, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        let launched = std::thread::Builder::new()
            .name("rustcel-startup".into())
            .spawn(move || {
                let announce = |event| {
                    let _ = sender.send(event);
                    repaint.request_repaint();
                };
                let fonts = grid_style::font_definitions();
                announce(Preparation::Stage(OpenProgress {
                    percent: 35,
                    stage: "Lendo as preferências…",
                }));
                let profile = ui_preferences::profile_path().map(ui_preferences::Store::open);
                announce(Preparation::Stage(OpenProgress {
                    percent: 65,
                    stage: "Preparando a planilha…",
                }));
                let book = blank_workspace();
                announce(Preparation::Ready(Box::new(Workspace {
                    fonts,
                    profile,
                    book,
                })));
            });
        match launched {
            Ok(_) => self.worker = Some(receiver),
            Err(_) => self.fail(),
        }
    }

    fn fail(&mut self) {
        self.worker = None;
        if let Some(loading) = &mut self.loading {
            loading.failed = true;
            loading.progress.stage = "Não foi possível iniciar o RUSTCEL.";
        }
    }

    fn prepare_workspace(&mut self, ctx: &egui::Context) {
        if self.worker.is_none() {
            self.begin(ctx);
        }
        let Some(worker) = &self.worker else { return };
        let loading = self.loading.as_mut().unwrap();
        loop {
            match worker.try_recv() {
                Ok(Preparation::Stage(progress)) => loading.preparation(progress),
                Ok(Preparation::Ready(workspace)) => {
                    let Workspace {
                        fonts,
                        profile,
                        book,
                    } = *workspace;
                    ctx.set_fonts(fonts);
                    let mut app =
                        App::from_workspace(ctx, self.icon.clone(), book, self.measurement.take());
                    if let Some(profile) = profile {
                        app.apply_preferences(profile);
                    }
                    if let Some(path) = self.path.take() {
                        app.open(ctx.clone(), path);
                        loading.workbook(OpenProgress {
                            percent: 0,
                            stage: "Preparando o arquivo",
                        });
                    } else {
                        loading.complete();
                    }
                    self.app = Some(app);
                    self.worker = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.fail();
                    return;
                }
            }
        }
    }

    fn update_ui(&mut self, ctx: &egui::Context) {
        if self.loading.is_none() {
            self.update_workspace(ctx);
            return;
        }
        let loading = self.loading.as_mut().unwrap();
        if loading.progress.percent == 100 {
            self.leave_loading(ctx);
            return;
        }
        if loading.previous_window.is_some()
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if loading.first_frame {
            // Present 0% before polling for worker results.
            loading.first_frame = false;
        } else if let Some(app) = &mut self.app {
            if app.receive(ctx) {
                loading.complete();
            } else if let Some(opening) = &app.opening_workbook {
                loading.workbook(
                    *opening
                        .progress
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                );
            } else {
                self.leave_loading(ctx);
                return;
            }
        } else if !loading.failed {
            self.prepare_workspace(ctx);
        }

        let loading = self.loading.as_ref().unwrap();
        show(ctx, &self.icon, loading);
        if !loading.failed {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn leave_loading(&mut self, ctx: &egui::Context) {
        let loading = self.loading.take().unwrap();
        // The native window applies the size commands after presenting this frame.
        show(ctx, &self.icon, &loading);
        loading.restore(ctx);
    }

    fn update_workspace(&mut self, ctx: &egui::Context) {
        let window = ctx.input(|input| {
            let viewport = input.viewport();
            let maximized = viewport.maximized.unwrap_or(false);
            let fullscreen = viewport.fullscreen.unwrap_or(false);
            if !maximized && !fullscreen && viewport.minimized != Some(true) {
                self.normal_geometry = WindowGeometry::current(viewport).or(self.normal_geometry);
            }
            WorkspaceWindow {
                geometry: self.normal_geometry,
                maximized,
                fullscreen,
            }
        });
        let Some(app) = &mut self.app else { return };
        app.update_view(ctx);
        app.save_preferences(ctx);
        if let Some(opening) = &app.opening_workbook {
            window.resize_for_loading(ctx);
            self.loading = Some(Loading::new(Some(opening.filename.clone()), Some(window)));
            ctx.request_repaint();
        }
    }
}

impl eframe::App for Startup {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.update_ui(ctx);
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        SURFACE.to_normalized_gamma_f32()
    }
}

fn show(ctx: &egui::Context, icon: &egui::TextureHandle, loading: &Loading) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(SURFACE))
        .show(ctx, |ui| {
            let area = ui.max_rect();
            let center = area.center();
            let painter = ui.painter();
            painter.rect_stroke(
                area,
                0,
                Stroke::new(1_f32, BORDER),
                egui::StrokeKind::Inside,
            );

            let image = Rect::from_center_size(center - vec2(0., 50.), Vec2::splat(88.));
            painter.image(
                icon.id(),
                image,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                Color32::WHITE,
            );
            if !loading.failed {
                let time = ctx.input(|input| input.time);
                let phase = (time % 1.35 / 1.35) as f32 * std::f32::consts::TAU;
                mascot::dance(painter, image, phase);
            }
            painter.text(
                center + vec2(0., 25.),
                Align2::CENTER_CENTER,
                "RUSTCEL",
                FontId::proportional(26.),
                ACCENT,
            );

            if !loading.failed {
                let track = Rect::from_center_size(center + vec2(0., 66.), vec2(220., 4.));
                painter.rect_filled(track, 2, TRACK);
                let percent = loading.progress.percent;
                if percent > 0 {
                    let width = track.width() * f32::from(percent) / 100.;
                    painter.rect_filled(
                        Rect::from_min_size(track.min, vec2(width, track.height())),
                        2,
                        HIGHLIGHT,
                    );
                }
                painter.text(
                    track.right_center() + vec2(10., 0.),
                    Align2::LEFT_CENTER,
                    format!("{percent}%"),
                    FontId::proportional(13.),
                    ACCENT,
                );
            }

            ui.put(
                Rect::from_center_size(center + vec2(0., 87.), vec2(area.width(), 25.)),
                egui::Label::new(
                    egui::RichText::new(loading.progress.stage)
                        .size(14.)
                        .color(INK),
                )
                .halign(egui::Align::Center),
            );
            if let Some(filename) = &loading.filename {
                ui.put(
                    Rect::from_center_size(
                        center + vec2(0., 111.),
                        vec2((area.width() - 72.).max(1.), 22.),
                    ),
                    egui::Label::new(egui::RichText::new(filename).size(12.).color(INK))
                        .truncate()
                        .halign(egui::Align::Center),
                );
            }

            if super::workspace_ui::CUSTOM_WINDOW_CHROME && loading.previous_window.is_none() {
                let close = Rect::from_min_size(area.right_top() - vec2(40., 0.), vec2(40., 32.));
                let label = egui::RichText::new("×").size(20.).color(INK);
                if ui
                    .put(close, egui::Button::new(label).frame(false))
                    .on_hover_text("Fechar janela")
                    .clicked()
                {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn frame(
        startup: &mut Startup,
        ctx: &egui::Context,
        time: f64,
        geometry: Rect,
        maximized: bool,
    ) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, geometry.size())),
            time: Some(time),
            ..Default::default()
        };
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.outer_rect = Some(geometry);
        viewport.inner_rect = Some(geometry);
        viewport.maximized = Some(maximized);
        viewport.monitor_size = Some(vec2(1920., 1080.));
        ctx.run(input, |ctx| startup.update_ui(ctx))
    }

    fn labels(output: &egui::FullOutput, names: &[&str]) {
        for &name in names {
            assert!(
                output.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Text(shape) if shape.galley.job.text == name)
                }),
                "{name:?}"
            );
        }
    }

    fn filled_bar(output: &egui::FullOutput) -> Option<Rect> {
        output.shapes.iter().find_map(|item| match &item.shape {
            egui::Shape::Rect(shape) if shape.fill == HIGHLIGHT => Some(shape.rect),
            _ => None,
        })
    }

    fn commands(output: &egui::FullOutput) -> &[ViewportCommand] {
        &output.viewport_output[&egui::ViewportId::ROOT].commands
    }

    #[test]
    fn startup_renders_in_compact_bounds_and_reaches_one_hundred_before_the_grid() {
        let ctx = egui::Context::default();
        let mut startup = Startup::new(&ctx, None, None);
        let window = Rect::from_center_size(Pos2::new(960., 520.), SPLASH_SIZE);
        let output = frame(&mut startup, &ctx, 0., window, false);
        let client = Rect::from_min_size(Pos2::ZERO, SPLASH_SIZE);
        assert!(output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Rect(shape) if shape.rect == client && shape.stroke.color == BORDER)
        }));
        assert!(startup.worker.is_none() && startup.app.is_none());
        assert!(output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == startup.icon.id())
        }));
        labels(&output, &["Carregando fontes…", "0%"]);
        assert!(filled_bar(&output).is_none());

        let (sender, receiver) = mpsc::channel();
        startup.worker = Some(receiver);
        sender
            .send(Preparation::Stage(OpenProgress {
                percent: 35,
                stage: "Lendo as preferências…",
            }))
            .unwrap();
        let next = frame(&mut startup, &ctx, 0.25, window, false);
        labels(&next, &["Lendo as preferências…", "35%"]);
        let bar = filled_bar(&next).unwrap();
        assert!((bar.width() - 77.).abs() < 0.1);
        assert_eq!(
            filled_bar(&frame(&mut startup, &ctx, 0.45, window, false)),
            Some(bar),
            "the fill depends on progress, not animation time"
        );
        sender
            .send(Preparation::Ready(Box::new(Workspace {
                fonts: grid_style::font_definitions(),
                profile: None,
                book: blank_workspace(),
            })))
            .unwrap();
        let complete = frame(&mut startup, &ctx, 0.46, window, false);
        labels(&complete, &["100%", "Pronto"]);
        let full = filled_bar(&complete).unwrap();
        assert_eq!(full.left(), bar.left());
        assert_eq!(full.width(), 220.);
        let ready = frame(&mut startup, &ctx, 0.48, window, false);
        assert!(
            commands(&ready).iter().any(
                |cmd| matches!(cmd, ViewportCommand::InnerSize(size) if *size == WORKSPACE_SIZE)
            )
        );
        let workspace = Rect::from_center_size(window.center(), WORKSPACE_SIZE);
        let grid = frame(&mut startup, &ctx, 0.50, workspace, false);
        labels(&grid, &["A"]);
    }

    #[test]
    fn opening_from_the_workspace_uses_real_progress_and_restores_the_window_on_failure() {
        let ctx = egui::Context::default();
        let mut startup = Startup::new(&ctx, None, None);
        let normal = Rect::from_min_size(Pos2::new(84., 62.), vec2(1160., 740.));
        let maximized = Rect::from_min_size(Pos2::ZERO, vec2(1920., 1040.));
        let compact = Rect::from_center_size(maximized.center(), SPLASH_SIZE);
        startup.app = Some(App::new(&ctx, None, None));
        startup.loading = None;
        frame(&mut startup, &ctx, 0., normal, false);

        let (sender, receiver) = mpsc::channel();
        let app = startup.app.as_mut().unwrap();
        app.task = Some(receiver);
        let progress = Arc::new(Mutex::new(OpenProgress {
            percent: 62,
            stage: "Lendo os dados das planilhas",
        }));
        app.opening_workbook = Some(super::super::WorkbookProgress {
            filename: "Registros.xlsx".into(),
            progress: progress.clone(),
            started: std::time::Instant::now(),
        });
        let switched = frame(&mut startup, &ctx, 0.1, maximized, true);
        assert!(
            commands(&switched)
                .iter()
                .any(|cmd| matches!(cmd, ViewportCommand::InnerSize(size) if *size == SPLASH_SIZE))
        );
        assert!(
            commands(&switched)
                .iter()
                .any(|cmd| matches!(cmd, ViewportCommand::Maximized(false)))
        );

        let zero = frame(&mut startup, &ctx, 0.12, compact, false);
        labels(&zero, &["RUSTCEL", "Registros.xlsx", "0%"]);
        let loading = frame(&mut startup, &ctx, 0.14, compact, false);
        labels(&loading, &["62%", "Lendo os dados das planilhas"]);
        let bar = filled_bar(&loading).unwrap();
        assert!((bar.width() - 136.4).abs() < 0.1);
        *progress.lock().unwrap() = OpenProgress {
            percent: 25,
            stage: "Etapa anterior",
        };
        let next = frame(&mut startup, &ctx, 0.16, compact, false);
        labels(&next, &["62%"]);
        assert_eq!(filled_bar(&next), Some(bar));

        sender
            .send(super::super::Finished::Error("Arquivo inválido.".into()))
            .unwrap();
        let restored = frame(&mut startup, &ctx, 0.18, compact, false);
        assert!(startup.loading.is_none());
        assert!(startup.app.as_ref().unwrap().model.is_some());
        let workspace = frame(&mut startup, &ctx, 0.2, maximized, true);
        labels(&workspace, &["Falha na operação · Arquivo inválido."]);
        let commands = commands(&restored);
        assert!(
            commands.iter().any(
                |cmd| matches!(cmd, ViewportCommand::OuterPosition(pos) if *pos == normal.min)
            )
        );
        assert!(
            commands.iter().any(
                |cmd| matches!(cmd, ViewportCommand::InnerSize(size) if *size == normal.size())
            )
        );
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd, ViewportCommand::Maximized(true)))
        );
    }

    #[test]
    fn launching_with_an_xlsx_reaches_one_hundred_only_after_it_is_loaded() {
        let ctx = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Abertura.xlsx");
        let mut book = blank_workspace();
        book.update_cell_with_text(0, 1, 1, "Conferência").unwrap();
        rustcel::book::save(&book, &path).unwrap();
        let mut startup = Startup::new(&ctx, Some(path.clone()), None);
        let window = Rect::from_min_size(Pos2::ZERO, SPLASH_SIZE);
        let output = frame(&mut startup, &ctx, 0., window, false);
        labels(&output, &["0%", "Abertura.xlsx"]);

        // Isolate the test from the user's real profile while exercising the file loader.
        let (sender, receiver) = mpsc::channel();
        startup.worker = Some(receiver);
        sender
            .send(Preparation::Stage(OpenProgress {
                percent: 65,
                stage: "Preparando a planilha…",
            }))
            .unwrap();
        let preparing = frame(&mut startup, &ctx, 0.02, window, false);
        labels(&preparing, &["9%"]);
        sender
            .send(Preparation::Ready(Box::new(Workspace {
                fonts: grid_style::font_definitions(),
                profile: None,
                book: blank_workspace(),
            })))
            .unwrap();

        let start = frame(&mut startup, &ctx, 0.04, window, false);
        labels(&start, &["15%"]);
        for index in 0..200 {
            let output = frame(
                &mut startup,
                &ctx,
                0.06 + f64::from(index) * 0.02,
                window,
                false,
            );
            let app = startup.app.as_ref().unwrap();
            if app.file.as_ref() == Some(&path) {
                assert!(app.opening_workbook.is_none());
                labels(&output, &["100%", "Planilha aberta"]);
                frame(&mut startup, &ctx, 5., window, false);
                let workspace = Rect::from_min_size(Pos2::ZERO, WORKSPACE_SIZE);
                let grid = frame(&mut startup, &ctx, 5.02, workspace, false);
                labels(&grid, &["Conferência"]);
                return;
            }
            assert!(startup.loading.as_ref().unwrap().progress.percent < 100);
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("o arquivo de teste não abriu");
    }
}
