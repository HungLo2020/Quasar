//! What every pass shares: the per-frame tables, bind groups and depth texture.
use crate::view::View;
use crate::{DEPTH_FORMAT, FRAME_BYTES, GridLook, VoxelRenderer, VoxelShading};
use quasar_frame::{
    Gpu, GraphicsResult, RenderTarget, bind_entries, texture_2d, validation_scope as checked,
};
use quasar_math::{DVec3, Mat4};
use quasar_render_3d::{ColorSpace, Light, Lighting, LightingOptions, LitCamera3D, ShadowBinding};
use vulkanic_gal::*;

pub(crate) fn f32_bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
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

    /// Uploads per-frame tables through staging copies in `encoder` so every
    /// pass of a frame sees the values it was prepared with.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_frame(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        origin: DVec3,
        view_projection: Mat4,
        lighting: Option<(Lighting<'_>, Option<&ShadowBinding>)>,
        shading: &VoxelShading,
    ) -> GraphicsResult<()> {
        self.start_view(gpu);
        let lights_moved = self.make_room_for_reaches(gpu)?;
        let view = View::own(&mut self.view);
        // Whether the bind groups of this view are out of date, and of all.
        let (mut moved, mut changed) = (false, lights_moved);
        // One staging allocation for every table this frame uploads.
        let mut uploads = quasar_frame::StagingBatch::new();
        // Grid table (camera-relative, computed in f64).
        let cell_lights = &self.cell_lights;
        let reaches = view.reaches.unwrap_or(0);
        let grids: Vec<f32> = self
            .grid_slots
            .iter()
            .flat_map(|slot| {
                let (model, look) = match slot {
                    Some(slot) => (slot.camera_relative(origin), slot.look),
                    None => (Mat4::IDENTITY, None),
                };
                let look = GridLook::packed(look);
                let light = slot.map_or([0; 4], |s| cell_lights.numbers(s.grid, reaches));
                let light = light.map(f32::from_bits);
                model.to_cols_array().into_iter().chain(look).chain(light)
            })
            .collect();
        let grid_bytes = f32_bytes(grids);
        moved |= Self::grow(
            gpu,
            &mut view.grids,
            "voxel grids",
            grid_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        if let Some(buffer) = &view.grids {
            uploads.write(buffer, 0, &grid_bytes);
        }
        if self.cell_lights.buffer.is_none() {
            changed |= Self::grow(
                gpu,
                &mut self.cell_lights.buffer,
                "voxel cell light",
                64,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            )?;
        }
        let place = |grid| {
            let first = *self.grid_regions.get(&grid)?.first()?;
            let slot = self.grid_slots[first as usize]?;
            Some((slot.transform, slot.cell))
        };
        let head = self.cell_lights.head(origin, reaches, place);
        if !head.is_empty()
            && let Some(buffer) = &self.cell_lights.buffer
        {
            let bytes: Vec<u8> = head.iter().flat_map(|w| w.to_ne_bytes()).collect();
            uploads.write(buffer, u64::from(reaches) * 4, &bytes);
        }
        let instance_len = (self.instances.len() * 32) as u64;
        let grew = Self::grow(
            gpu,
            &mut self.instance_buffer,
            "voxel instances",
            instance_len,
            BufferUsages::STORAGE,
        )?;
        changed |= grew;
        if (self.instances_dirty || grew) && instance_len > 0 {
            let instance_bytes: Vec<u8> = self
                .instances
                .iter()
                .flatten()
                .flat_map(|v| v.to_ne_bytes())
                .collect();
            if let Some(buffer) = &self.instance_buffer {
                uploads.write(buffer, 0, &instance_bytes);
            }
            self.instances_dirty = false;
        }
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
        moved |= Self::grow(
            gpu,
            &mut view.lights,
            "voxel lights",
            light_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        moved |= Self::grow(
            gpu,
            &mut view.shadows,
            "voxel shadows",
            shadow_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        if let Some(buffer) = &view.lights {
            uploads.write(buffer, 0, &light_bytes);
        }
        if let Some(buffer) = &view.shadows {
            uploads.write(buffer, 0, &shadow_bytes);
        }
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
        uploads.write(&view.frame, 0, &frame);
        uploads.encode(gpu, encoder, "voxel frame uploads");
        if moved {
            view.groups.clear();
            view.cull_group = None;
        }
        if changed {
            self.resources_generation += 1;
        }
        Ok(())
    }

    pub(crate) fn group(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        page: u32,
        shadow: Option<&TextureView>,
    ) -> BindGroup {
        let generation = self.resources_generation ^ (self.materials.generation << 32);
        let view = View::own(&mut self.view);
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
                (3, view.lights.as_ref().unwrap().as_entire_binding()),
                (5, BindingResource::TextureView(shadow_view)),
                (6, view.shadows.as_ref().unwrap().as_entire_binding()),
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
                (9, view.frame.as_entire_binding()),
                (10, view.grids.as_ref().unwrap().as_entire_binding()),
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
    /// with its commands, and the next pass makes them again.
    pub(crate) fn prepare_with<T>(
        &mut self,
        gpu: &Gpu,
        prepare: impl FnOnce(&mut Self) -> GraphicsResult<T>,
    ) -> GraphicsResult<T> {
        self.sent_orders.clear();
        let result = checked(gpu, || prepare(self)).and_then(|result| result);
        if result.is_err() {
            self.instances_dirty = true;
            self.cull_cache = None;
            for key in std::mem::take(&mut self.sent_orders) {
                let translucent = self.chunks.get_mut(&key).map(|c| &mut c.translucent);
                translucent
                    .into_iter()
                    .flatten()
                    .for_each(|t| t.stale = true);
                self.stale_orders.push(key);
            }
        }
        result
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
