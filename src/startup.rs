use super::{ACCENT, App, Book, Preferences, blank_workspace, grid_style, mascot, ui_preferences};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2, vec2};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

const SURFACE: Color32 = Color32::from_rgb(255, 248, 241);
const BORDER: Color32 = Color32::from_rgb(229, 216, 204);
const TRACK: Color32 = Color32::from_rgb(249, 221, 205);
const HIGHLIGHT: Color32 = Color32::from_rgb(235, 116, 52);
const INK: Color32 = Color32::from_rgb(54, 34, 25);

type Profile = (ui_preferences::Store, Preferences, Vec<PathBuf>);

enum Preparation {
    Stage(&'static str),
    Ready(Box<Workspace>),
}

struct Workspace {
    fonts: egui::FontDefinitions,
    profile: Option<Profile>,
    book: Book,
}

pub(super) struct Startup {
    icon: egui::TextureHandle,
    path: Option<PathBuf>,
    measurement: Option<PathBuf>,
    worker: Option<Receiver<Preparation>>,
    app: Option<App>,
    first_frame: bool,
    stage: &'static str,
    failed: bool,
}

impl Startup {
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>, measurement: Option<PathBuf>) -> Self {
        Self {
            icon: super::brand_texture(ctx),
            path,
            measurement,
            worker: None,
            app: None,
            first_frame: true,
            stage: "Carregando fontes…",
            failed: false,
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
                announce(Preparation::Stage("Lendo as preferências…"));
                let profile = ui_preferences::profile_path().map(ui_preferences::Store::open);
                announce(Preparation::Stage("Preparando a planilha…"));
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
        self.failed = true;
        self.worker = None;
        self.stage = "Não foi possível iniciar o RUSTCEL.";
    }

    fn preparing(&mut self, ctx: &egui::Context) -> bool {
        if self.first_frame {
            // Present the splash before starting file I/O and constructing the workbook.
            self.first_frame = false;
            return true;
        }
        if self.app.is_none() && !self.failed && self.worker.is_none() {
            self.begin(ctx);
        }
        if let Some(worker) = &self.worker {
            loop {
                match worker.try_recv() {
                    Ok(Preparation::Stage(stage)) => self.stage = stage,
                    Ok(Preparation::Ready(workspace)) => {
                        let Workspace {
                            fonts,
                            profile,
                            book,
                        } = *workspace;
                        // egui installs the worksheet fonts at the next frame boundary.
                        ctx.set_fonts(fonts);
                        let mut app = App::from_workspace(
                            ctx,
                            self.icon.clone(),
                            book,
                            self.measurement.take(),
                        );
                        if let Some(profile) = profile {
                            app.apply_preferences(profile);
                        }
                        if let Some(path) = self.path.take() {
                            app.open(ctx.clone(), path);
                            self.stage = "Preparando o arquivo…";
                        } else {
                            self.stage = "Preparando a planilha…";
                        }
                        self.app = Some(app);
                        self.worker = None;
                        ctx.request_repaint();
                        return true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.fail();
                        break;
                    }
                }
            }
        }
        if let Some(app) = &mut self.app {
            app.receive(ctx);
            if let Some(opening) = &app.opening_workbook {
                self.stage = opening
                    .progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .stage;
            } else {
                return false;
            }
        }
        true
    }

    fn update_ui(&mut self, ctx: &egui::Context) {
        if self.preparing(ctx) {
            let time = ctx.input(|input| input.time);
            show(ctx, &self.icon, self.stage, (!self.failed).then_some(time));
            if !self.failed {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        } else if let Some(app) = &mut self.app {
            app.update_view(ctx);
            app.save_preferences(ctx);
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

fn show(ctx: &egui::Context, icon: &egui::TextureHandle, stage: &str, time: Option<f64>) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(SURFACE))
        .show(ctx, |ui| {
            let area = ui.max_rect();
            let panel = Rect::from_center_size(
                area.center(),
                (area.size() - Vec2::splat(28.)).min(vec2(560., 320.)),
            );
            let center = panel.center();
            let painter = ui.painter();
            painter.rect_stroke(
                panel,
                6,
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
            if let Some(time) = time {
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

            let track = Rect::from_center_size(center + vec2(0., 66.), vec2(220., 4.));
            if let Some(time) = time {
                let width = track.width() * 0.34;
                let phase = (time % 2.1 / 2.1) as f32 * std::f32::consts::TAU;
                let left = track.left() + (track.width() - width) * (1. - phase.cos()) * 0.5;
                painter.rect_filled(track, 2, TRACK);
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(left, track.top()), vec2(width, track.height())),
                    2,
                    HIGHLIGHT,
                );
            }
            ui.put(
                Rect::from_center_size(center + vec2(0., 85.), vec2(panel.width(), 25.)),
                egui::Label::new(egui::RichText::new(stage).size(14.).color(INK))
                    .halign(egui::Align::Center),
            );
            if super::workspace_ui::CUSTOM_WINDOW_CHROME {
                let close = Rect::from_min_size(area.right_top() - vec2(40., 0.), vec2(40., 32.));
                let label = egui::RichText::new("×").size(20.).color(INK);
                if ui
                    .put(close, egui::Button::new(label).frame(false))
                    .on_hover_text("Fechar janela")
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_draws_the_embedded_icon_and_stage_before_preparing_the_workbook() {
        let ctx = egui::Context::default();
        let mut startup = Startup::new(&ctx, None, None);
        let frame = |startup: &mut Startup, time| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 600.))),
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| startup.update_ui(ctx),
            )
        };
        let output = frame(&mut startup, 0.);
        assert!(startup.worker.is_none() && startup.app.is_none());
        assert!(output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == startup.icon.id())
        }));
        assert!(output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(shape) if shape.galley.job.text == "Carregando fontes…")
        }));

        let (sender, receiver) = mpsc::channel();
        startup.worker = Some(receiver);
        sender
            .send(Preparation::Stage("Lendo as preferências…"))
            .unwrap();
        let next = frame(&mut startup, 0.45);
        assert!(next.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(shape) if shape.galley.job.text == "Lendo as preferências…")
        }));
        let bar = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(shape) if shape.fill == HIGHLIGHT => Some(shape.rect),
                    _ => None,
                })
                .unwrap()
        };
        assert_ne!(bar(&output), bar(&next));

        sender
            .send(Preparation::Ready(Box::new(Workspace {
                fonts: grid_style::font_definitions(),
                profile: None,
                book: blank_workspace(),
            })))
            .unwrap();
        frame(&mut startup, 0.46);
        let ready = frame(&mut startup, 0.47);
        assert!(ready.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(shape) if shape.galley.job.text == "A")
        }));
        assert!(!ready.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Rect(shape) if shape.fill == HIGHLIGHT)
        }));
    }
}
