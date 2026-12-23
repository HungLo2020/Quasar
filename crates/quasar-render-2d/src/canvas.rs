use crate::{Camera2D, Color, Filter, Rect, Result, TextureId, Textures, Transform2D, invalid};
/// The most quads of one canvas.
pub(crate) const MAX_QUADS: usize = 1_000_000;
/// One ordered, transformed quad.
#[derive(Debug, Clone)]
pub struct Quad {
    pub texture: TextureId,
    pub palette: Option<crate::PaletteBinding>,
    pub pixels: crate::PixelState,
    pub origin: [f32; 2],
    pub x: [f32; 2],
    pub y: [f32; 2],
    /// See [`Sprite::source`].
    pub source: Option<Rect>,
    /// See [`Sprite::source_uv`].
    pub source_uv: Option<Rect>,
    pub color: Color,
    pub clip: Rect,
    pub filter: Option<Filter>,
    /// Per-corner colours `[top-left, top-right, bottom-left,
    /// bottom-right]` (in the quad's own axes), multiplied with `color`.
    /// `None` is white at every corner. Colours interpolate linearly across
    /// the two triangles the quad is drawn as, split along the top-left to
    /// bottom-right diagonal, on the GPU and in
    /// the reference renderer alike.
    pub corners: Option<[Color; 4]>,
    /// How the quad combines with what is already drawn.
    pub blend: BlendMode,
    /// One of [`Canvas::masks`]: see [`Canvas::set_mask`].
    pub mask: Option<MaskId>,
}

/// A picture whose alpha hides what is drawn outside it
/// ([`Canvas::set_mask`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mask {
    pub texture: TextureId,
    /// Where the picture lies. Nothing shows outside this rectangle.
    pub destination: Rect,
    /// The part of the picture to use, in texels (`None`: all of it).
    pub source: Option<Rect>,
}

/// One of the [masks](Canvas::masks) of a canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskId(pub(crate) u32);

/// A [`Mask`] as [`Quad`]s are drawn through it: placed on the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadMask {
    pub texture: TextureId,
    pub origin: [f32; 2],
    pub x: [f32; 2],
    pub y: [f32; 2],
    pub source: Option<Rect>,
}

impl QuadMask {
    /// The part of the picture to use, in texels of one of this size.
    pub(crate) fn source_in(&self, (width, height): (u32, u32)) -> Rect {
        let whole = Rect::new(0.0, 0.0, width as f32, height as f32);
        self.source.unwrap_or(whole)
    }
    pub(crate) fn finite(&self) -> bool {
        let numbers = self.origin.iter().chain(&self.x).chain(&self.y);
        numbers.into_iter().all(|v| v.is_finite())
    }
}

/// Whether a part of a texture lies in it.
fn source_fits(source: Option<Rect>, (width, height): (u32, u32)) -> bool {
    source.is_none_or(|r| {
        r.valid()
            && r.x >= 0.0
            && r.y >= 0.0
            && r.x + r.width <= width as f32
            && r.y + r.height <= height as f32
    })
}

impl Quad {
    /// The source rectangle in texels of an image of this size.
    pub(crate) fn texels(&self, (width, height): (u32, u32)) -> Rect {
        let [width, height] = [width as f32, height as f32];
        match (self.source_uv, self.source) {
            (Some(uv), _) => Rect::new(
                uv.x * width,
                uv.y * height,
                uv.width * width,
                uv.height * height,
            ),
            (None, Some(texels)) => texels,
            (None, None) => Rect::new(0.0, 0.0, width, height),
        }
    }
}

