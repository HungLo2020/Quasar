//! Draws the squares of a `quasar-terrain` landscape (feature `terrain`).
use crate::lit_group::LitGroup;
use crate::picture_array::{Pixels, picture_array};
use crate::{FULL_LIGHTING_WGSL, Fog, Lighting, LitCamera3D, ShadowBinding, checked};
use quasar_frame::{
    DepthArea, Gpu, GraphicsResult, RenderTarget, TextureRegion, bind_entries, texture_2d,
    write_texels,
};
use quasar_math::{Frustum, Mat4, Vec3};
use quasar_terrain::{Drawn, Grounds, MAX_GROUNDS, TILE, Tile};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

const POINTS: u32 = TILE as u32 + 1;
/// Room for each square in the atlas.
const SLOT: u32 = POINTS + 1;
/// Slots along a side of the first atlas, and of the largest.
const SLOTS: [u32; 2] = [24, 96];

/// A terrain as it is this frame.
#[derive(Clone, Copy, Debug)]
pub struct TerrainScene<'a> {
    pub drawn: &'a [Drawn],
    /// Where its middle is.
    pub place: Vec3,
    /// The width of its finest cells.
    pub spacing: f32,
    /// How much of each ground shows.
    pub amounts: [f32; MAX_GROUNDS],
    /// How high the eye is above the ground below it.
    pub above: f32,
}

/// Counts from one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerrainStats {
    /// Squares in view.
    pub squares: usize,
    pub triangles: usize,
    /// Bytes of squares that were new.
    pub uploaded: usize,
    /// Squares, in view or not, that are missing because there are too many.
    pub missing: usize,
}

struct Atlas {
    side: u32,
    textures: [Texture; 4],
    views: [TextureView; 4],
    /// By the address of the tile, which is kept so that it stays its own.
    slots: HashMap<usize, (u32, Arc<Tile>, u64)>,
    free: Vec<u32>,
}

impl Atlas {
    fn new(gpu: &Gpu, side: u32) -> GraphicsResult<Self> {
        let make = |label, format| {
            texture_2d(
                &gpu.device,
                label,
                side * SLOT,
                side * SLOT,
                format,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            )
        };
        let textures = [
            make("terrain heights", TextureFormat::R32Float)?,
            make("terrain facing", TextureFormat::Rgba8Unorm)?,
            make("terrain grounds", TextureFormat::Rgba8Unorm)?,
            make("terrain grounds", TextureFormat::Rgba8Unorm)?,
        ];
        Ok(Self {
            side,
            views: [0, 1, 2, 3].map(|i| textures[i].create_view(&Default::default())),
            textures,
            slots: HashMap::new(),
            free: (0..side * side).rev().collect(),
        })
    }

    fn corner(&self, slot: u32) -> [u32; 2] {
        [slot % self.side * SLOT, slot / self.side * SLOT]
    }

    /// Where `tile` is, putting it there if need be; `None` when it is full.
    fn place(
        &mut self,
        gpu: &Gpu,
        tile: &Arc<Tile>,
        frame: u64,
    ) -> GraphicsResult<Option<([u32; 2], usize)>> {
        let key = Arc::as_ptr(tile) as usize;
        if let Some((slot, _, used)) = self.slots.get_mut(&key) {
            *used = frame;
            let slot = *slot;
            return Ok(Some((self.corner(slot), 0)));
        }
        if self.free.is_empty() {
            self.slots.retain(|_, (slot, _, used)| {
                let stays = *used + 2 > frame;
                if !stays {
                    self.free.push(*slot);
                }
                stays
            });
        }
        let Some(slot) = self.free.pop() else {
            return Ok(None);
        };
        self.slots.insert(key, (slot, tile.clone(), frame));
        let corner = self.corner(slot);
        let heights: Vec<u8> = tile.heights.iter().flat_map(|h| h.to_ne_bytes()).collect();
        let parts = [
            &heights[..],
            tile.facing.as_flattened(),
            tile.layers[0].as_flattened(),
            tile.layers[1].as_flattened(),
        ];
        let region = TextureRegion::part(corner.into(), (POINTS, POINTS));
        for (texture, bytes) in self.textures.iter().zip(parts) {
            write_texels(gpu, texture, &region, bytes)?;
        }
        Ok(Some((corner, 4 * heights.len())))
    }
}

