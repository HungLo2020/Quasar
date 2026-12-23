//! A "security camera" inset: a second, top-down view of the same world
//! drawn into a `quasar-ui` viewport target and shown in a HUD panel,
//! all on the one shared device. Nothing here is editor code: any game
//! can use the same control for minimaps, character previews or debug
//! views.
use crate::demo::Demo;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_2d::{Canvas, DisplayOptions, LoadOp, Rect};
use quasar_render_3d::{Camera3D, Draw3D, Material, PassOptions, RenderState3D};
use quasar_ui::Rect as UiRect;
use quasar_ui::viewport_target::ViewportTarget;
use vulkanic_gal::CommandBuffer;

/// Clear colour of the inset view.
pub const INSET_CLEAR: [f32; 4] = [0.05, 0.25, 0.12, 1.0];

/// The inset's own 3D state and target.
pub struct SecurityCamera {
    three_d: RenderState3D,
    target: Option<ViewportTarget>,
}

impl SecurityCamera {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Ok(Self {
            three_d: RenderState3D::new(gpu)?,
            target: None,
        })
    }

    /// The HUD cell the inset fills in a `width` by `height` frame.
    pub fn cell(width: u32, height: u32) -> UiRect {
        let (w, h) = (width as f32 * 0.3, height as f32 * 0.3);
        UiRect::new(width as f32 - w - 10.0, height as f32 - h - 10.0, w, h)
    }

    /// The world from `Demo::commands`, then the inset drawn over it.
    pub fn commands(
        &mut self,
        demo: &mut Demo,
        gpu: &Gpu,
        target: &RenderTarget,
        angle: f32,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        let mut commands = demo.commands(gpu, target, angle, false)?;
        let cell = Self::cell(target.width, target.height);
        let inset = match self.target.as_mut() {
            Some(t) => {
                t.fit(gpu, &mut demo.two_d, &mut demo.textures, cell, 1.0)?;
                t
            }
            None => self.target.insert(ViewportTarget::new(
                gpu,
                &mut demo.two_d,
                &mut demo.textures,
                cell,
                1.0,
            )?),
        };
        let (w, h) = inset.size();
        let view = quasar_math::look_at(
            Vec3::new(0.0, 6.0, -5.0),
            Vec3::new(0.0, 0.0, -5.0),
            Vec3::new(0.0, 0.0, -1.0),
        )
        .ok_or_else(|| quasar_frame::error("inset camera"))?;
        let projection = quasar_math::perspective(0.8, w as f32 / h as f32, 0.1, 50.0)
            .ok_or_else(|| quasar_frame::error("inset projection"))?;
        let world = self.three_d.prepare(
            gpu,
            inset.target(),
            Camera3D {
                view_projection: projection * view,
                light_direction: [0.2, 1.0, 0.3],
            },
            &[Draw3D {
                mesh: &demo.mesh,
                model: Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0))
                    * Mat4::from_rotation_y(angle),
                material: Material::textured(&demo.image_view),
            }],
            PassOptions {
                clear_color: Some(INSET_CLEAR),
                clear_depth: true,
            },
        )?;
        commands.push(world.commands);
        let mut canvas = Canvas::new(target.width, target.height).map_err(quasar_frame::error)?;
        let r = cell;
        canvas.rect(
            Rect::new(r.x - 2.0, r.y - 2.0, r.width + 4.0, r.height + 4.0),
            [135, 215, 220, 255],
        );
        canvas.sprite(inset.sprite());
        canvas.text([r.x + 4.0, r.y + 4.0], "CAM 2", 1.0, [235, 245, 250, 255]);
        let hud = demo.two_d.prepare(
            gpu,
            &canvas,
            &demo.textures,
            target,
            DisplayOptions::default(),
            LoadOp::Load,
        )?;
        commands.push(hud.commands);
        Ok(commands)
    }

    pub fn release(&mut self, demo: &mut Demo, gpu: &Gpu) -> GraphicsResult<()> {
        if let Some(t) = self.target.take() {
            t.release(&mut demo.two_d, &mut demo.textures)?;
        }
        self.three_d.release(gpu)
    }
}
