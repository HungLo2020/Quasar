//! A depth texture to draw into, or a rectangle of it.
use vulkanic_gal::{
    CommandEncoder, LoadOp, Operations, RenderPass, RenderPassDepthStencilAttachment,
    RenderPassDescriptor, StoreOp, TextureView,
};

/// A depth texture to draw into, or a rectangle of it: one shadow map among
/// others, for example.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthArea {
    pub view: TextureView,
    /// Left, top, width and height in pixels. `None` for all of it.
    pub area: Option<[u32; 4]>,
}

impl DepthArea {
    /// Its width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        let size = self.view.texture().size();
        self.area
            .map_or([size.width, size.height], |[_, _, w, h]| [w, h])
    }

    /// Begins a pass without colors that draws into it, over what is there.
    pub fn pass<'e>(&self, encoder: &'e mut CommandEncoder, label: &str) -> RenderPass<'e> {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &self.view,
                depth_ops: Some(Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        self.limit(&mut pass);
        pass
    }

    /// Fits what `pass` draws into the rectangle. For passes that you begin
    /// yourself.
    pub fn limit(&self, pass: &mut RenderPass<'_>) {
        if let Some([x, y, w, h]) = self.area {
            let [left, top, width, height] = [x, y, w, h].map(|v| v as f32);
            pass.set_viewport(left, top, width, height, 0.0, 1.0);
            pass.set_scissor_rect(x, y, w, h);
        }
    }
}

impl From<&DepthArea> for DepthArea {
    fn from(area: &DepthArea) -> Self {
        area.clone()
    }
}

impl From<TextureView> for DepthArea {
    fn from(view: TextureView) -> Self {
        Self { view, area: None }
    }
}

impl From<&TextureView> for DepthArea {
    fn from(view: &TextureView) -> Self {
        view.clone().into()
    }
}
