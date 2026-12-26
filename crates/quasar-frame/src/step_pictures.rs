//! Pictures of what each step of a frame drew.
use crate::{Gpu, GraphicsResult, Image, bind_entries, error, texture_2d, validation_scope};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use vulkanic_gal::*;

/// One texture that a step drew into, as it was at the step's end.
#[derive(Clone, Debug)]
pub struct StepPicture {
    /// Which step of the frame it was, from 0.
    pub step: u32,
    pub name: String,
    /// `c0` for the step's first color, `c1`, ..., or `depth`, `depth1`, ...
    pub part: String,
    /// Colors are clamped to 0 to 1 and opaque. Depth is stretched, from black
    /// for the smallest value to white for the largest. An error says why the
    /// texture can't be read.
    pub image: GraphicsResult<Image>,
}

impl StepPicture {
    /// Such as `012-sky-c0`: files with these names are in the frame's order.
    pub fn file_name(&self) -> String {
        let words = self.name.split(|c: char| !c.is_alphanumeric());
        let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
        format!("{:03}-{}-{}", self.step, words.join("-"), self.part)
    }
}

type Pictures = OnceLock<Vec<StepPicture>>;

/// What [`Gpu::picture_steps`] asked for. Dropping it takes the request back.
#[derive(Clone, Debug)]
pub struct StepPictures(Arc<Pictures>);

impl StepPictures {
    /// The pictures in the frame's order, or `None` while the frame wasn't
    /// drawn or the GPU isn't done. They arrive when the device is polled, as
    /// it is in every frame and by [`Gpu::wait`].
    pub fn get(&self) -> Option<&[StepPicture]> {
        self.0.get().map(Vec::as_slice)
    }
}

/// Waits for a frame that has the wanted steps.
pub(crate) struct Request {
    only: String,
    result: Weak<Pictures>,
}

pub(crate) type Requested = Arc<Mutex<Option<Request>>>;

impl Gpu {
    /// Asks for a picture of everything that each step of the next frame draws
    /// into, to find the step that draws it wrong. `only` picks the steps
    /// whose name contains it; `""` stands for all.
    ///
    /// The steps are those of [`GpuSteps`](crate::GpuSteps). A frame without
    /// such a step leaves the request to the next one. Like
    /// [`set_gpu_timestamps`](Self::set_gpu_timestamps), this counts for all
    /// clones. A second request replaces one that still waits.
    ///
    /// The frame needs memory for all of its pictures, 8 MB for each at
    /// 1920 x 1080. While nothing is asked for, frames are as fast as ever.
    ///
    /// ```no_run
    /// # use quasar_frame::{Gpu, GraphicsResult};
    /// # fn draw_a_frame(_: &Gpu) {}
    /// # fn f(gpu: &Gpu) -> GraphicsResult<()> {
    /// let pictures = gpu.picture_steps("");
    /// draw_a_frame(gpu);
    /// gpu.wait()?; // or some frames later
    /// for picture in pictures.get().into_iter().flatten() {
    ///     match &picture.image {
    ///         Ok(image) => println!("{}: {} wide", picture.file_name(), image.width),
    ///         Err(e) => println!("{}: {e}", picture.file_name()),
    ///     }
    /// }
    /// # Ok(()) }
    /// ```
    pub fn picture_steps(&self, only: impl Into<String>) -> StepPictures {
        let result = Arc::default();
        *self.pictures.lock().expect("no panic") = Some(Request {
            only: only.into(),
            result: Arc::downgrade(&result),
        });
        StepPictures(result)
    }
}

/// How a texture is read.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Color { srgb: bool },
    Uint,
    Sint,
    Depth,
}

impl Kind {
    fn of(texture: &Texture) -> GraphicsResult<Self> {
        let format = texture.format();
        if !texture.usage().contains(TextureUsages::TEXTURE_BINDING) {
            return Err(error("the texture has no TEXTURE_BINDING"));
        }
        if texture.sample_count() != 1 {
            return Err(error("the texture has more than one sample per pixel"));
        }
        if texture.dimension() != TextureDimension::D2 {
            return Err(error("the texture is a volume"));
        }
        if format.has_depth_aspect() {
            return Ok(Self::Depth);
        }
        match format.sample_type(None, None) {
            Some(TextureSampleType::Float { .. }) => Ok(Self::Color {
                srgb: format.is_srgb(),
            }),
            Some(TextureSampleType::Uint) => Ok(Self::Uint),
            Some(TextureSampleType::Sint) => Ok(Self::Sint),
            _ => Err(error(format!("{format:?} can't be shown"))),
        }
    }

