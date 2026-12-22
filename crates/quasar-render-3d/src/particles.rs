//! Particles that the graphics card moves, for tens of thousands and more.
//!
//! A [`ParticleSystem`] shows the particles of one [`ParticleEffect`]. It has a
//! fixed ring of slots on the GPU. [`emit`](ParticleSystem::emit) queues new
//! particles, which [`Particle::new`] or the `Clouds` of `quasar-particles`
//! make; when the ring is full, they replace the oldest ones.
//! [`simulate`](ParticleSystem::simulate) moves all of them in one compute
//! step, by the rules of [`Particle::step`], and
//! [`draw`](ParticleSystem::draw) shows them as quads that face the camera, in
//! one instanced draw. A system with nothing in the air costs nothing.
//!
//! Draw them after the opaque pass, normally into the [`SceneTarget`]: they
//! are tested against its depth without writing it. Those that glow look the
//! same in any order; others are drawn in the order of their slots, which suits
//! small soft ones such as dust.
use super::*;
use quasar_frame::StagingBatch;
use quasar_math::{Affine3A, Vec3};
use quasar_particles::{Particle, ParticleEffect, size_of};
use std::sync::Arc;

/// Bytes of one particle slot (three `vec4<f32>`).
const PARTICLE_BYTES: u64 = 48;
const FLOATS: usize = PARTICLE_BYTES as usize / 4;
/// Colors that the shader goes through.
const COLORS: usize = 16;

fn encode(p: &Particle) -> [f32; FLOATS] {
    let ([x, y, z], [vx, vy, vz]) = (p.at.to_array(), p.velocity.to_array());
    let life = p.life.max(0.);
    [
        x, y, z, p.age, vx, vy, vz, life, p.angle, p.spin, p.scale, 0.,
    ]
}

fn decode(v: &[f32; FLOATS]) -> Particle {
    Particle {
        at: Vec3::new(v[0], v[1], v[2]),
        age: v[3],
        velocity: Vec3::new(v[4], v[5], v[6]),
        life: v[7],
        angle: v[8],
        spin: v[9],
        scale: v[10],
    }
}

/// Camera basis for billboards.
#[derive(Clone, Copy, Debug)]
pub struct ParticleCamera {
    pub view_projection: Mat4,
    /// World-space camera right and up (quads face the camera).
    pub right: [f32; 3],
    pub up: [f32; 3],
}

impl ParticleCamera {
    /// From a world-to-view matrix and a projection.
    pub fn from_view(view: Mat4, projection: Mat4) -> Self {
        let m = view.0;
        Self {
            view_projection: projection * view,
            right: [m[0][0], m[1][0], m[2][0]],
            up: [m[0][1], m[1][1], m[2][1]],
        }
    }
}

/// A ring of GPU particle slots with its compute and draw pipelines.
pub struct ParticleSystem {
    capacity: u32,
    effect: Arc<ParticleEffect>,
    particles: Buffer,
    step: Buffer,
    view: Buffer,
    cursor: u32,
    /// Slots that were ever written.
    used: u32,
    /// Slots written since the last step.
    pending: Vec<(u32, [f32; FLOATS])>,
    /// When the particle in each slot dies, on this system's clock.
    deaths: Vec<f64>,
    last_death: f64,
    clock: f64,
    shift: Vec3,
    simulate: ComputePipeline,
    simulate_group: BindGroup,
    draw_layout: BindGroupLayout,
    draw_pipeline_layout: PipelineLayout,
    draw_module: ShaderModule,
    pipelines: HashMap<(TextureFormat, bool, bool), RenderPipeline>,
    sprite: Option<TextureView>,
    white: TextureView,
    sampler: Sampler,
    draw_group: Option<BindGroup>,
    no_depth: TextureView,
    /// Fade distance against scene depth (0 = hard intersections).
    soft_distance: f32,
    decode_colors: bool,
    /// The depth view `draw_group` was built with.
    group_depth: Option<TextureView>,
}

/// Three matrices, five vectors and the colors.
const VIEW_BYTES: u64 = (3 * 16 + 5 * 4 + 4 * COLORS as u64) * 4;