/// The order a quad's six vertices (two triangles) reach the GPU. Both
/// triangles always share the top-left to bottom-right diagonal, so coverage
/// and corner-colour gradients are the same in every order; what changes is
/// the order the rasterizer interpolates in, which decides the last bits of an
/// interpolated texture coordinate. A game reproducing another renderer's
/// sprite output pixel for pixel ([`Filter::NearestSampled`](crate::Filter))
/// sets the order that renderer uses.
///
/// Corners are numbered 0 top-left, 1 top-right, 2 bottom-left and
/// 3 bottom-right (the order of [`Quad`] corner colours).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QuadVertexOrder([u8; 6]);
impl QuadVertexOrder {
    /// `(top-left, top-right, bottom-right), (top-left, bottom-right,
    /// bottom-left)`: clockwise on screen. The default.
    pub const CLOCKWISE: Self = Self([0, 1, 3, 0, 3, 2]);
    /// `(top-left, bottom-left, bottom-right), (bottom-right, top-right,
    /// top-left)`: the corners listed top-left, bottom-left, bottom-right,
    /// top-right and drawn with indices `0 1 2 2 3 0`, a common quad index
    /// buffer.
    pub const COUNTER_CLOCKWISE: Self = Self([0, 2, 3, 3, 1, 0]);
    /// Any order of the two triangles and their vertices, as corner numbers.
    /// `None` unless one triangle is top-left, top-right and bottom-right and
    /// the other top-left, bottom-right and bottom-left, in any order.
    pub fn new(corners: [u8; 6]) -> Option<Self> {
        let triangle = |t: &[u8]| {
            let mut t = [t[0], t[1], t[2]];
            t.sort_unstable();
            t
        };
        let (a, b) = (triangle(&corners[..3]), triangle(&corners[3..]));
        let valid = matches!((a, b), ([0, 1, 3], [0, 2, 3]) | ([0, 2, 3], [0, 1, 3]));
        valid.then_some(Self(corners))
    }
    /// The six corner numbers, in drawing order.
    pub fn corners(self) -> [u8; 6] {
        self.0
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn packed(self) -> u32 {
        self.0
            .iter()
            .enumerate()
            .map(|(i, &c)| u32::from(c) << (2 * i))
            .sum()
    }
}
impl Default for QuadVertexOrder {
    fn default() -> Self {
        Self::CLOCKWISE
    }
}

/// How a quad's colour `src` combines with the colour `dst` already in the
/// target. Draw order is always kept, whatever the mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    /// Straight alpha blending: `src * a + dst * (1 - a)`; alpha
    /// `a + dst_a * (1 - a)`.
    #[default]
    Alpha,
    /// Blending disabled: `src` replaces `dst`, alpha included.
    Replace,
    /// `src * a + dst`, alpha the same (OpenGL `SRC_ALPHA, ONE`).
    Additive,
    /// `src * (1 - dst) + dst * (1 - src)`; alpha `src_a` (OpenGL
    /// `ONE_MINUS_DST_COLOR, ONE_MINUS_SRC_COLOR, ONE, ZERO`): a
    /// crosshair or caret that shows on any background.
    Invert,
    /// `src * dst`; alpha keeps `dst_a` (`DST_COLOR, ZERO, ZERO, ONE`).
    /// Transparent texels should be white to leave `dst` unchanged.
    Multiply,
    /// [`Invert`](Self::Invert) as far as `src` is opaque: at alpha 0 nothing
    /// changes, with opaque white `dst` becomes `1 - dst`. Alpha keeps
    /// `dst_a`. For selections and carets over any background.
    InvertAlpha,
    /// [`Multiply`](Self::Multiply) as far as `src` is opaque: at alpha 0
    /// nothing changes. Alpha keeps `dst_a`.
    MultiplyAlpha,
    /// Premultiplied alpha: `src + dst * (1 - a)`, alpha the same (`ONE,
    /// ONE_MINUS_SRC_ALPHA` for both): premultiplied images and offscreen
    /// layers composited back.
    Premultiplied,
    /// Pure additive: `src + dst`, alpha the same (`ONE, ONE`): light glows
    /// and particles. [`Additive`](Self::Additive) weights `src` by its alpha.
    AddOne,
    /// Source-colour additive: `src * src + dst`; alpha keeps `dst_a`
    /// (`SRC_COLOR, ONE, ZERO, ONE`): glint and shine overlays.
    AddSourceColor,
    /// Inverse source-colour modulate: `dst * (1 - src)`; alpha keeps
    /// `dst_a` (`ZERO, ONE_MINUS_SRC_COLOR, ZERO, ONE`): vignettes and
    /// darkening masks.
    InverseModulate,
    /// Any colour and alpha factors and operations, like a GPU blend state.
    Custom(BlendFactors),
}

/// A blend factor ([`BlendComponent`]). `Src`/`Dst` are the colours, `*Alpha`
/// their alpha; all values are 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendFactor {
    Zero,
    One,
    Src,
    OneMinusSrc,
    SrcAlpha,
    OneMinusSrcAlpha,
    Dst,
    OneMinusDst,
    DstAlpha,
    OneMinusDstAlpha,
}