    /// What it is drawn into to be read back.
    fn format(self) -> TextureFormat {
        match self {
            Self::Depth => TextureFormat::R32Float,
            _ => TextureFormat::Rgba8Unorm,
        }
    }

    fn sample_type(self) -> TextureSampleType {
        match self {
            Self::Color { .. } => TextureSampleType::Float { filterable: false },
            Self::Uint => TextureSampleType::Uint,
            Self::Sint => TextureSampleType::Sint,
            Self::Depth => TextureSampleType::Depth,
        }
    }

    fn shader(self) -> String {
        let (texture, shown) = match self {
            Self::Color { srgb: false } => ("texture_2d<f32>", "vec4(texel.rgb, 1.0)"),
            Self::Color { srgb: true } => ("texture_2d<f32>", "vec4(encoded(texel.rgb), 1.0)"),
            // Small numbers differ from their neighbours only a little.
            Self::Uint => (
                "texture_2d<u32>",
                "vec4(vec3<f32>(texel.rgb % 256u) / 255.0, 1.0)",
            ),
            Self::Sint => (
                "texture_2d<i32>",
                "vec4(vec3<f32>(abs(texel.rgb) % 256) / 255.0, 1.0)",
            ),
            Self::Depth => ("texture_depth_2d", "vec4(texel)"),
        };
        format!(
            "@group(0) @binding(0) var source: {texture};
             struct At {{ @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }}
             @vertex fn vs(@builtin(vertex_index) i: u32) -> At {{
                 let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
                 return At(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
             }}
             fn encoded(c: vec3<f32>) -> vec3<f32> {{
                 let high = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
                 return select(high, c * 12.92, c <= vec3(0.0031308));
             }}
             @fragment fn fs(at: At) -> @location(0) vec4<f32> {{
                 // The view may be of a smaller level than the picture.
                 let size = vec2<f32>(textureDimensions(source));
                 let texel = textureLoad(source, vec2<u32>(at.uv * size), 0);
                 return {shown};
             }}"
        )
    }
}

/// Draws any texture into one that can be read back.
struct Reader {
    layout: BindGroupLayout,
    pipeline: RenderPipeline,
}

impl Reader {
    fn new(gpu: &Gpu, kind: Kind) -> Self {
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("step pictures"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: kind.sample_type(),
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("step pictures"),
            source: ShaderSource::Wgsl(kind.shader().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("step pictures"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("step pictures"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(kind.format().into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { layout, pipeline }
    }
}

/// A picture on its way back.
struct Read {
    buffer: Buffer,
    size: (u32, u32),
    kind: Kind,
}

/// The views a step draws to.
#[derive(Clone, Default)]
struct Drawn {
    colors: Vec<TextureView>,
    /// More than one for a step with several passes, such as shadows.
    depths: Vec<TextureView>,
}

impl Drawn {
    fn parts(self) -> impl Iterator<Item = (String, TextureView)> {
        let colors = self.colors.into_iter().enumerate();
        let colors = colors.map(|(i, view)| (format!("c{i}"), view));
        let depths = self.depths.into_iter().enumerate();
        colors.chain(depths.map(|(i, view)| match i {
            0 => ("depth".into(), view),
            _ => (format!("depth{i}"), view),
        }))
    }
}

/// Takes the pictures of one frame.
pub(crate) struct Taking {
    gpu: Gpu,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// Until there are pictures for it.
    request: Option<Request>,
    /// What the step told so far.
    drawn: Drawn,
    /// What a step that told nothing draws to.
    target: Drawn,
    readers: HashMap<Kind, Reader>,
    /// To draw into before reading back, by size and format.
    between: HashMap<((u32, u32), TextureFormat), Texture>,
    taken: Vec<(StepPicture, Option<Read>)>,
}

impl Taking {
    /// Takes over the request, if there is one that someone waits for.
    pub fn begin(gpu: &Gpu) -> Option<Self> {
        let request = gpu.pictures.lock().expect("no panic").take();
        let request = request.filter(|request| request.result.strong_count() > 0)?;
        Some(Self {
            gpu: gpu.clone(),
            state: RefCell::new(State {
                request: Some(request),
                ..State::default()
            }),
        })
    }

    /// See [`GpuSteps::draws_to`](crate::GpuSteps::draws_to).
    pub fn draws_to(&self, colors: &[&TextureView], depth: Option<&TextureView>) {
        let Drawn {
            colors: c,
            depths: d,
        } = &mut self.state.borrow_mut().drawn;
        let all = colors.iter().map(|&view| (view, true));
        for (view, is_color) in all.chain(depth.map(|view| (view, false))) {
            let known = if is_color { &mut *c } else { &mut *d };
            if !known.contains(view) {
                known.push(view.clone());
            }
        }
    }

    /// See [`GpuSteps::set_target`](crate::GpuSteps::set_target).
    pub fn set_target(&self, target: Option<&crate::RenderTarget>) {
        let state = &mut *self.state.borrow_mut();
        state.target = match target {
            Some(target) => Drawn {
                colors: vec![target.color.clone()],
                depths: target.depth.iter().cloned().collect(),
            },
            None => {
                state.drawn = Drawn::default();
                Drawn::default()
            }
        };
    }

    /// A step ends here.
    pub fn take(&self, encoder: &mut CommandEncoder, step: u32, name: &str) {
        let state = &mut *self.state.borrow_mut();
        let mut drawn = std::mem::take(&mut state.drawn);
        if drawn.colors.is_empty() && drawn.depths.is_empty() {
            drawn = state.target.clone();
        }
        let wanted = |request: &Request| name.contains(&request.only);
        if !state.request.as_ref().is_some_and(wanted) {
            return;
        }
        for (part, view) in drawn.parts() {
            let read = state.read(&self.gpu, encoder, &view);
            let picture = StepPicture {
                step,
                name: name.to_owned(),
                part,
                image: match &read {
                    Ok(_) => Err(error("the graphics card didn't return it")),
                    Err(e) => Err(e.clone()),
                },
            };
            state.taken.push((picture, read.ok()));
        }
    }

    /// The pictures arrive once `encoder`'s commands ran.
    pub fn finish(&self, encoder: &mut CommandEncoder) {
        let state = &mut *self.state.borrow_mut();
        let taken = std::mem::take(&mut state.taken);
        // Without a picture the request goes back.
        if taken.is_empty() {
            return;
        }
        let Some(result) = state.request.take().and_then(|r| r.result.upgrade()) else {
            return;
        };
        let (pictures, reads): (Vec<_>, Vec<_>) = taken.into_iter().unzip();
        let left = reads.iter().flatten().count();
        if left == 0 {
            let _ = result.set(pictures);
            return;
        }
        let state = Arc::new(Mutex::new((pictures, left)));
        for (i, read) in reads.into_iter().enumerate() {
            let Some(read) = read else { continue };
            let (state, result) = (state.clone(), result.clone());
            let buffer = read.buffer.clone();
            encoder.map_buffer_on_submit(&buffer, MapMode::Read, .., move |mapped| {
                let image = mapped.map_err(error).and_then(|()| read.image());
                let (pictures, left) = &mut *state.lock().expect("no panic");
                pictures[i].image = image;
                *left -= 1;
                if *left == 0 {
                    let _ = result.set(std::mem::take(pictures));
                }
            });
        }
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        if let Some(request) = self.state.get_mut().request.take() {
            // A new one is what the program wants now.
            let mut waiting = self.gpu.pictures.lock().expect("no panic");
            waiting.get_or_insert(request);
        }
    }
}

impl State {
    fn read(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        view: &TextureView,
    ) -> GraphicsResult<Read> {
        let texture = view.texture();
        let kind = Kind::of(texture)?;
        // Only one aspect can be read, and a view doesn't tell its layer.
        let depth = if texture.format().is_combined_depth_stencil_format() {
            if texture.depth_or_array_layers() > 1 {
                return Err(error("a depth with a stencil in one of several layers"));
            }
            Some(texture.create_view(&TextureViewDescriptor {
                aspect: TextureAspect::DepthOnly,
                mip_level_count: Some(1),
                ..Default::default()
            }))
        } else {
            None
        };
        let size = (texture.width(), texture.height());
        // Not every view can be bound, and that must not fail the frame.
        validation_scope(gpu, || {
            let reader = self
                .readers
                .entry(kind)
                .or_insert_with(|| Reader::new(gpu, kind));
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("step pictures"),
                layout: &reader.layout,
                entries: &bind_entries([(
                    0,
                    BindingResource::TextureView(depth.as_ref().unwrap_or(view)),
                )]),
            });
            (group, reader.pipeline.clone())
        })
        .and_then(|(group, pipeline)| {
            let between = match self.between.entry((size, kind.format())) {
                std::collections::hash_map::Entry::Occupied(made) => made.into_mut(),
                std::collections::hash_map::Entry::Vacant(new) => new.insert(texture_2d(
                    &gpu.device,
                    "step pictures",
                    size.0,
                    size.1,
                    kind.format(),
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                )?),
            };
            let target = between.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("step pictures"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            let row = row(size.0);
            let buffer = validation_scope(gpu, || {
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some("step pictures"),
                    size: u64::from(row) * u64::from(size.1),
                    usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                })
            })?;
            encoder.copy_texture_to_buffer(
                between.as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                between.size(),
            );
            Ok(Read { buffer, size, kind })
        })
    }
}

/// Bytes from one row to the next, for texels of 4 bytes.
fn row(width: u32) -> u32 {
    (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT)
}

impl Read {
    /// From the mapped buffer.
    fn image(&self) -> GraphicsResult<Image> {
        let (width, height) = self.size;
        let mapped = self.buffer.get_mapped_range(..).map_err(error)?;
        let rows = mapped.chunks(row(width) as usize);
        let mut bytes: Vec<u8> = Vec::with_capacity((width * height * 4) as usize);
        for row in rows {
            bytes.extend(&row[..width as usize * 4]);
        }
        drop(mapped);
        self.buffer.unmap();
        if self.kind == Kind::Depth {
            stretch(&mut bytes);
        }
        Image::new(width, height, bytes)
    }
}

/// Turns `f32` values into greys from black to white.
fn stretch(texels: &mut [u8]) {
    let texels = texels.as_chunks_mut::<4>().0;
    let (low, high) = texels
        .iter()
        .map(|texel| f32::from_le_bytes(*texel))
        .fold((f32::MAX, f32::MIN), |(low, high), v| {
            (low.min(v), high.max(v))
        });
    // One value everywhere is shown as it is.
    let (low, range) = if high > low {
        (low, high - low)
    } else {
        (0.0, 1.0)
    };
    for texel in texels {
        let grey = (f32::from_le_bytes(*texel) - low) / range;
        let grey = (grey * 255.0).round() as u8;
        *texel = [grey, grey, grey, 255];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_goes_from_black_to_white() {
        let grey = |values: &[f32]| {
            let mut bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            stretch(&mut bytes);
            let texels = bytes.as_chunks::<4>().0;
            assert!(texels.iter().all(|t| t[0] == t[2] && t[3] == 255));
            texels.iter().map(|t| t[0]).collect::<Vec<_>>()
        };
        assert_eq!(grey(&[0.98, 1.0, 0.99]), [0, 255, 128]);
        assert_eq!(grey(&[1.0, 1.0]), [255, 255]);
        assert_eq!(grey(&[]), []);
    }

    #[test]
    fn shaders_compile() {
        use vulkanic_gal::naga as ir;
        let mut validator = ir::valid::Validator::new(
            ir::valid::ValidationFlags::all(),
            ir::valid::Capabilities::all(),
        );
        let colors = [false, true].map(|srgb| Kind::Color { srgb });
        for kind in colors
            .into_iter()
            .chain([Kind::Uint, Kind::Sint, Kind::Depth])
        {
            let module = ir::front::wgsl::parse_str(&kind.shader()).unwrap();
            validator.validate(&module).unwrap();
        }
    }
}