struct Square {
    bytes: [u8; 64],
    min: Vec3,
    max: Vec3,
    /// How far away it begins to turn into its parent, and has.
    between: Option<[f32; 2]>,
}

impl Square {
    /// Whether its shape changes with every step of the camera: between two
    /// distances, a square turns into the coarser one.
    fn turns(&self, eye: Vec3, above: f32, place: Vec3) -> bool {
        let Some([from, to]) = self.between else {
            return false;
        };
        let (min, max) = (self.min - place, self.max - place);
        let away = |x: f32, z: f32| Vec3::new(x - eye.x, above, z - eye.z).length();
        let near = away(eye.x.clamp(min.x, max.x), eye.z.clamp(min.z, max.z));
        let far = |eye: f32, a: f32, b: f32| if eye * 2.0 < a + b { b } else { a };
        let far = away(far(eye.x, min.x, max.x), far(eye.z, min.z, max.z));
        near < to && far > from
    }
}

/// Draws one terrain.
pub struct TerrainRenderer {
    lights: LitGroup,
    layout: BindGroupLayout,
    module: ShaderModule,
    solid: Option<(TextureFormat, RenderPipeline)>,
    /// For shadows, and for what is seen from above.
    depth: [Option<RenderPipeline>; 2],
    indices: Buffer,
    index_count: u32,
    between: Sampler,
    repeating: Sampler,
    atlas: Atlas,
    pictures: TextureView,
    grounds: Vec<f32>,
    count: usize,
    squares: Vec<Square>,
    frame: u64,
    uploaded: usize,
    missing: usize,
    place: Vec3,
    above: f32,
    amounts: [f32; MAX_GROUNDS],
}

/// Two triangles for each cell, split like the land, and the skirt.
fn indices() -> Vec<u32> {
    let n = TILE as u32;
    let mut out = Vec::new();
    for z in 0..n {
        for x in 0..n {
            let a = z * POINTS + x;
            let (b, c, d) = (a + 1, a + POINTS, a + POINTS + 1);
            out.extend([a, d, b, a, c, d]);
        }
    }
    let edge = |side: u32, along: u32| match side {
        0 => along,
        1 => along * POINTS + n,
        2 => n * POINTS + n - along,
        _ => (n - along) * POINTS,
    };
    for side in 0..4 {
        for along in 0..n {
            let below = POINTS * POINTS + side * POINTS + along;
            let (a, b) = (edge(side, along), edge(side, along + 1));
            out.extend([a, b, below, b, below + 1, below]);
        }
    }
    out
}

