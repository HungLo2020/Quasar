//! Outline boxes drawn over the colour pass.
use crate::frame::f32_bytes;
use crate::grids::{region_base, region_of};
use crate::pipelines::Extras;
use crate::{DEPTH_FORMAT, OverlayBox, STREAM_PACKED, VoxelRenderer};
use quasar_frame::{Gpu, GraphicsResult, validation_scope as checked};
use quasar_math::{DVec3, IVec3};
use vulkanic_gal::*;

impl VoxelRenderer {
    pub(crate) fn overlay_pipeline(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        extras: Extras,
    ) -> GraphicsResult<()> {
        if self.overlay_pipelines.contains_key(&(format, extras)) {
            return Ok(());
        }
        let mut targets = vec![Some(ColorTargetState {
            format,
            blend: Some(BlendState::ALPHA_BLENDING),
            write_mask: ColorWrites::ALL,
        })];
        // Overlays leave every G-buffer unchanged.
        targets.extend(extras.iter().flatten().map(|format| {
            Some(ColorTargetState {
                format: *format,
                blend: None,
                write_mask: ColorWrites::empty(),
            })
        }));
        let layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("voxel overlay"),
                bind_group_layouts: &[Some(&self.layout), Some(&self.overlay_layout)],
                immediate_size: 0,
            });
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("voxel overlay"),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &self.module,
                        entry_point: Some("vs_overlay"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        topology: PrimitiveTopology::LineList,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: DepthBiasState::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &self.module,
                        entry_point: Some("fs_overlay"),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.overlay_pipelines.insert((format, extras), pipeline);
        Ok(())
    }

    /// The bind groups for `overlays` and how many of them there are to
    /// draw: a box on a grid that is not [placed](Self::set_grid) isn't.
    pub(crate) fn overlay_resources(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        overlays: &[OverlayBox],
        shadow: Option<&TextureView>,
    ) -> GraphicsResult<Option<(BindGroup, BindGroup, u32)>> {
        let mut bytes = Vec::new();
        let mut boxes = 0;
        for b in overlays {
            // Counted from the region its blocks are in, like they are.
            let region = region_of(((b.min + b.max) * 0.5).floor().as_ivec3());
            let slot = |region: IVec3| self.grid_index.get(&(b.grid, region.to_array()));
            let own = slot(region).map(|slot| (*slot, region_base(region)));
            let Some((grid, base)) = own.or_else(|| Some((*slot(IVec3::ZERO)?, DVec3::ZERO)))
            else {
                continue;
            };
            boxes += 1;
            let (min, max) = ((b.min - base).as_vec3(), (b.max - base).as_vec3());
            bytes.extend(f32_bytes([
                min.x, min.y, min.z, 0.0, max.x, max.y, max.z, 0.0,
            ]));
            bytes.extend(f32_bytes(b.color));
            bytes.extend([grid, 0, 0, 0].iter().flat_map(|v| v.to_ne_bytes()));
        }
        if boxes == 0 {
            return Ok(None);
        }
        if Self::grow(
            gpu,
            &mut self.overlay_buffer,
            "voxel overlays",
            bytes.len() as u64,
            BufferUsages::STORAGE,
        )? {
            self.resources_generation += 1;
        }
        let staging = quasar_frame::staging_buffer(gpu, "voxel overlays", &bytes);
        encoder.copy_buffer_to_buffer(
            &staging,
            0,
            self.overlay_buffer.as_ref().unwrap(),
            0,
            bytes.len() as u64,
        );
        // Group 0 needs some geometry page; overlays only read frame and grids.
        if self.streams.iter().all(|s| s.arena.page_count() == 0) {
            let allocation = self.allocate(gpu, STREAM_PACKED, &[0u8; 16])?;
            self.streams[0].arena.free(allocation);
        }
        let first = |s: u8| Some((s, self.streams[s as usize].arena.first_page()?));
        let (stream, page) = (0..4).find_map(first).expect("there is one now");
        let group0 = self.group(gpu, stream, page, shadow);
        let overlay_group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("voxel overlay"),
            layout: &self.overlay_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: self.overlay_buffer.as_ref().unwrap().as_entire_binding(),
            }],
        });
        Ok(Some((group0, overlay_group, boxes)))
    }
}