/// How the weighted source and destination are combined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BlendOperation {
    /// `src * src_factor + dst * dst_factor`.
    #[default]
    Add,
    /// `src * src_factor - dst * dst_factor`.
    Subtract,
    /// `dst * dst_factor - src * src_factor`.
    ReverseSubtract,
    /// `min(src, dst)` (factors ignored; set them to `One`).
    Min,
    /// `max(src, dst)` (factors ignored; set them to `One`).
    Max,
}

/// One blend equation: `operation(src * src_factor, dst * dst_factor)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlendComponent {
    pub src_factor: BlendFactor,
    pub dst_factor: BlendFactor,
    pub operation: BlendOperation,
}

impl BlendComponent {
    /// `src * src_factor + dst * dst_factor`.
    pub const fn add(src_factor: BlendFactor, dst_factor: BlendFactor) -> Self {
        Self {
            src_factor,
            dst_factor,
            operation: BlendOperation::Add,
        }
    }
}

/// Colour and alpha blend equations for [`BlendMode::Custom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlendFactors {
    pub color: BlendComponent,
    pub alpha: BlendComponent,
}

impl BlendMode {
    /// The factors this mode blends with (`None` for
    /// [`Replace`](Self::Replace), which turns blending off).
    pub fn factors(self) -> Option<BlendFactors> {
        use BlendFactor as F;
        let pair = |color, alpha| Some(BlendFactors { color, alpha });
        let add = BlendComponent::add;
        match self {
            Self::Replace => None,
            Self::Alpha => pair(
                add(F::SrcAlpha, F::OneMinusSrcAlpha),
                add(F::One, F::OneMinusSrcAlpha),
            ),
            Self::Additive => pair(add(F::SrcAlpha, F::One), add(F::SrcAlpha, F::One)),
            Self::Invert => pair(add(F::OneMinusDst, F::OneMinusSrc), add(F::One, F::Zero)),
            Self::Multiply => pair(add(F::Dst, F::Zero), add(F::Zero, F::One)),
            // Of a colour that `Weight::Alpha` multiplied with its alpha.
            Self::InvertAlpha => pair(add(F::OneMinusDst, F::OneMinusSrc), add(F::Zero, F::One)),
            Self::MultiplyAlpha => pair(add(F::Dst, F::OneMinusSrcAlpha), add(F::Zero, F::One)),
            Self::Premultiplied => pair(
                add(F::One, F::OneMinusSrcAlpha),
                add(F::One, F::OneMinusSrcAlpha),
            ),
            Self::AddOne => pair(add(F::One, F::One), add(F::One, F::One)),
            Self::AddSourceColor => pair(add(F::Src, F::One), add(F::Zero, F::One)),
            Self::InverseModulate => pair(add(F::Zero, F::OneMinusSrc), add(F::Zero, F::One)),
            Self::Custom(factors) => Some(factors),
        }
    }
}

/// How a quad's colour changes before it is blended, so that a mask fades it
/// out in every mode. The numbers are the shader's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    /// The mask scales alpha only: the mode weights the colour by it.
    Plain = 0,
    /// The mask scales the colour too: black changes nothing.
    Color = 1,
    /// The mask moves the colour to white: white changes nothing.
    White = 2,
    /// The mode squares the colour.
    Squared = 3,
    /// The colour is multiplied with its alpha, mask or not.
    Alpha = 4,
}

impl BlendMode {
    pub(crate) fn weight(self) -> Weight {
        match self {
            Self::Alpha | Self::Additive | Self::Replace | Self::Custom(_) => Weight::Plain,
            Self::Invert | Self::Premultiplied | Self::AddOne | Self::InverseModulate => {
                Weight::Color
            }
            Self::Multiply => Weight::White,
            Self::AddSourceColor => Weight::Squared,
            Self::InvertAlpha | Self::MultiplyAlpha => Weight::Alpha,
        }
    }
}