impl ParticleSystem {
    /// Shows `effect`, with room for `capacity` particles (up to 1,048,576)
    /// at once. [`ParticleEffect::most`] says how many it can have.
    pub fn new(gpu: &Gpu, effect: Arc<ParticleEffect>, capacity: u32) -> GraphicsResult<Self> {
        let size = u64::from(capacity) * PARTICLE_BYTES;
        if !(1..=1 << 20).contains(&capacity)
            || size > gpu.device.limits().max_storage_buffer_binding_size
        {
            return Err(error(
                "particle capacity must be 1..=1048576 and fit storage",
            ));
        }
        let source = include_str!("particles.wgsl");
        let sections: Vec<&str> = source.split("// --- ").collect();
        let [common, simulate_src, draw_src] = sections[..] else {
            unreachable!("particles.wgsl has three sections");
        };
        let particles = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("particles"),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let uniform = |label, size| {
            gpu.device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let step = uniform("particle step", 48);
        let view = uniform("particle view", VIEW_BYTES);
        let simulate_layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("particle simulate"),
                entries: &[
                    BindGroupLayoutEntry {
                        binding: 0,
                        visibility: ShaderStages::COMPUTE,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::COMPUTE,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let simulate = checked(gpu, || {
            let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("particle simulate"),
                source: ShaderSource::Wgsl(format!("{common}// {simulate_src}").into()),
            });
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("particle simulate"),
                    bind_group_layouts: &[Some(&simulate_layout)],
                    immediate_size: 0,
                });
            gpu.device
                .create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some("particle simulate"),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some("simulate"),
                    compilation_options: Default::default(),
                    cache: None,
                })
        })?;
        let simulate_group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("particle simulate"),
            layout: &simulate_layout,
            entries: &bind_entries([
                (0, particles.as_entire_binding()),
                (1, step.as_entire_binding()),
            ]),
        });
        let draw_layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("particle draw"),
                entries: &[
                    storage_entry(0, ShaderStages::VERTEX),
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::VERTEX_FRAGMENT,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    image_entry(3, TextureViewDimension::D2, false),
                    sampler_entry(4, false),
                    image_entry(5, TextureViewDimension::D2, true),
                ],
            });
        let draw_pipeline_layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("particle draw"),
                bind_group_layouts: &[Some(&draw_layout)],
                immediate_size: 0,
            });
        let draw_module = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("particle draw"),
                source: ShaderSource::Wgsl(format!("{common}// {draw_src}").into()),
            })
        })?;
        let white = texture_2d(
            &gpu.device,
            "particle white",
            1,
            1,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        )?;
        gpu.queue.write_texture(
            white.as_image_copy(),
            &[255; 4],
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            white.size(),
        );
        let sampler = gpu.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        // Bound when there is no scene depth to fade against.
        let no_depth = texture_2d(
            &gpu.device,
            "particle no depth",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        )?;
        Ok(Self {
            capacity,
            effect,
            particles,
            step,
            view,
            cursor: 0,
            used: 0,
            pending: Vec::new(),
            deaths: vec![f64::NEG_INFINITY; capacity as usize],
            last_death: f64::NEG_INFINITY,
            clock: 0.,
            shift: Vec3::ZERO,
            simulate,
            simulate_group,
            draw_layout,
            draw_pipeline_layout,
            draw_module,
            pipelines: HashMap::new(),
            sprite: None,
            white: white.create_view(&Default::default()),
            sampler,
            draw_group: None,
            no_depth: no_depth.create_view(&Default::default()),
            soft_distance: 0.,
            decode_colors: false,
            group_depth: None,
        })
    }

    /// What the particles look like and how they move from now on, those in
    /// the air too.
    pub fn set_effect(&mut self, effect: Arc<ParticleEffect>) {
        self.effect = effect;
    }
    pub fn effect(&self) -> &Arc<ParticleEffect> {
        &self.effect
    }
    pub fn capacity(&self) -> u32 {
        self.capacity
    }
    /// The picture of a particle, instead of a soft round dot. The caller
    /// loads the effect's `image`.
    pub fn set_sprite(&mut self, sprite: Option<&TextureView>) {
        if self.sprite.as_ref() != sprite {
            self.sprite = sprite.cloned();
            self.draw_group = None;
        }
    }
    /// Turns the colors of the effect and its picture, which people chose on
    /// a screen, into light ([`chosen_light`]), for a target that holds light.
    pub fn set_decode_colors(&mut self, decode: bool) {
        self.decode_colors = decode;
    }
    /// Removes every particle, in the air and queued.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.deaths.fill(f64::NEG_INFINITY);
        self.last_death = f64::NEG_INFINITY;
        self.cursor = 0;
        self.used = 0;
    }
    /// Soft particles: fade each particle out over `distance` metres where
    /// it meets scene geometry (read from the target's depth), so dust and
    /// mist sit in the air without hard intersection lines. 0 (the default)
    /// keeps hard edges. Needs a target with a sampleable depth, such as a
    /// [`SceneTarget`]'s.
    pub fn set_soft_distance(&mut self, distance: f32) -> GraphicsResult<()> {
        if !distance.is_finite() || distance < 0. {
            return Err(error("soft particle distance must be finite and >= 0"));
        }
        self.soft_distance = distance;
        Ok(())
    }
    pub fn soft_distance(&self) -> f32 {
        self.soft_distance
    }
    /// Particles still alive on this system's clock.
    pub fn live_count(&self) -> usize {
        self.deaths.iter().filter(|d| **d > self.clock).count()
    }

    /// Whether nothing is in the air. There is nothing to simulate or draw
    /// then.
    pub fn is_empty(&self) -> bool {
        self.last_death <= self.clock
    }

    /// Queues new particles, which appear with the next
    /// [`simulate`](Self::simulate) as they are.
    pub fn emit(&mut self, particles: impl IntoIterator<Item = Particle>) {
        for p in particles {
            let sound = p.at.is_finite() && p.velocity.is_finite() && p.scale.is_finite();
            if !sound || p.life.is_nan() || p.age >= p.life {
                continue;
            }
            let slot = self.cursor;
            self.cursor = (self.cursor + 1) % self.capacity;
            self.used = self.used.max(slot + 1);
            let death = self.clock + f64::from(p.life - p.age);
            self.deaths[slot as usize] = death;
            self.last_death = self.last_death.max(death);
            self.pending.push((slot, encode(&p)));
        }
    }

    /// All numbers get smaller by `by` with the next step; nothing moves. For
    /// games that move their origin. Not for what is emitted meanwhile.
    pub fn shift(&mut self, by: Vec3) {
        self.shift += by;
    }

    /// Moves the particles by `steps` steps of `dt` seconds, and adds the new
    /// ones. `pull` is the effect's, in the space that places are measured in.
    /// `None` if there is nothing in the air.
    pub fn simulate(
        &mut self,
        gpu: &Gpu,
        pull: Vec3,
        dt: f32,
        steps: u32,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if !dt.is_finite() || dt < 0. || !pull.is_finite() {
            return Err(error("a particle step needs dt >= 0 and a finite pull"));
        }
        let shift = std::mem::take(&mut self.shift);
        // The new ones are measured from the time after the step.
        let passed = f64::from(dt) * f64::from(steps);
        for (slot, _) in &self.pending {
            self.deaths[*slot as usize] += passed;
        }
        if !self.pending.is_empty() {
            self.last_death += passed;
        }
        self.clock += passed;
        if self.is_empty() {
            self.cursor = 0;
            self.used = 0;
            return Ok(None);
        }
        let mut encoder = gpu.encoder("particles");
        let e = &self.effect;
        let mut uploads = StagingBatch::new();
        let flat = f32::from(e.flat);
        let [px, py, pz] = pull.to_array();
        let [sx, sy, sz] = shift.to_array();
        let rules = [e.drag.max(0.), e.sway, flat, self.used as f32];
        let data = bytes(
            [px, py, pz, dt, sx, sy, sz, steps as f32]
                .into_iter()
                .chain(rules),
        );
        uploads.write(&self.step, 0, &data);
        uploads.encode(gpu, &mut encoder, "particle step");
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("particle simulate"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.simulate);
        pass.set_bind_group(0, &self.simulate_group, &[]);
        pass.dispatch_workgroups(self.used.div_ceil(64), 1, 1);
        drop(pass);
        if !self.pending.is_empty() {
            // More than there is room for: only the newest.
            let extra = self.pending.len().saturating_sub(self.capacity as usize);
            let mut uploads = StagingBatch::new();
            let new = &self.pending[extra..];
            for run in new.chunk_by(|a, b| a.0 + 1 == b.0) {
                let data = bytes(run.iter().flat_map(|(_, p)| *p));
                uploads.write(&self.particles, u64::from(run[0].0) * PARTICLE_BYTES, &data);
            }
            uploads.encode(gpu, &mut encoder, "new particles");
            self.pending.clear();
        }
        Ok(Some(encoder.finish()))
    }

    /// Draws the particles into `target`, tested against `target.depth` when
    /// present. `space` is what their places are measured in: the entity's
    /// for an effect that follows it, else [`Affine3A::IDENTITY`]. `None` if
    /// there is nothing in the air.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: ParticleCamera,
        space: &Affine3A,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if !camera.view_projection.finite() || !space.is_finite() {
            return Err(error("particles need a finite camera and space"));
        }
        if self.is_empty() || self.used == 0 {
            return Ok(None);
        }
        checked(gpu, || {
            let mut encoder = gpu.encoder("particle draw");
            self.record_draw(gpu, &mut encoder, target, camera, space)?;
            Ok(Some(encoder.finish()))
        })?
    }

    fn record_draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        target: &RenderTarget,
        camera: ParticleCamera,
        space: &Affine3A,
    ) -> GraphicsResult<()> {
        let glow = self.effect.glow;
        let key = (target.format, target.depth.is_some(), glow);
        let blend = if glow {
            BlendMode::Additive
        } else {
            BlendMode::Alpha
        };
        if !self.pipelines.contains_key(&key) {
            let pipeline = gpu
                .device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("particles"),
                    layout: Some(&self.draw_pipeline_layout),
                    vertex: VertexState {
                        module: &self.draw_module,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState::default(),
                    depth_stencil: key.1.then(|| DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &self.draw_module,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(ColorTargetState {
                            format: target.format,
                            blend: Some(blend.state()),
                            write_mask: ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
            self.pipelines.insert(key, pipeline);
        }
        let soft = self.soft_distance > 0. && target.depth.is_some();
        let inverse = if soft {
            camera
                .view_projection
                .inverse()
                .filter(|m| m.finite())
                .ok_or_else(|| error("soft particles need an invertible camera"))?
        } else {
            Mat4::IDENTITY
        };
        let e = &self.effect;
        let (width, height) = target.size();
        let (right, up) = (Vec3::from(camera.right), Vec3::from(camera.up));
        let soft = if soft { self.soft_distance } else { 0. };
        let space_matrix = quasar_math::Mat4::from(*space);
        // More colors than fit are taken at even distances.
        let colors: Vec<[f32; 4]> = match e.colors.len() {
            0 => vec![[1.; 4]],
            1..=COLORS => e.colors.clone(),
            _ => (0..COLORS)
                .map(|i| e.color(i as f32 / (COLORS - 1) as f32))
                .collect(),
        };
        let mut values: Vec<f32> = camera.view_projection.0.iter().flatten().copied().collect();
        values.extend(inverse.0.iter().flatten().copied());
        values.extend(space_matrix.to_cols_array());
        values.extend(right.extend(size_of(space)).to_array());
        values.extend(up.extend(f32::from(self.sprite.is_some())).to_array());
        values.extend(up.cross(right).extend(e.stretch).to_array());
        values.extend([soft, width as f32, height as f32, 0.]);
        let decode = f32::from(self.decode_colors);
        values.extend([e.size[0], e.size[1], colors.len() as f32, decode]);
        values.extend(colors.iter().flatten());
        values.resize(VIEW_BYTES as usize / 4, 0.);
        let data = bytes(values);
        let upload = quasar_frame::staging_buffer(gpu, "particle view upload", &data);
        encoder.copy_buffer_to_buffer(&upload, 0, &self.view, 0, VIEW_BYTES);
        let depth = if soft > 0. {
            target.depth.as_ref()
        } else {
            None
        };
        if self.group_depth.as_ref() != depth {
            self.draw_group = None;
            self.group_depth = depth.cloned();
        }
        if self.draw_group.is_none() {
            let depth = self.group_depth.as_ref().unwrap_or(&self.no_depth);
            let sprite = self.sprite.as_ref().unwrap_or(&self.white);
            self.draw_group = Some(gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("particle draw"),
                layout: &self.draw_layout,
                entries: &bind_entries([
                    (0, self.particles.as_entire_binding()),
                    (2, self.view.as_entire_binding()),
                    (3, BindingResource::TextureView(sprite)),
                    (4, BindingResource::Sampler(&self.sampler)),
                    (5, BindingResource::TextureView(depth)),
                ]),
            }));
        }
        let colors = [Some(RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Load,
                store: StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("particles"),
            color_attachments: &colors,
            depth_stencil_attachment: target.depth.as_ref().map(|view| {
                RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: None,
                    stencil_ops: None,
                }
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines[&key]);
        pass.set_bind_group(0, self.draw_group.as_ref(), &[]);
        pass.draw(0..6, 0..self.used);
        Ok(())
    }

    /// Reads the slots in use back (tests and tools; never needed to render).
    pub fn read_particles(&self, gpu: &Gpu) -> GraphicsResult<Vec<Particle>> {
        let size = u64::from(self.capacity) * PARTICLE_BYTES;
        let staging = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("particle readback"),
            size,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.encoder("particle readback");
        encoder.copy_buffer_to_buffer(&self.particles, 0, &staging, 0, size);
        let index = gpu.queue.submit([encoder.finish()]);
        let (send, recv) = std::sync::mpsc::sync_channel(1);
        staging.map_async(MapMode::Read, .., move |result| {
            let _ = send.send(result);
        });
        gpu.device
            .poll(PollType::Wait {
                submission_index: Some(index),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(error)?;
        recv.recv_timeout(std::time::Duration::from_secs(30))
            .map_err(error)?
            .map_err(error)?;
        let mapped = staging.get_mapped_range(..).map_err(error)?;
        let floats: Vec<f32> = mapped
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        drop(mapped);
        staging.unmap();
        Ok(floats
            .as_chunks::<FLOATS>()
            .0
            .iter()
            .take(self.used as usize)
            .map(decode)
            .collect())
    }

    /// Drops this owner's GPU references.
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.pipelines.clear();
        self.draw_group = None;
        self.pending.clear();
        Ok(())
    }
}
