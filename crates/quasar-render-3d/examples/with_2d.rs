//! A 3D cube with 2D drawing on top, on one device and in one frame. Both
//! use the same texture. The program has its own winit loop, for games that
//! can't use `quasar-app`.
//!
//! cargo run -p quasar-render-3d --example with_2d -- [--frames N]

use quasar_frame::{CompletionPolicy, FrameSurface, Gpu, GraphicsResult, RenderTarget, error};
use quasar_math::{Mat4, Vec3, perspective};
use quasar_render_2d::{
    Canvas, DisplayOptions, LoadOp, Rect, RenderState2D, Sprite, TextureId, Textures,
};
use quasar_render_3d::{Camera3D, Draw3D, Material, Mesh, MeshData, PassOptions, RenderState3D};
use quasar_window::winit::application::ApplicationHandler;
use quasar_window::winit::event::WindowEvent;
use quasar_window::winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use quasar_window::winit::window::WindowId;
use quasar_window::{GameWindow, WindowConfig};
use vulkanic_gal::{CommandBuffer, TextureView};

/// What is drawn.
struct Picture {
    three_d: RenderState3D,
    two_d: RenderState2D,
    cube: Mesh,
    checker: TextureView,
    textures: Textures,
    /// `checker`, as the 2D renderer knows it.
    checker_2d: TextureId,
}

impl Picture {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let pixels: Vec<u8> = (0..64)
            .flat_map(|i| match (i % 8 / 2 + i / 8 / 2) % 2 {
                0 => [225, 170, 75, 255],
                _ => [35, 135, 185, 255],
            })
            .collect();
        let (_, checker) = quasar_frame::rgba8_texture(gpu, "checker", 8, 8, &pixels)?;
        let mut two_d = RenderState2D::new(gpu)?;
        let mut textures = Textures::default();
        let checker_2d = two_d.register_texture(gpu, &mut textures, &checker)?;
        let cube = MeshData::cube();
        Ok(Self {
            three_d: RenderState3D::new(gpu)?,
            two_d,
            cube: Mesh::upload(gpu, &cube.vertices, &cube.indices)?,
            checker,
            textures,
            checker_2d,
        })
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        angle: f32,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        let aspect = target.width as f32 / target.height as f32;
        let projection = perspective(0.9, aspect, 0.1, 100.0).ok_or_else(|| error("no view"))?;
        let world = self.three_d.prepare(
            gpu,
            target,
            Camera3D {
                view_projection: projection * Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0)),
                light_direction: [0.4, 0.8, 1.0],
            },
            &[Draw3D {
                mesh: &self.cube,
                model: Mat4::from_rotation_y(angle) * Mat4::from_rotation_x(-0.35),
                material: Material::textured(&self.checker),
            }],
            PassOptions::default(),
        )?;

        let mut canvas = Canvas::new(target.width, target.height).map_err(error)?;
        canvas.rect(Rect::new(12.0, 12.0, 220.0, 56.0), [7, 15, 25, 210]);
        canvas.text([24.0, 32.0], "2D ON TOP OF 3D", 1.0, [235, 245, 250, 255]);
        canvas.sprite(Sprite::new(
            self.checker_2d,
            Rect::new(188.0, 24.0, 32.0, 32.0),
        ));
        let overlay = self.two_d.prepare(
            gpu,
            &canvas,
            &self.textures,
            target,
            DisplayOptions::default(),
            // Keeps what the 3D renderer drew.
            LoadOp::Load,
        )?;
        Ok(vec![world.commands, overlay.commands])
    }
}

struct Running {
    window: GameWindow,
    gpu: Gpu,
    surface: FrameSurface,
    picture: Picture,
}

impl Running {
    fn new(events: &ActiveEventLoop) -> Result<Self, Box<dyn std::error::Error>> {
        let window = GameWindow::create(
            events,
            &WindowConfig {
                title: "3D with 2D".into(),
                application_id: "quasar-with-2d".into(),
                size: (800, 600),
                ..WindowConfig::default()
            },
        )?;
        let size = window.inner_size();
        let (gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)?;
        let picture = Picture::new(&gpu)?;
        Ok(Self {
            window,
            gpu,
            surface,
            picture,
        })
    }
}

#[derive(Default)]
struct Program {
    running: Option<Running>,
    frame: u64,
    /// Stops after so many frames.
    frames: Option<u64>,
    failed: Option<Box<dyn std::error::Error>>,
}

impl ApplicationHandler for Program {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(ControlFlow::Poll);
        match Running::new(events) {
            Ok(running) => self.running = Some(running),
            Err(failed) => {
                self.failed = Some(failed);
                events.exit();
            }
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.running = None;
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        let update = running.window.process(&event);
        if let Some(size) = update.resized {
            running.surface.resize(size.width, size.height);
        }
        if update.redraw_requested {
            let picture = &mut running.picture;
            let angle = self.frame as f32 * 0.012;
            let drawn =
                running
                    .surface
                    .render(&running.gpu, CompletionPolicy::Poll, |gpu, target| {
                        picture.draw(gpu, target, angle)
                    });
            if let Err(failed) = drawn {
                self.failed = Some(failed.into());
                events.exit();
            }
            self.frame += 1;
        }
        if update.close_requested || self.frames.is_some_and(|frames| self.frame >= frames) {
            events.exit();
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(running) = &self.running
            && running.window.drawable()
        {
            running.window.native().request_redraw();
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let frames = match args.next().as_deref() {
        None => None,
        Some("--frames") => Some(args.next().ok_or("--frames needs a number")?.parse()?),
        Some(other) => return Err(format!("unknown argument {other}").into()),
    };
    let mut program = Program {
        frames,
        ..Program::default()
    };
    EventLoop::new()?.run_app(&mut program)?;
    match program.failed {
        Some(failed) => Err(failed),
        None => Ok(()),
    }
}