impl TerrainRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let both = ShaderStages::VERTEX_FRAGMENT;
        let texture = |binding, filterable, view_dimension| BindGroupLayoutEntry {
            binding,
            visibility: both,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Filtering),
            count: None,
        };
        let buffer = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: both,
            ty: BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let flat = TextureViewDimension::D2;
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                buffer(0, BufferBindingType::Uniform),
                buffer(1, BufferBindingType::Storage { read_only: true }),
                texture(2, false, flat),
                texture(3, true, flat),
                texture(4, true, flat),
                texture(5, true, flat),
                sampler(6),
                texture(7, true, TextureViewDimension::D2Array),
                sampler(8),
            ],
        });
        let list = indices();
        let bytes: Vec<u8> = list.iter().flat_map(|i| i.to_ne_bytes()).collect();
        let source = format!(
            "{FULL_LIGHTING_WGSL}\n{}{}",
            include_str!("patchy.wgsl"),
            include_str!("terrain.wgsl")
        );
        Ok(Self {
            lights: LitGroup::new(gpu)?,
            layout,
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("terrain"),
                source: ShaderSource::Wgsl(source.into()),
            }),
            solid: None,
            depth: [None, None],
            indices: d.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("terrain square"),
                contents: &bytes,
                usage: BufferUsages::INDEX,
            }),
            index_count: list.len() as u32,
            between: d.create_sampler(&SamplerDescriptor {
                label: Some("terrain points"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            repeating: d.create_sampler(&SamplerDescriptor {
                label: Some("terrain pictures"),
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            atlas: Atlas::new(gpu, SLOTS[0])?,
            pictures: picture_array(gpu, &[WHITE], true)?,
            grounds: vec![0.0; MAX_GROUNDS * 8],
            count: 0,
            squares: Vec::new(),
            frame: 0,
            uploaded: 0,
            missing: 0,
            place: Vec3::ZERO,
            above: 0.0,
            amounts: [1.0; MAX_GROUNDS],
        })
    }

    /// The kinds of ground, with a picture for each that has one.
    pub fn set_grounds(
        &mut self,
        gpu: &Gpu,
        grounds: &Grounds,
        pictures: &[Option<Pixels<'_>>],
    ) -> GraphicsResult<()> {
        let there: Vec<Pixels<'_>> = pictures.iter().flatten().copied().collect();
        self.pictures = picture_array(gpu, if there.is_empty() { &[WHITE] } else { &there }, true)?;
        let mut layer = 0.0;
        self.grounds.clear();
        for (i, g) in grounds.grounds.iter().enumerate().take(MAX_GROUNDS) {
            let has = pictures.get(i).is_some_and(Option::is_some);
            self.grounds.extend(g.color);
            self.grounds.push(if has { layer } else { -1.0 });
            layer += f32::from(u8::from(has));
            self.grounds.extend([g.size, g.shine, g.bumps, 0.0]);
        }
        self.count = grounds.grounds.len().min(MAX_GROUNDS);
        self.grounds.resize(MAX_GROUNDS * 8, 0.0);
        Ok(())
    }

    /// Takes in what is seen this frame. Everything after it in the frame
    /// draws that.
    pub fn update(&mut self, gpu: &Gpu, scene: &TerrainScene<'_>) -> GraphicsResult<()> {
        self.frame += 1;
        self.uploaded = 0;
        (self.place, self.above) = (scene.place, scene.above);
        self.amounts = scene.amounts;
        while !self.fill(gpu, scene)? {
            let side = self.atlas.side * 2;
            if side > SLOTS[1] {
                break;
            }
            self.atlas = Atlas::new(gpu, side)?;
        }
        self.missing = scene.drawn.len() - self.squares.len();
        Ok(())
    }

    /// Whether there was room for everything.
    fn fill(&mut self, gpu: &Gpu, scene: &TerrainScene<'_>) -> GraphicsResult<bool> {
        self.squares.clear();
        for drawn in scene.drawn {
            let tile = &drawn.tile;
            let Some((own, new)) = self.atlas.place(gpu, tile, self.frame)? else {
                return Ok(false);
            };
            self.uploaded += new;
            let mut parent = None;
            if let Some(p) = &drawn.parent {
                let Some((slot, new)) = self.atlas.place(gpu, p, self.frame)? else {
                    return Ok(false);
                };
                self.uploaded += new;
                parent = Some(slot);
            }
            let node = tile.node;
            let cell = node.step() as f32 * scene.spacing;
            let from = node.area().from;
            let corner = [from.0, from.1].map(|v| v as f32 * scene.spacing);
            let [low, high] = tile.range;
            let skirt = (cell * 2.0).max((high - low) * 0.1);
            let half = TILE as u32 / 2;
            let inside = [node.x, node.z].map(|v| (v & 1) as u32 * half);
            let there = f32::from(u8::from(parent.is_some()));
            let turned = parent.unwrap_or(own);
            let words = [
                corner[0].to_bits(),
                corner[1].to_bits(),
                cell.to_bits(),
                skirt.to_bits(),
                drawn.turns[0].to_bits(),
                drawn.turns[1].to_bits(),
                drawn.late.to_bits(),
                there.to_bits(),
                own[0],
                own[1],
                turned[0],
                turned[1],
                (inside[0] as f32).to_bits(),
                (inside[1] as f32).to_bits(),
                0,
                0,
            ];
            let mut bytes = [0; 64];
            for (to, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
                to.copy_from_slice(&word.to_ne_bytes());
            }
            // The parent may reach a little further up and down.
            let [plow, phigh] = drawn.parent.as_ref().map_or(tile.range, |p| p.range);
            let wide = TILE as f32 * cell;
            let min = Vec3::new(corner[0], low.min(plow) - skirt, corner[1]);
            self.squares.push(Square {
                bytes,
                min: min + scene.place,
                max: Vec3::new(corner[0] + wide, high.max(phigh), corner[1] + wide) + scene.place,
                between: parent.map(|_| drawn.turns),
            });
        }
        Ok(true)
    }

    fn group(&self, gpu: &Gpu, view: Mat4, eye: Vec3) -> Option<(BindGroup, u32)> {
        let mut bytes: Vec<u8> = Vec::new();
        let seen = Frustum::new(view);
        for square in &self.squares {
            if seen.sees_box(square.min, square.max) {
                bytes.extend(square.bytes);
            }
        }
        let count = (bytes.len() / 64) as u32;
        if count == 0 {
            return None;
        }
        let local = eye - self.place;
        let mut frame: Vec<f32> = view.to_cols_array().to_vec();
        frame.extend(self.place.extend(self.above).to_array());
        frame.extend(local.extend(0.0).to_array());
        frame.extend([self.count as f32, 0.0, 0.0, 0.0]);
        frame.extend(self.amounts);
        frame.extend(&self.grounds);
        let frame: Vec<u8> = frame.into_iter().flat_map(f32::to_ne_bytes).collect();
        let buffer = |label, contents: &[u8], usage| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let frame = buffer("terrain frame", &frame, BufferUsages::UNIFORM);
        let squares = buffer("terrain squares", &bytes, BufferUsages::STORAGE);
        let view = BindingResource::TextureView;
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("terrain"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, frame.as_entire_binding()),
                (1, squares.as_entire_binding()),
                (2, view(&self.atlas.views[0])),
                (3, view(&self.atlas.views[1])),
                (4, view(&self.atlas.views[2])),
                (5, view(&self.atlas.views[3])),
                (6, BindingResource::Sampler(&self.between)),
                (7, view(&self.pictures)),
                (8, BindingResource::Sampler(&self.repeating)),
            ]),
        });
        Some((group, count))
    }

    fn pipeline(&self, gpu: &Gpu, format: Option<TextureFormat>, front: bool) -> RenderPipeline {
        let d = &gpu.device;
        let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("terrain"),
            bind_group_layouts: &[Some(self.lights.layout()), Some(&self.layout)],
            immediate_size: 0,
        });
        let targets = [format.map(|format| ColorTargetState {
            format,
            blend: None,
            write_mask: ColorWrites::ALL,
        })];
        gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("terrain"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &self.module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                // The far sides of hills cast the shadows, so that no slope
                // in the light darkens itself.
                cull_mode: Some(if front { Face::Back } else { Face::Front }),
                ..PrimitiveState::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &self.module,
                entry_point: Some(if format.is_some() { "fs" } else { "fs_depth" }),
                compilation_options: Default::default(),
                targets: if format.is_some() { &targets } else { &[] },
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Draws it into `target`, over what is there.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        shadows: Option<&ShadowBinding>,
        fog: Option<Fog>,
    ) -> GraphicsResult<Option<(CommandBuffer, TerrainStats)>> {
        let view = camera.view_projection;
        let Some((group, count)) = self.group(gpu, view, camera.position.into()) else {
            return Ok(None);
        };
        let lights = self.lights.bind(gpu, camera, lighting, shadows, fog)?;
        if self.solid.as_ref().is_none_or(|(f, _)| *f != target.format) {
            self.solid = Some((target.format, self.pipeline(gpu, Some(target.format), true)));
        }
        let (_, pipeline) = self.solid.as_ref().expect("made above");
        let color = RenderPassColorAttachment {
            view: &target.color,
            resolve_target: None,
            depth_slice: None,
            ops: Operations {
                load: LoadOp::Load,
                store: StoreOp::Store,
            },
        };
        let commands = self.pass(
            gpu,
            &[Some(color)],
            target.depth.as_ref().map(DepthArea::from).as_ref(),
            pipeline,
            [&lights, &group],
            count,
        );
        let stats = TerrainStats {
            squares: count as usize,
            triangles: count as usize * self.index_count as usize / 3,
            uploaded: self.uploaded,
            missing: self.missing,
        };
        Ok(Some((commands, stats)))
    }

    /// Stands for all that [`draw_depth`](Self::draw_depth) draws with this
    /// `view_projection` and `eye`: as long as it is the same, that looks the
    /// same. 0 if there is nothing.
    pub fn depth_stamp(&self, view_projection: Mat4, eye: Vec3) -> u64 {
        let seen = Frustum::new(view_projection);
        let mut stamp = DefaultHasher::new();
        let mut any = false;
        for square in &self.squares {
            if !seen.sees_box(square.min, square.max) {
                continue;
            }
            any = true;
            square.bytes.hash(&mut stamp);
            if square.turns(eye - self.place, self.above, self.place) {
                eye.to_array().map(f32::to_bits).hash(&mut stamp);
            }
        }
        if !any {
            return 0;
        }
        self.place.to_array().map(f32::to_bits).hash(&mut stamp);
        stamp.finish() | 1
    }

    /// Draws only its depth, as seen by a light. Into a shadow map go the
    /// sides away from the light, so that no slope darkens itself; with
    /// `front` those that face it.
    pub fn draw_depth(
        &mut self,
        gpu: &Gpu,
        depth: impl Into<DepthArea>,
        view_projection: Mat4,
        eye: Vec3,
        front: bool,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let Some((group, count)) = self.group(gpu, view_projection, eye) else {
            return Ok(None);
        };
        let camera = LitCamera3D {
            view_projection,
            position: eye.to_array(),
        };
        let nothing = Lighting {
            ambient: [0.0; 3],
            lights: &[],
            ..Lighting::default()
        };
        let lights = self.lights.bind(gpu, camera, nothing, None, None)?;
        let which = usize::from(front);
        if self.depth[which].is_none() {
            self.depth[which] = Some(self.pipeline(gpu, None, front));
        }
        let pipeline = self.depth[which].as_ref().expect("made above");
        let groups = [&lights, &group];
        Ok(Some(self.pass(
            gpu,
            &[],
            Some(&depth.into()),
            pipeline,
            groups,
            count,
        )))
    }

    fn pass(
        &self,
        gpu: &Gpu,
        colors: &[Option<RenderPassColorAttachment<'_>>],
        depth: Option<&DepthArea>,
        pipeline: &RenderPipeline,
        groups: [&BindGroup; 2],
        count: u32,
    ) -> CommandBuffer {
        let mut encoder = gpu.encoder("terrain");
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("terrain"),
                color_attachments: colors,
                depth_stencil_attachment: depth.map(|to| RenderPassDepthStencilAttachment {
                    view: &to.view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if let Some(depth) = depth {
                depth.limit(&mut pass);
            }
            pass.set_pipeline(pipeline);
            for (i, group) in groups.into_iter().enumerate() {
                pass.set_bind_group(i as u32, group, &[]);
            }
            pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(0..self.index_count, 0, 0..count);
        }
        encoder.finish()
    }
}

const WHITE: Pixels<'static> = Pixels {
    size: (1, 1),
    rgba: &[255; 4],
};
