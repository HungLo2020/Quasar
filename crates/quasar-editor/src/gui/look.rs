//! The ball with a shader in a plugin's panel
//! ([`PanelItem::Look`](crate::plugin::PanelItem::Look)), drawn by the game's
//! own renderer as long as the panel shows it.
use crate::asset_pictures::{BACKGROUND, Host, NODE, pose};
use crate::scene_view::{RendererFactory, ViewportFrame, ViewportRenderer, camera_override};
use crate::view::ViewCamera;
use crate::workbench::{LOOK_IMAGE, Look};
use crate::xform::Xform;
use crate::{CameraState, Editor, PlayMode};
use quasar_assets::drafts;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_2d::{RenderState2D, Textures};
use quasar_ui::Rect;
use quasar_ui::viewport_target::ViewportTarget;
use std::collections::BTreeMap;
use std::path::PathBuf;
use vulkanic_gal::CommandBuffer;

/// The file that the shader is read from. There is none: it is only a draft.
const FILE: &str = ".quasar-look";

struct Shown {
    renderer: Box<dyn ViewportRenderer>,
    target: ViewportTarget,
    size: [f32; 2],
    zoom: f32,
    /// The scene that the ball is in.
    studio: Option<Editor>,
    camera: CameraState,
    at: Xform,
    file: PathBuf,
    text: String,
}

/// See the module docs.
#[derive(Default)]
pub(super) struct LookPicture {
    factory: Option<RendererFactory>,
    shown: Option<Shown>,
}

impl LookPicture {
    pub fn set_factory(&mut self, factory: Option<RendererFactory>) {
        self.factory = factory;
    }

    /// Whether the window has to go on drawing until the ball is there.
    pub fn is_loading(&self) -> bool {
        (self.shown.as_ref()).is_some_and(|s| s.renderer.is_loading())
    }

    pub fn draw(
        &mut self,
        host: &mut Host<'_>,
        editor: &Editor,
        look: Option<&Look>,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        // The running game has the graphics card for itself.
        let stopped = editor.state().play.mode == PlayMode::Stopped;
        let Some(look) = look.filter(|_| stopped) else {
            self.release(host.gpu, host.state, host.textures)?;
            host.ui.remove_texture(LOOK_IMAGE);
            return Ok(Vec::new());
        };
        let fits = |s: &Shown| {
            let name = format!("{FILE}{}", look.suffix);
            let file = editor.assets_root().join(name);
            s.size == look.size && s.zoom == host.zoom && s.file == file
        };
        if !self.shown.as_ref().is_some_and(fits) {
            self.release(host.gpu, host.state, host.textures)?;
            // A ball without a shader would only flash up.
            if look.text.is_empty() {
                return Ok(Vec::new());
            }
            self.shown = self.start(host, editor, look)?;
        }
        let Some(shown) = &mut self.shown else {
            return Ok(Vec::new());
        };
        if !look.text.is_empty() && shown.text != look.text {
            shown.text.clone_from(&look.text);
            drafts::set(&shown.file, Some(look.text.clone().into_bytes()));
        }
        let Some(studio) = &shown.studio else {
            return Ok(Vec::new());
        };
        let rect = Rect::new(0.0, 0.0, shown.size[0], shown.size[1]);
        let view = ViewCamera::new(&shown.camera, rect);
        let world = BTreeMap::from([(NODE.to_owned(), shown.at)]);
        // Pictures of the window are the same each time.
        let time = if host.wait {
            0.0
        } else {
            crate::plugin::preview_ms() as f64 / 1000.0
        };
        let frame = ViewportFrame {
            editor: studio,
            view: &view,
            camera: camera_override(&view, shown.target.size()),
            world: &world,
            ui: None,
            size: None,
            time: Some(time),
            wait: host.wait,
        };
        let target = shown.target.target();
        let mut commands = vec![super::clear_target(host.gpu, target, BACKGROUND)];
        commands.extend(shown.renderer.render(host.gpu, target, &frame)?);
        host.ui.set_texture(LOOK_IMAGE, shown.target.texture());
        Ok(commands)
    }

    fn start(
        &mut self,
        host: &mut Host<'_>,
        editor: &Editor,
        look: &Look,
    ) -> GraphicsResult<Option<Shown>> {
        let Some(factory) = &self.factory else {
            return Ok(None);
        };
        let name = format!("{FILE}{}", look.suffix);
        let file = editor.assets_root().join(&name);
        drafts::set(&file, Some(look.text.clone().into_bytes()));
        let size = (look.size[0], look.size[1]);
        let mut studio = None;
        let Some((camera, at)) = pose(&mut studio, editor, &name, size) else {
            drafts::set(&file, None);
            return Ok(None);
        };
        let rect = Rect::new(0.0, 0.0, size.0, size.1);
        Ok(Some(Shown {
            renderer: factory(host.gpu)?,
            target: ViewportTarget::new(host.gpu, host.state, host.textures, rect, host.zoom)?,
            size: look.size,
            zoom: host.zoom,
            studio,
            camera,
            at: at.unwrap_or(Xform::IDENTITY),
            file,
            text: look.text.clone(),
        }))
    }

    /// Frees everything.
    pub fn release(
        &mut self,
        gpu: &Gpu,
        state: &mut RenderState2D,
        textures: &mut Textures,
    ) -> GraphicsResult<()> {
        let Some(mut shown) = self.shown.take() else {
            return Ok(());
        };
        drafts::set(&shown.file, None);
        shown.target.release(state, textures)?;
        shown.renderer.release(gpu)
    }
}