/// A point in a [`Canvas`]'s draw order where the caller records its own
/// native work (a 3D item model, a player preview, a panorama, a blur)
/// between 2D quads. See `Renderer2D::render_to_image_with`,
/// `RenderState2D::prepare_with` and
/// [`crate::reference::rasterize_with_passes`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CustomPass {
    /// The caller's tag for what to draw.
    pub key: u64,
    /// Quads drawn before this pass (`canvas.quads()[..at]`).
    pub at: usize,
    /// The clip in effect (logical canvas units, already within the
    /// canvas).
    pub clip: Rect,
    /// Object transform then camera: logical canvas position of a point
    /// in the caller's local space.
    pub transform: Transform2D,
}
#[derive(Debug, Clone, Copy)]
pub struct Sprite {
    pub texture: TextureId,
    pub destination: Rect,
    /// The part of the texture to draw, in texels (`None`: all of it).
    pub source: Option<Rect>,
    /// The part to draw in normalized coordinates (0 to 1 across the
    /// texture), instead of [`source`](Self::source): set one of the two.
    /// With [`Filter::NearestSampled`] and [`Filter::LinearSampled`] the
    /// corners get exactly these coordinates (`x` and `x + width`), with no
    /// rounding on the way through texels, so that exact texel edges fall as
    /// in the renderer the coordinates come from. Other filters turn it into
    /// texels.
    pub source_uv: Option<Rect>,
    pub tint: Color,
    pub filter: Option<Filter>,
}
impl Sprite {
    pub fn new(texture: TextureId, destination: Rect) -> Self {
        Self {
            texture,
            destination,
            source: None,
            source_uv: None,
            tint: Color::WHITE,
            filter: None,
        }
    }
}
/// Normalized sprite transforms: transpose first, then horizontal/vertical
/// flips. This also represents all eight orthogonal Tiled tile orientations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpriteTransform {
    pub transpose: bool,
    pub flip_x: bool,
    pub flip_y: bool,
}
/// Explicit ordered drawing. State is captured at each draw; no global scene graph.
#[derive(Debug, Clone)]
pub struct Canvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
    projection: Option<[f32; 2]>,
    pub clear: Color,
    pub(crate) quads: Vec<Quad>,
    pub(crate) passes: Vec<CustomPass>,
    blend: BlendMode,
    vertex_order: QuadVertexOrder,
    camera: Camera2D,
    transform: Transform2D,
    clip: Option<Rect>,
    /// The masks of the quads, which are few beside them.
    pub(crate) masks: Vec<QuadMask>,
    mask: Option<MaskId>,
    palette: Option<crate::PaletteBinding>,
    pixels: crate::PixelState,
}
impl Canvas {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(invalid("canvas dimensions must be 1..16384"));
        }
        Ok(Self {
            width,
            height,
            projection: None,
            clear: Color::BLACK,
            quads: Vec::new(),
            passes: Vec::new(),
            blend: BlendMode::Alpha,
            vertex_order: QuadVertexOrder::CLOCKWISE,
            camera: Camera2D::top_left(width, height),
            transform: Transform2D::IDENTITY,
            clip: None,
            masks: Vec::new(),
            mask: None,
            palette: None,
            pixels: crate::PixelState::default(),
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Draws in units of a possibly fractional extent instead of pixels: a
    /// UI at scale 3 in a 1280 pixel wide window sets 426.67 (`1280.0 /
    /// 3.0`) and lays itself out in those units. Positions, clips, the camera
    /// and [`CustomPass`]es are then in units from `[0, 0]` to `extent`;
    /// [`width`](Self::width) and [`height`](Self::height) stay the size in
    /// pixels. `None` (the default) is one unit per pixel.
    ///
    /// Units reach the GPU unscaled. Where the canvas covers its whole
    /// target, vertices are placed at `position * (2 / extent) - 1`, exactly
    /// like a sprite pipeline with an orthographic matrix of that extent.
    ///
    /// Set it before drawing; it is an error once something is drawn, or
    /// for an extent outside 0.001 to 1000000. The camera goes back to the
    /// top left.
    pub fn set_projection(&mut self, extent: Option<[f32; 2]>) -> Result<()> {
        if extent.is_some_and(|e| e.iter().any(|v| !(1e-3..=1e6).contains(v))) {
            return Err(invalid("projection extent must be 0.001..1000000"));
        }
        if !self.quads.is_empty() || !self.passes.is_empty() {
            return Err(invalid("set the projection before drawing"));
        }
        self.projection = extent;
        self.camera = Camera2D {
            center: self.extent().map(|v| v / 2.0),
            zoom: 1.0,
            rotation: 0.0,
        };
        Ok(())
    }
    pub fn projection(&self) -> Option<[f32; 2]> {
        self.projection
    }
    /// Width and height in canvas units: the projection's extent, or the
    /// size in pixels without one.
    pub fn extent(&self) -> [f32; 2] {
        self.projection
            .unwrap_or([self.width as f32, self.height as f32])
    }
    fn screen(&self) -> Rect {
        let [width, height] = self.extent();
        Rect::new(0.0, 0.0, width, height)
    }
    /// The object transform, then the camera.
    fn local_to_canvas(&self) -> Transform2D {
        let extent = self.extent();
        let camera = self.camera;
        // Half a fractional extent does not cancel exactly, so a projected
        // canvas passes positions through an unmoved camera untouched.
        if self.projection.is_some()
            && camera.zoom == 1.0
            && camera.rotation == 0.0
            && camera.center == extent.map(|v| v / 2.0)
        {
            return self.transform;
        }
        self.transform.then(camera.transform(extent))
    }
    /// Where whole pixels are in the caller's local space, unless that is
    /// turned.
    pub(crate) fn pixels(&self) -> Option<crate::picture_font::Grid> {
        let local = self.local_to_canvas();
        if local.x[1] != 0.0 || local.y[0] != 0.0 {
            return None;
        }
        let [width, height] = self.extent();
        let pixels = [self.width as f32 / width, self.height as f32 / height];
        let scale = [local.x[0] * pixels[0], local.y[1] * pixels[1]];
        let start = [
            local.translation[0] * pixels[0],
            local.translation[1] * pixels[1],
        ];
        (scale[0] != 0.0 && scale[1] != 0.0).then_some(crate::picture_font::Grid { scale, start })
    }
    pub fn quads(&self) -> &[Quad] {
        &self.quads
    }
    /// Custom passes in draw order.
    pub fn custom_passes(&self) -> &[CustomPass] {
        &self.passes
    }
    /// Blend mode for following draws. Captured per draw.
    pub fn set_blend(&mut self, blend: BlendMode) {
        self.blend = blend;
    }
    pub fn blend(&self) -> BlendMode {
        self.blend
    }
    /// Sets the order every quad of this canvas sends its vertices in (see
    /// [`QuadVertexOrder`]). It stays set across frames.
    pub fn set_quad_vertex_order(&mut self, order: QuadVertexOrder) {
        self.vertex_order = order;
    }
    pub fn quad_vertex_order(&self) -> QuadVertexOrder {
        self.vertex_order
    }
    /// Marks a point in the draw order where the caller records native
    /// work, tagged `key`: everything drawn before is under it, everything
    /// after on top. The current clip and transform are captured.
    pub fn custom_pass(&mut self, key: u64) {
        let screen = self.screen();
        let clip = self
            .clip
            .filter(|clip| clip.valid())
            .map_or(screen, |clip| clip.intersection(screen));
        self.passes.push(CustomPass {
            key,
            at: self.quads.len(),
            clip,
            transform: self.local_to_canvas(),
        });
    }
    /// A rectangle with a colour per corner `[top-left, top-right,
    /// bottom-left, bottom-right]`.
    pub fn gradient_rect(&mut self, rect: Rect, corners: [Color; 4]) {
        self.sprite_with_corners(
            Sprite {
                texture: TextureId::WHITE,
                destination: rect,
                source: None,
                source_uv: None,
                tint: Color::WHITE,
                filter: None,
            },
            corners,
        );
    }
    /// A vertical gradient from `top` to `bottom`.
    pub fn vertical_gradient(
        &mut self,
        rect: Rect,
        top: impl Into<Color>,
        bottom: impl Into<Color>,
    ) {
        let (top, bottom) = (top.into(), bottom.into());
        self.gradient_rect(rect, [top, top, bottom, bottom]);
    }
    /// A sprite whose tint is multiplied by a colour per corner.
    pub fn sprite_with_corners(&mut self, sprite: Sprite, corners: [Color; 4]) {
        self.sprite(sprite);
        if let Some(quad) = self.quads.last_mut() {
            quad.corners = Some(corners);
        }
    }
    pub fn set_camera(&mut self, camera: Camera2D) {
        self.camera = camera;
    }
    pub fn camera(&self) -> Camera2D {
        self.camera
    }
    pub fn set_transform(&mut self, transform: Transform2D) {
        self.transform = transform;
    }
    pub fn transform(&self) -> Transform2D {
        self.transform
    }
    /// Draws what follows through a picture: its alpha scales theirs, and
    /// nothing shows outside it. A round minimap, a shaped frame, a fading
    /// edge. The mask lies where the current transform and camera put it,
    /// and stays there. It is sampled smoothly, whatever the filter.
    /// Captured per draw; a quad has one mask, so setting another replaces
    /// it. [`BlendMode::Replace`] and [`BlendMode::Custom`] see only the
    /// changed alpha, and a [custom pass](Self::custom_pass) isn't masked.
    pub fn set_mask(&mut self, mask: Option<Mask>) {
        let to_canvas = self.local_to_canvas();
        self.mask = mask.map(|mask| {
            let d = mask.destination;
            let corner = |x: f32, y: f32| to_canvas.point([d.x + x, d.y + y]);
            let origin = corner(0.0, 0.0);
            let axis = |end: [f32; 2]| [end[0] - origin[0], end[1] - origin[1]];
            self.masks.push(QuadMask {
                texture: mask.texture,
                origin,
                x: axis(corner(d.width, 0.0)),
                y: axis(corner(0.0, d.height)),
                source: mask.source,
            });
            MaskId(self.masks.len() as u32 - 1)
        });
    }
    /// Every mask that was set, as placed on the canvas.
    pub fn masks(&self) -> &[QuadMask] {
        &self.masks
    }
    /// The mask in effect.
    pub fn mask(&self) -> Option<MaskId> {
        self.mask
    }
    /// Puts back a mask that [`mask`](Self::mask) of this canvas gave. One
    /// that this canvas never had is no mask.
    pub fn restore_mask(&mut self, mask: Option<MaskId>) {
        self.mask = mask.filter(|MaskId(i)| (*i as usize) < self.masks.len());
    }
    /// Clip is in logical screen coordinates, after camera/object transforms.
    /// `None` restores full-canvas clipping. Captured per draw.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }
    pub fn set_palette(&mut self, palette: Option<crate::PaletteBinding>) {
        self.palette = palette;
    }
    pub fn palette(&self) -> Option<crate::PaletteBinding> {
        self.palette
    }
    pub fn set_pixel_state(&mut self, pixels: crate::PixelState) {
        self.pixels = pixels;
    }
    pub fn pixel_state(&self) -> crate::PixelState {
        self.pixels
    }
    pub fn uses_pixel_masks(&self) -> bool {
        self.quads
            .iter()
            .any(|q| q.pixels.read_mask != 0 || q.pixels.write_mask != 0)
    }
    /// Append a recorded canvas in screen coordinates. Scale must be finite and
    /// nonnegative. Source clear color is not drawn; camera and current drawing
    /// state are unchanged. Pixel mask bits share the destination mask buffer.
    /// Image, palette and mask IDs are passed to `resolve`. Quads without a
    /// mask of their own take this canvas's.
    pub fn append_canvas(
        &mut self,
        source: &Canvas,
        origin: [f32; 2],
        scale: [f32; 2],
        clip: Option<Rect>,
        mut resolve: impl FnMut(TextureId) -> TextureId,
    ) -> Result<()> {
        if origin.iter().chain(&scale).any(|v| !v.is_finite())
            || scale.iter().any(|v| *v < 0.0)
            || clip.is_some_and(|r| !r.valid())
        {
            return Err(invalid("invalid composition transform or clip"));
        }
        if self.quads.len().saturating_add(source.quads.len()) > MAX_QUADS {
            return Err(invalid(format!("a canvas has at most {MAX_QUADS} quads")));
        }
        let bounds = self.screen();
        let bounds = clip.map_or(bounds, |c| c.intersection(bounds));
        let first_mask = self.masks.len() as u32;
        let mut appended = Vec::with_capacity(source.quads.len());
        for q in &source.quads {
            let mut q = q.clone();
            q.origin = [
                origin[0] + q.origin[0] * scale[0],
                origin[1] + q.origin[1] * scale[1],
            ];
            q.x = [q.x[0] * scale[0], q.x[1] * scale[1]];
            q.y = [q.y[0] * scale[0], q.y[1] * scale[1]];
            q.clip = Rect::new(
                origin[0] + q.clip.x * scale[0],
                origin[1] + q.clip.y * scale[1],
                q.clip.width * scale[0],
                q.clip.height * scale[1],
            );
            if q.origin
                .iter()
                .chain(&q.x)
                .chain(&q.y)
                .any(|v| !v.is_finite())
                || !q.clip.valid()
            {
                return Err(invalid("composition produces invalid geometry"));
            }
            q.clip = q.clip.intersection(bounds);
            q.texture = resolve(q.texture);
            q.mask = match q.mask {
                Some(MaskId(own)) => Some(MaskId(first_mask + own)),
                None => self.mask,
            };
            if let Some(ref mut palette) = q.palette {
                palette.texture = resolve(palette.texture);
            }
            appended.push(q);
        }
        let offset = self.quads.len();
        let place = Transform2D::scale(scale[0], scale[1])
            .then(Transform2D::translation(origin[0], origin[1]));
        for pass in &source.passes {
            let clip = Rect::new(
                origin[0] + pass.clip.x * scale[0],
                origin[1] + pass.clip.y * scale[1],
                pass.clip.width * scale[0],
                pass.clip.height * scale[1],
            )
            .intersection(bounds);
            self.passes.push(CustomPass {
                key: pass.key,
                at: offset + pass.at,
                clip,
                transform: pass.transform.then(place),
            });
        }
        self.quads.extend(appended);
        self.masks.extend(source.masks.iter().map(|m| QuadMask {
            texture: resolve(m.texture),
            origin: [
                origin[0] + m.origin[0] * scale[0],
                origin[1] + m.origin[1] * scale[1],
            ],
            x: [m.x[0] * scale[0], m.x[1] * scale[1]],
            y: [m.y[0] * scale[0], m.y[1] * scale[1]],
            source: m.source,
        }));
        Ok(())
    }

    /// Draw a centered, butt-ended line. Invalid or degenerate lines are ignored.
    pub fn line(&mut self, a: [f32; 2], b: [f32; 2], width: f32, color: impl Into<Color>) {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length = dx.hypot(dy);
        if !length.is_finite() || length <= 0.0 || !width.is_finite() || width <= 0.0 {
            return;
        }
        let previous = self.transform;
        self.transform = Transform2D::rotation(dy.atan2(dx))
            .then(Transform2D::translation(
                a[0] * 0.5 + b[0] * 0.5,
                a[1] * 0.5 + b[1] * 0.5,
            ))
            .then(previous);
        self.rect(Rect::new(-length * 0.5, -width * 0.5, length, width), color);
        self.transform = previous;
    }
    /// Draw connected butt-ended segments. Joins may overlap.
    pub fn polyline(&mut self, points: &[[f32; 2]], width: f32, color: impl Into<Color>) {
        let color = color.into();
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, color);
        }
    }
    /// Draw an inside rectangle outline; corners do not overlap.
    pub fn outline_rect(&mut self, rect: Rect, width: f32, color: impl Into<Color>) {
        if !rect.valid() || !width.is_finite() || width <= 0.0 {
            return;
        }
        let color = color.into();
        let w = width.min(rect.width * 0.5).min(rect.height * 0.5);
        self.rect(Rect::new(rect.x, rect.y, rect.width, w), color);
        self.rect(
            Rect::new(rect.x, rect.y + rect.height - w, rect.width, w),
            color,
        );
        self.rect(
            Rect::new(rect.x, rect.y + w, w, rect.height - 2.0 * w),
            color,
        );
        self.rect(
            Rect::new(
                rect.x + rect.width - w,
                rect.y + w,
                w,
                rect.height - 2.0 * w,
            ),
            color,
        );
    }
    /// Draw an approximated circle outline with an explicit segment count.
    pub fn circle_outline(
        &mut self,
        center: [f32; 2],
        radius: f32,
        segments: usize,
        width: f32,
        color: impl Into<Color>,
    ) {
        if center.iter().any(|v| !v.is_finite())
            || !radius.is_finite()
            || radius <= 0.0
            || !(3..=4096).contains(&segments)
        {
            return;
        }
        let color = color.into();
        let point = |i: usize| {
            let angle = i as f32 * std::f32::consts::TAU / segments as f32;
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        };
        for i in 0..segments {
            self.line(point(i), point((i + 1) % segments), width, color);
        }
    }
    /// Width of the built-in 5x7 font's visible cells, including spaces.
    pub fn bitmap_text_width(text: &str, scale: f32) -> f32 {
        let count = text.chars().count();
        if count == 0 {
            0.0
        } else {
            (count as f32 * 6.0 - 1.0) * scale
        }
    }
    pub fn rect(&mut self, rect: Rect, color: impl Into<Color>) {
        self.sprite(Sprite {
            texture: TextureId::WHITE,
            destination: rect,
            source: None,
            source_uv: None,
            tint: color.into(),
            filter: None,
        });
    }
    pub fn sprite(&mut self, sprite: Sprite) {
        self.sprite_transformed(sprite, SpriteTransform::default());
    }
    pub fn sprite_flipped(&mut self, sprite: Sprite, flip_x: bool, flip_y: bool) {
        self.sprite_transformed(
            sprite,
            SpriteTransform {
                flip_x,
                flip_y,
                transpose: false,
            },
        );
    }
    pub fn sprite_transformed(&mut self, sprite: Sprite, pose: SpriteTransform) {
        let t = self.local_to_canvas();
        let d = sprite.destination;
        let corner = |mut u: f32, mut v: f32| {
            if pose.transpose {
                std::mem::swap(&mut u, &mut v);
            }
            if pose.flip_x {
                u = 1.0 - u;
            }
            if pose.flip_y {
                v = 1.0 - v;
            }
            t.point([d.x + u * d.width, d.y + v * d.height])
        };
        let p = corner(0.0, 0.0);
        let x = corner(1.0, 0.0);
        let y = corner(0.0, 1.0);
        let screen = self.screen();
        let clip = self
            .clip
            .map(|clip| {
                if clip.valid() {
                    clip.intersection(screen)
                } else {
                    clip
                }
            })
            .unwrap_or(screen);
        self.quads.push(Quad {
            palette: self.palette,
            pixels: self.pixels,
            texture: sprite.texture,
            origin: p,
            x: [x[0] - p[0], x[1] - p[1]],
            y: [y[0] - p[0], y[1] - p[1]],
            source: sprite.source,
            source_uv: sprite.source_uv,
            color: sprite.tint,
            clip,
            filter: sprite.filter,
            corners: None,
            blend: self.blend,
            mask: self.mask,
        });
    }
    /// Draws with [`PictureFont::built_in`](crate::PictureFont::built_in), the
    /// 5x7 letters with a 6-pixel advance.
    pub fn text(&mut self, position: [f32; 2], text: &str, scale: f32, color: impl Into<Color>) {
        let look = crate::LetterLook::new(color);
        crate::PictureFont::built_in().draw(self, text, position, scale * 7.0, &look);
    }
    pub fn validate(&self, textures: &Textures) -> Result<()> {
        if self.quads.len() > MAX_QUADS {
            return Err(invalid(format!("a canvas has at most {MAX_QUADS} quads")));
        }
        if self.masks.len() > usize::from(u16::MAX) {
            return Err(invalid("a canvas supports at most 65535 masks"));
        }
        for mask in &self.masks {
            let image = textures
                .dimensions(mask.texture)
                .ok_or_else(|| invalid("a mask references a removed or unknown texture"))?;
            if !mask.finite() || !source_fits(mask.source, image) {
                return Err(invalid(
                    "non-finite mask, or its region is outside its texture",
                ));
            }
        }
        for q in &self.quads {
            if let Some(p) = q.palette
                && (textures.dimensions(p.texture) != Some((256, 1))
                    || textures.is_coverage(p.texture))
            {
                return Err(invalid("palette must reference a live 256x1 RGBA texture"));
            }
            if q.pixels.exclude_index.is_some() && q.palette.is_none() {
                return Err(invalid("index coverage requires an indexed draw"));
            }
            if q.origin
                .iter()
                .chain(&q.x)
                .chain(&q.y)
                .any(|v| !v.is_finite())
                || !q.clip.valid()
            {
                return Err(invalid(
                    "non-finite geometry/camera or invalid clip rectangle",
                ));
            }
            let image = textures
                .dimensions(q.texture)
                .ok_or_else(|| invalid("draw references a removed or unknown texture"))?;
            if !source_fits(q.source, image) {
                return Err(invalid("sprite region is outside its texture"));
            }
            if let Some(r) = q.source_uv {
                if q.source.is_some() {
                    return Err(invalid("set a sprite's source or source_uv, not both"));
                }
                // An end computed as `x + (end - x)` may land just past 1.
                let most = 1.0 + 4.0 * f32::EPSILON;
                if !r.valid()
                    || r.x < 0.0
                    || r.y < 0.0
                    || r.x + r.width > most
                    || r.y + r.height > most
                {
                    return Err(invalid("sprite source_uv must be within 0 to 1"));
                }
            }
        }
        Ok(())
    }
}
