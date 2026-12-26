//! What every pass shares: the per-frame tables, bind groups and depth texture.
use crate::{DEPTH_FORMAT, FRAME_BYTES, GridLook, VoxelRenderer, VoxelShading};
use quasar_frame::{
    Gpu, GraphicsResult, RenderTarget, StagingBatch, bind_entries, texture_2d,
    validation_scope as checked,
};
use quasar_math::{DVec3, Mat4};
use quasar_render_3d::{ColorSpace, Light, Lighting, LightingOptions, LitCamera3D, ShadowBinding};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use vulkanic_gal::*;

pub(crate) fn f32_bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}

/// Goes with commands that have uploads. If it is dropped before they ran,
/// they never will.
struct Sent(Option<Arc<AtomicBool>>);

impl Sent {
    fn arrived(mut self) {
        self.0 = None;
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        if let Some(lost) = &self.0 {
            lost.store(true, Ordering::Release);
        }
    }
}

/// What a pass sees besides the grids, as in the shader's tables.
pub(crate) struct Seen {
    pub frame: Vec<u8>,
    pub lights: Vec<u8>,
    pub shadows: Vec<u8>,
}

impl VoxelRenderer {
    pub(crate) fn grow(
        gpu: &Gpu,
        slot: &mut Option<Buffer>,
        label: &str,
        size: u64,
        usage: BufferUsages,
    ) -> GraphicsResult<bool> {
        quasar_frame::grow_buffer(
            gpu,
            slot,
            label,
            size.max(64),
            usage | BufferUsages::COPY_DST,
        )
    }

