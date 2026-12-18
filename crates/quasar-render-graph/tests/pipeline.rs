//! Data-defined pipelines on a GPU (`--include-ignored` on a Vulkan device).
use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget};
use quasar_render_graph::pipeline::{DataPipeline, PipelineDesc, PostInputs};
use quasar_render_graph::*;
use vulkanic_gal::*;

/// Clears the scene to a colour and its depth to 0.25.
struct Scene;

impl RenderFeature for Scene {
    fn name(&self) -> &str {
        "scene"
    }
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let mut encoder = ctx.gpu.encoder("scene");
        let depth = ctx
            .target
            .depth
            .as_ref()
            .expect("pipeline scene targets have depth");
        let pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &ctx.target.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color {
                        r: 0.2,
                        g: 0.4,
                        b: 0.6,
                        a: 1.0,
                    }),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.25),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        drop(pass);
        Ok(FeatureOutput::new(vec![encoder.finish()]))
    }
}

const PIPELINE: &str = r#"{
  "format": 1,
  "name": "test",
  "scene_format": "rgba8unorm",
  "targets": [{ "name": "half", "format": "rgba8unorm", "scale": 0.5 }],
  "buffers": [{ "name": "params", "values": [0.5, 0.0, 0.0, 0.0] }],
  "passes": [
    { "name": "invert", "inputs": ["scene"], "output": "half",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { let c = textureSample(scene, quasar_sampler, in.uv); return vec4<f32>(1.0 - c.rgb, 1.0); }" } },
    { "name": "final", "inputs": ["scene", "half", "depth"], "buffers": ["params"], "output": "output",
      "shader": { "path": "final.wgsl" } }
  ]
}"#;

