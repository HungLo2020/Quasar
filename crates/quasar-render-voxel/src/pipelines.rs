//! The render pipelines of the built-in passes and of shader pack programs.
use crate::{
    DEPTH_FORMAT, GBUFFER_FORMAT, STREAM_CUSTOM, STREAM_MODEL, STREAM_PACKED, VoxelRenderer,
};
use quasar_frame::{Gpu, GraphicsResult, error, validation_scope as checked};
use vulkanic_gal::*;

/// Formats of the attachments after the colour.
pub(crate) type Extras = [Option<TextureFormat>; 7];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum PassKind {
    Color {
        format: TextureFormat,
        layer: u8,
        gbuffer: bool,
        /// A pack program (hash of its source) for this layer.
        program: Option<u64>,
        extras: Extras,
    },
    Depth,
}

impl VoxelRenderer {
    pub(crate) fn pipeline(&mut self, gpu: &Gpu, stream: u8, kind: PassKind) -> GraphicsResult<()> {
        if self.pipelines.contains_key(&(stream, kind)) {
            return Ok(());
        }
        let entry_point = match stream {
            STREAM_PACKED => "vs_packed",
            STREAM_MODEL => "vs_model",
            STREAM_CUSTOM => "vs_custom",
            _ => "vs_smooth",
        };
        let layer_constant = [(
            "LAYER",
            match kind {
                PassKind::Color { layer, .. } => f64::from(layer),
                PassKind::Depth => 0.0,
            },
        )];
        let mut fragment_entry = "fs_main";
        let mut fragment_module = &self.module;
        let (fragment_targets, depth_write, cull, bias) = match kind {
            PassKind::Color {
                format,
                layer,
                gbuffer,
                program,
                extras,
            } => (
                Some({
                    let mut targets = vec![Some(ColorTargetState {
                        format,
                        blend: (layer == 2).then_some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })];
                    if let Some(program) = program {
                        fragment_entry = "fs_program";
                        fragment_module = &self.program_modules[&program];
                    }
                    // Pack attachments: written by the layer's program,
                    // left unchanged by built-in shading.
                    for format in extras.iter().flatten() {
                        targets.push(Some(ColorTargetState {
                            format: *format,
                            blend: None,
                            write_mask: if program.is_some() {
                                ColorWrites::ALL
                            } else {
                                ColorWrites::empty()
                            },
                        }));
                    }
                    if gbuffer {
                        // Translucent surfaces keep the normal behind them.
                        if layer != 2 {
                            fragment_entry = "fs_gbuffer";
                        }
                        targets.push(Some(ColorTargetState {
                            format: GBUFFER_FORMAT,
                            blend: None,
                            write_mask: if layer == 2 {
                                ColorWrites::empty()
                            } else {
                                ColorWrites::ALL
                            },
                        }));
                    }
                    targets
                }),
                layer != 2,
                // Cutout foliage is double-sided; solid and glass cubes cull back faces.
                if layer == 1 { None } else { Some(Face::Back) },
                DepthBiasState::default(),
            ),
            PassKind::Depth => (
                None,
                true,
                None,
                DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            ),
        };
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("voxel pipeline"),
                    layout: Some(&self.pipeline_layout),
                    vertex: VertexState {
                        module: &self.module,
                        entry_point: Some(entry_point),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        cull_mode: cull,
                        front_face: FrontFace::Ccw,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias,
                    }),
                    multisample: Default::default(),
                    fragment: fragment_targets.as_ref().map(|targets| FragmentState {
                        module: fragment_module,
                        entry_point: Some(fragment_entry),
                        compilation_options: PipelineCompilationOptions {
                            constants: &layer_constant,
                            ..Default::default()
                        },
                        targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.pipelines.insert((stream, kind), pipeline);
        Ok(())
    }

    /// Compiles a pack program appended to the voxel shader (once per
    /// source).
    pub(crate) fn program_module(&mut self, gpu: &Gpu, program: &str) -> GraphicsResult<u64> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        program.hash(&mut hasher);
        let key = hasher.finish();
        if !self.program_modules.contains_key(&key) {
            let source = format!("{}\n{program}", self.source);
            let module = checked(gpu, || {
                gpu.device.create_shader_module(ShaderModuleDescriptor {
                    label: Some("voxel pack program"),
                    source: ShaderSource::Wgsl(source.into()),
                })
            })
            .map_err(|e| error(format!("voxel pack program: {e}")))?;
            self.program_modules.insert(key, module);
        }
        Ok(key)
    }
}