    /// Where the grids are for a camera at `origin`, computed in f64, with the
    /// view's [head](Self::head) from word `first` on.
    pub(crate) fn grid_bytes(&self, origin: DVec3, first: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.grid_slots.len() * 96);
        // `GridData` in voxel.wgsl.
        let mut words = [[0; 4]; 24];
        for slot in &self.grid_slots {
            let (model, look) = match slot {
                Some(slot) => (slot.camera_relative(origin), slot.look),
                None => (Mat4::IDENTITY, None),
            };
            let light = slot.map_or([0; 4], |s| self.cell_lights.numbers(s.grid, first));
            words[..16].copy_from_slice(&model.to_cols_array().map(f32::to_ne_bytes));
            words[16..20].copy_from_slice(&GridLook::packed(look).map(f32::to_ne_bytes));
            words[20..].copy_from_slice(&light.map(u32::to_ne_bytes));
            bytes.extend_from_slice(words.as_flattened());
        }
        bytes
    }

    /// See [`CellLights::head`](crate::cell_light::CellLights::head).
    pub(crate) fn head(&self, origin: DVec3, first: u32) -> Vec<u32> {
        let place = |grid| {
            let slot = *self.grid_regions.get(&grid)?.first()?;
            let slot = self.grid_slots[slot as usize]?;
            Some((slot.transform, slot.cell))
        };
        self.cell_lights.head(origin, first, place)
    }

    /// Uploads what changed of the tables that a pass reads, through staging
    /// copies in its encoder, so every pass of a frame sees the values it was
    /// prepared with.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_frame(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        origin: DVec3,
        view_projection: Mat4,
        lighting: Option<(Lighting<'_>, Option<&ShadowBinding>)>,
        shading: &VoxelShading,
    ) -> GraphicsResult<()> {
        let seen = self.seen(origin, view_projection, lighting, shading)?;
        self.show(gpu, uploads, origin, seen)?;
        let mut changed = false;
        if self.cell_lights.buffer.is_none() {
            changed |= Self::grow(
                gpu,
                &mut self.cell_lights.buffer,
                "voxel cell light",
                64,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            )?;
        }
        let instance_len = self.instances.bytes();
        let grew = Self::grow(
            gpu,
            &mut self.instance_buffer,
            "voxel instances",
            instance_len,
            BufferUsages::STORAGE,
        )?;
        changed |= grew;
        if grew {
            self.instances.all_changed();
        }
        if let Some(buffer) = &self.instance_buffer {
            self.instances.upload(uploads, buffer);
        }
        if changed {
            self.resources_generation += 1;
        }
        Ok(())
    }

    /// What a pass sees, apart from the grids.
    fn seen(
        &self,
        origin: DVec3,
        view_projection: Mat4,
        lighting: Option<(Lighting<'_>, Option<&ShadowBinding>)>,
        shading: &VoxelShading,
    ) -> GraphicsResult<Seen> {
        // Lights rebased to the camera so positions stay precise; fog height
        // moves with it (positions in the shader are camera-relative).
        let camera = LitCamera3D {
            view_projection,
            position: [0.0; 3],
        };
        let options = LightingOptions {
            fog: shading.fog.map(|f| f.rebased(origin.y as f32)),
            toon: shading.toon,
            ..LightingOptions::default()
        };
        let (light_bytes, shadow_bytes) = match lighting {
            Some((lighting, shadow)) => {
                let rebased: Vec<Light> = lighting
                    .lights
                    .iter()
                    .map(|light| match *light {
                        Light::Point {
                            position,
                            color,
                            intensity,
                            range,
                            attenuation,
                        } => Light::Point {
                            position: (DVec3::from(position.map(f64::from)) - origin)
                                .as_vec3()
                                .to_array(),
                            color,
                            intensity,
                            range,
                            attenuation,
                        },
                        Light::Spot {
                            position,
                            direction,
                            color,
                            intensity,
                            range,
                            inner_angle,
                            outer_angle,
                            attenuation,
                            cookie,
                        } => Light::Spot {
                            position: (DVec3::from(position.map(f64::from)) - origin)
                                .as_vec3()
                                .to_array(),
                            direction,
                            color,
                            intensity,
                            range,
                            inner_angle,
                            outer_angle,
                            attenuation,
                            cookie,
                        },
                        other => other,
                    })
                    .collect();
                let lights = quasar_render_3d::encode_lighting_with(
                    camera,
                    Lighting {
                        lights: &rebased,
                        ..lighting
                    },
                    self.config.max_lights,
                    &options,
                )?;
                let shadows = shadow.map_or_else(
                    || f32_bytes([0.0f32; 28]),
                    |s| s.records_bytes_rebased(origin.to_array()),
                );
                (lights, shadows)
            }
            // No scene lights: the header still carries fog and toon bands.
            None => (
                quasar_render_3d::encode_lighting_with(
                    camera,
                    Lighting {
                        ambient: [0.0; 3],
                        lights: &[],
                        output_color_space: ColorSpace::Linear,
                        ..Default::default()
                    },
                    self.config.max_lights,
                    &options,
                )?,
                f32_bytes([0.0f32; 28]),
            ),
        };
        let model = shading.model.code();
        let fog = shading.fog;
        let mut frame: Vec<f32> = view_projection.to_cols_array().to_vec();
        frame.extend([
            shading.ao_strength,
            f32::from(shading.voxel_light),
            shading.sky_brightness,
            model,
        ]);
        frame.extend([
            shading.specular[0],
            shading.specular[1],
            shading.specular[2],
            shading.shininess,
        ]);
        let fog_color = fog.map_or([0.0; 3], |f| f.color);
        frame.extend([
            fog_color[0],
            fog_color[1],
            fog_color[2],
            f32::from(fog.is_some()),
        ]);
        frame.extend([
            fog.map_or(0.0, |f| f.start),
            fog.map_or(1.0, |f| f.end),
            shading.min_light,
            f32::from(self.materials.undecoded),
        ]);
        let frame = f32_bytes(frame);
        debug_assert_eq!(frame.len() as u64, FRAME_BYTES);
        Ok(Seen {
            frame,
            lights: light_bytes,
            shadows: shadow_bytes,
        })
    }

    pub(crate) fn group(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        page: u32,
        shadow: Option<&TextureView>,
    ) -> BindGroup {
        let generation = self.resources_generation ^ (self.materials.generation << 32);
        let view = self.views.now_mut();
        if generation != view.generation || view.groups.len() > 512 {
            view.groups.clear();
            view.generation = generation;
        }
        let key = (stream, page, shadow.cloned());
        if let Some(group) = view.groups.get(&key) {
            return group.clone();
        }
        let shadow_view = shadow.unwrap_or(&self.empty_shadow);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("voxel draw"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, BindingResource::TextureView(&self.materials.view)),
                (1, BindingResource::Sampler(&self.materials.sampler)),
                (2, self.materials.table.as_entire_binding()),
                (3, view.lights.binding()),
                (5, BindingResource::TextureView(shadow_view)),
                (6, view.shadows.binding()),
                (
                    7,
                    self.instance_buffer.as_ref().unwrap().as_entire_binding(),
                ),
                (
                    8,
                    self.streams[stream as usize]
                        .buffer(page)
                        .as_entire_binding(),
                ),
                (9, view.frame.binding()),
                (10, view.grids.binding()),
                (
                    11,
                    self.cell_lights
                        .buffer
                        .as_ref()
                        .unwrap()
                        .as_entire_binding(),
                ),
                (21, BindingResource::Sampler(&self.comparison)),
            ]),
        });
        view.groups.insert(key, group.clone());
        group
    }

    /// Prepares one pass. If that fails, the uploads it recorded are lost
    /// with its commands, and the next pass makes them again. So it does after
    /// a game has dropped commands.
    pub(crate) fn prepare_with<T>(
        &mut self,
        gpu: &Gpu,
        prepare: impl FnOnce(&mut Self) -> GraphicsResult<T>,
    ) -> GraphicsResult<T> {
        if self.lost.swap(false, Ordering::AcqRel) {
            self.upload_again();
        }
        let result = checked(gpu, || prepare(self)).and_then(|result| result);
        if result.is_err() {
            self.upload_again();
        }
        result
    }

    /// Encodes the uploads of a pass, and notes when they get lost. Returns
    /// their bytes.
    pub(crate) fn encode_pass_uploads(
        &self,
        uploads: &mut StagingBatch,
        encoder: &mut CommandEncoder,
    ) -> usize {
        if uploads.is_empty() {
            return 0;
        }
        let bytes = uploads.len();
        uploads.encode(encoder);
        let sent = Sent(Some(self.lost.clone()));
        encoder.on_submitted_work_done(move || sent.arrived());
        bytes
    }

    /// The next pass uploads all that passes upload.
    fn upload_again(&mut self) {
        self.views.forget_uploads();
        self.instances.all_changed();
        self.cull_cache = None;
        self.listed.clear();
        for key in &self.translucent_keys {
            if let Some(chunk) = self.chunks.get_mut(key) {
                chunk.translucent.iter_mut().for_each(|t| t.stale = true);
                self.stale_orders.push(*key);
            }
        }
    }

    pub(crate) fn depth_view(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
    ) -> GraphicsResult<TextureView> {
        if let Some(depth) = &target.depth {
            return Ok(depth.clone());
        }
        if !self.depths.contains_key(&target.color) {
            if self.depths.len() >= 8 {
                self.depths.clear();
            }
            self.depths.insert(
                target.color.clone(),
                texture_2d(
                    &gpu.device,
                    "voxel depth",
                    target.width,
                    target.height,
                    DEPTH_FORMAT,
                    TextureUsages::RENDER_ATTACHMENT,
                )?,
            );
        }
        Ok(self.depths[&target.color].create_view(&Default::default()))
    }
}