const FINAL: &str = r#"
@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let a = textureSample(scene, quasar_sampler, in.uv).rgb;
    let b = textureSample(half, quasar_sampler, in.uv).rgb;
    let size = vec2<f32>(textureDimensions(depth));
    let d = textureLoad(depth, vec2<i32>(in.uv * size), 0);
    // Red channel marks the time input, blue the depth.
    let t = quasar.time.x;
    return vec4<f32>(mix(a, b, params.v[0].x).r + t, mix(a, b, params.v[0].x).g, d, 1.0);
}
"#;

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_data_pipeline_runs_after_the_composer_features() {
    let gpu = Gpu::headless().unwrap();
    let pipeline = DataPipeline::new(&gpu, PipelineDesc::from_json(PIPELINE).unwrap(), |file| {
        assert_eq!(file, "final.wgsl");
        Ok(FINAL.to_owned())
    })
    .unwrap();
    assert_eq!(pipeline.pass_names(), ["invert", "final"]);
    let mut composer = Composer::new();
    composer.add(0, Scene);
    composer.set_post(Some(Box::new(pipeline)));
    let target = OffscreenTarget::new(&gpu, 64, 32).unwrap();
    let snapshot = RenderSnapshot::new(0);
    let rgba = composer
        .render_offscreen(&gpu, &target, &snapshot)
        .unwrap()
        .rgba;
    let names: Vec<_> = composer
        .last_report()
        .features
        .iter()
        .map(|f| f.name.clone())
        .collect();
    assert_eq!(names, ["scene", "post"]);
    // Half scene, half inverted: 0.5 in r and g; blue is the depth.
    let left = pixel(&rgba, 64, 8, 16);
    let right = pixel(&rgba, 64, 56, 16);
    for p in [left, right] {
        assert!(
            (p[0] as i32 - 128).abs() <= 2 && (p[1] as i32 - 128).abs() <= 2,
            "{p:?}"
        );
    }
    for p in [left, right] {
        assert!((p[2] as i32 - 64).abs() <= 2, "{p:?}");
    }

    // Parameters and per-frame inputs drive the passes.
    let mut snapshot = RenderSnapshot::new(1);
    snapshot.insert(PostInputs {
        time: 0.25,
        ..PostInputs::default()
    });
    let rgba = composer
        .render_offscreen(&gpu, &target, &snapshot)
        .unwrap()
        .rgba;
    let p = pixel(&rgba, 64, 8, 16);
    assert!((p[0] as i32 - 191).abs() <= 2, "time shifts red: {p:?}");

    composer.set_post(None);
    let rgba = composer
        .render_offscreen(&gpu, &target, &RenderSnapshot::new(2))
        .unwrap()
        .rgba;
    assert_eq!(
        pixel(&rgba, 64, 8, 16)[2],
        153,
        "without the pipeline the scene draws directly"
    );
    composer.release(&gpu).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn parameters_change_and_bad_shaders_are_errors() {
    let gpu = Gpu::headless().unwrap();
    let load = |_: &str| Ok(FINAL.to_owned());
    let mut pipeline =
        DataPipeline::new(&gpu, PipelineDesc::from_json(PIPELINE).unwrap(), load).unwrap();
    let target = OffscreenTarget::new(&gpu, 32, 16).unwrap();
    let draw = |pipeline: &mut DataPipeline| {
        target
            .render(&gpu, |gpu, t| {
                let scene = pipeline.scene_target(gpu, t.width, t.height, t.format)?;
                let mut s = Scene;
                let out = s.prepare(&FeatureContext {
                    gpu,
                    target: &scene,
                    snapshot: &RenderSnapshot::new(0),
                    frame: 0,
                })?;
                let mut commands = out.commands;
                commands.push(pipeline.run(gpu, t)?);
                Ok(commands)
            })
            .unwrap()
            .rgba
    };
    let half = draw(&mut pipeline);
    pipeline
        .set_buffer(&gpu, "params", &[0.0, 0.0, 0.0, 0.0])
        .unwrap();
    let scene_only = draw(&mut pipeline);
    assert_ne!(half, scene_only);
    assert_eq!(
        pixel(&scene_only, 32, 4, 8)[1],
        102,
        "params.v[0].x = 0 shows the scene"
    );
    assert!(pipeline.set_buffer(&gpu, "params", &[1.0]).is_err());
    assert!(
        pipeline
            .set_buffer(&gpu, "nope", &[1.0, 0.0, 0.0, 0.0])
            .is_err()
    );

    let broken = PIPELINE.replace("1.0 - c.rgb", "1.0 - c.rgbz");
    assert!(DataPipeline::new(&gpu, PipelineDesc::from_json(&broken).unwrap(), load).is_err());
}

const SHADOWED: &str = r#"{
  "format": 1,
  "name": "shadowed",
  "scene_format": "rgba8unorm",
  "shadow": { "size": 64, "extent": 4.0, "depth": 10.0 },
  "gbuffers": [{ "name": "normal" }],
  "passes": [
    { "name": "final", "inputs": ["depth", "normal", "shadow"], "output": "output",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { let size = vec2<f32>(textureDimensions(depth)); let t = vec2<i32>(in.uv * size); let p = quasar_world(in.uv, textureLoad(depth, t, 0)); return vec4<f32>(quasar_shadow(p, 0.001), textureLoad(normal, t, 0).y, quasar.shadow.w, 1.0); }" } }
  ]
}"#;

/// Clears a colour view (optional) and a depth view.
fn clear(
    encoder: &mut CommandEncoder,
    color: Option<(&TextureView, Color)>,
    depth: Option<(&TextureView, f32)>,
) {
    let colors = [color.map(|(view, c)| RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: LoadOp::Clear(c),
            store: StoreOp::Store,
        },
    })];
    drop(encoder.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: if color.is_some() { &colors } else { &[] },
        depth_stencil_attachment: depth.map(|(view, d)| RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(Operations {
                load: LoadOp::Clear(d),
                store: StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn passes_read_the_sun_shadow_map_and_gbuffers() {
    let gpu = Gpu::headless().unwrap();
    let mut pipeline = DataPipeline::new(
        &gpu,
        PipelineDesc::from_json(SHADOWED).unwrap(),
        |_| unreachable!(),
    )
    .unwrap();
    let target = OffscreenTarget::new(&gpu, 32, 16).unwrap();
    // Straight-down sun over a camera at the origin; the scene's depth puts
    // every pixel within the map.
    pipeline.post_inputs.sun_direction = [0.0, 1.0, 0.0];
    let mut draw = |occluded: bool| {
        target
            .render(&gpu, |gpu, t| {
                let scene = pipeline.scene_target(gpu, t.width, t.height, t.format)?;
                let (normal, format) = pipeline.gbuffer("normal").expect("normal gbuffer");
                assert_eq!(format, TextureFormat::Rgba16Float);
                let map = pipeline.shadow_map(gpu)?.expect("shadow map");
                assert_eq!(map.size, 64);
                let mut encoder = gpu.encoder("test scene");
                let green = Color {
                    r: 0.0,
                    g: 1.0,
                    b: 0.0,
                    a: 1.0,
                };
                clear(
                    &mut encoder,
                    Some((&scene.color, Color::BLACK)),
                    Some((scene.depth.as_ref().unwrap(), 0.25)),
                );
                clear(&mut encoder, Some((&normal, green)), None);
                // Casters at depth 0 hide everything; none leave it lit.
                clear(
                    &mut encoder,
                    None,
                    Some((&map.view, if occluded { 0.0 } else { 1.0 })),
                );
                Ok(vec![encoder.finish(), pipeline.run(gpu, t)?])
            })
            .unwrap()
            .rgba
    };
    let lit = pixel(&draw(false), 32, 16, 8);
    let shadowed = pixel(&draw(true), 32, 16, 8);
    assert_eq!(lit, [255, 255, 255, 255], "lit, normal.y = 1, shadow on");
    assert_eq!(shadowed, [0, 255, 255, 255], "in shadow");
    assert!(pipeline.gbuffer("missing").is_none());
}
