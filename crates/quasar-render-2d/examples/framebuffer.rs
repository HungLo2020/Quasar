//! Shows a picture that the program draws itself, pixel by pixel: for
//! emulators, old games and software renderers.
//!
//! cargo run -p quasar-render-2d --example framebuffer --features native -- [--frames N]

use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
use quasar_render_2d::{DisplayOptions, FramebufferPresenter, GraphicsError};
use quasar_window::WindowConfig;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 400;

struct Framebuffer {
    pixels: Vec<u8>,
    presenter: Option<FramebufferPresenter>,
    /// Stops after so many frames.
    frames: Option<u64>,
}

fn paint(pixels: &mut [u8], frame: u64) {
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (index as u32 % WIDTH) as u8;
        let y = (index as u32 / WIDTH) as u8;
        let shift = frame as u8;
        *pixel = [x.wrapping_add(shift), y, (x ^ y).wrapping_add(shift), 255];
    }
}

impl Application for Framebuffer {
    type Error = GraphicsError;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), GraphicsError> {
        if let Some(window) = context.window {
            self.presenter = Some(FramebufferPresenter::new(
                window.shared_native(),
                context.size,
                (WIDTH, HEIGHT),
                DisplayOptions::default(),
            )?);
        }
        Ok(())
    }

    fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, GraphicsError> {
        paint(&mut self.pixels, context.frame);
        if let Some(presenter) = &mut self.presenter {
            presenter.resize(context.size.0, context.size.1);
            presenter.present(&self.pixels)?;
        }
        if self.frames.is_some_and(|frames| context.frame >= frames) {
            return Ok(Flow::Exit);
        }
        Ok(Flow::Continue)
    }
}

impl DesktopApplication for Framebuffer {}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let frames = match args.next().as_deref() {
        None => None,
        Some("--frames") => Some(args.next().ok_or("--frames needs a number")?.parse()?),
        Some(other) => return Err(format!("unknown argument {other}").into()),
    };
    let window = WindowConfig {
        title: "Framebuffer".into(),
        application_id: "quasar-framebuffer".into(),
        size: (WIDTH, HEIGHT),
        ..WindowConfig::default()
    };
    let program = Framebuffer {
        pixels: vec![0; (WIDTH * HEIGHT * 4) as usize],
        presenter: None,
        frames,
    };
    run(program, AppConfig::for_window(window))
}
