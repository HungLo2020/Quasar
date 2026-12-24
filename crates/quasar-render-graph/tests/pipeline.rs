//! Data-defined pipelines on a GPU (`--include-ignored` on a Vulkan device).
use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget};
use quasar_render_graph::pipeline::{
    DataPipeline, ImageData, OptionValue, PackFiles, PipelineDesc, PostInputs,
};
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
    // On the graphics card, each pass of the pipeline is a step.
    assert_eq!(composer.last_report().gpu_steps, None);
    gpu.set_gpu_timestamps(true);
    composer.render_offscreen(&gpu, &target, &snapshot).unwrap();
    if let Some(steps) = composer.last_report().gpu_steps.as_ref() {
        let names = steps.get().unwrap().iter().map(|s| s.name.as_str());
        assert!(names.eq(["scene", "post: invert", "post: final"]));
    }
    gpu.set_gpu_timestamps(false);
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
                    steps: &Default::default(),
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

/// A pack with an image, options, a compute pass, multiple render targets,
/// a ping-pong accumulator, a mipmapped target and a conditional pass.
const PACK: &str = r#"{
  "format": 1,
  "name": "pack",
  "scene_format": "rgba8unorm",
  "images": [{ "name": "lut", "path": "lut.png" }],
  "options": [{ "name": "boost", "value": false }, { "name": "gain", "value": 0.5 }],
  "targets": [
    { "name": "noise", "format": "rgba8unorm", "size": [4, 4] },
    { "name": "a", "format": "rgba8unorm" },
    { "name": "b", "format": "rgba8unorm" },
    { "name": "acc", "format": "rgba16float", "ping_pong": true },
    { "name": "mip", "format": "rgba16float", "size": [8, 8], "mipmaps": true },
    { "name": "flag", "format": "rgba8unorm" }
  ],
  "passes": [
    { "name": "noise", "compute": {}, "inputs": ["lut"], "output": "noise",
      "shader": { "source": "@compute @workgroup_size(QUASAR_WORKGROUP_X, QUASAR_WORKGROUP_Y) fn cs(@builtin(global_invocation_id) id: vec3<u32>) { textureStore(noise_out, id.xy, textureLoad(lut, vec2<i32>(0, 0), 0)); }" } },
    { "name": "split", "inputs": ["noise"], "outputs": ["a", "b"],
      "shader": { "source": "struct Out { @location(0) a: vec4<f32>, @location(1) b: vec4<f32> }; @fragment fn fs(in: QuasarVertex) -> Out { return Out(textureSample(noise, quasar_point_sampler, in.uv), vec4<f32>(gain, 0.0, 0.0, 1.0)); }" } },
    { "name": "accumulate", "inputs": ["acc"], "output": "acc",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return textureSample(acc, quasar_sampler, in.uv) + vec4<f32>(0.25); }" } },
    { "name": "checker", "output": "mip",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return vec4<f32>(select(0.0, 1.0, in.uv.x < 0.5)); }" } },
    { "name": "boosted", "condition": "boost", "output": "flag",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return vec4<f32>(select(0.0, 1.0, boost)); }" } },
    { "name": "final", "inputs": ["a", "b", "acc", "mip", "flag"], "output": "output",
      "shader": { "source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { let m = textureSampleLevel(mip, quasar_point_sampler, in.uv, 3.0).r; return vec4<f32>(textureSample(acc, quasar_sampler, in.uv).r, textureSample(b, quasar_sampler, in.uv).r, m, 0.5 * textureSample(flag, quasar_sampler, in.uv).r + 0.5 * textureSample(a, quasar_sampler, in.uv).g); }" } }
  ]
}"#;

struct Files;
impl PackFiles for Files {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        panic!("no shader files: {path}")
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        assert_eq!(path, "lut.png");
        Ok(ImageData {
            width: 2,
            height: 1,
            rgba: vec![0, 255, 0, 255, 255, 0, 0, 255],
        })
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn packs_use_compute_mrt_ping_pong_mipmaps_images_and_options() {
    let gpu = Gpu::headless().unwrap();
    let mut pipeline =
        DataPipeline::with_files(&gpu, PipelineDesc::from_json(PACK).unwrap(), &Files).unwrap();
    assert_eq!(
        pipeline.enabled_passes(),
        ["noise", "split", "accumulate", "checker", "final"]
    );
    let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
    let frame = |pipeline: &mut DataPipeline| {
        let rgba = target
            .render(&gpu, |gpu, t| {
                pipeline.scene_target(gpu, t.width, t.height, t.format)?;
                Ok(vec![pipeline.run(gpu, t)?])
            })
            .unwrap()
            .rgba;
        pixel(&rgba, 16, 8, 8)
    };
    let near = |got: [u8; 4], want: [u8; 4]| {
        assert!(
            got.iter()
                .zip(want)
                .all(|(g, w)| (*g as i32 - w as i32).abs() <= 2),
            "{got:?} != {want:?}"
        );
    };
    // acc 0.25; gain 0.5 through the second render target; the mip
    // chain's last level averages the checker to 0.5; the image's green
    // reached the frame through the compute pass and the first target.
    near(frame(&mut pipeline), [64, 128, 128, 128]);
    // The accumulator keeps last frame's result.
    near(frame(&mut pipeline), [128, 128, 128, 128]);
    // Options: the conditional pass runs, and constants recompile.
    pipeline
        .set_option("boost", OptionValue::Bool(true))
        .unwrap();
    pipeline
        .set_option("gain", OptionValue::Number(1.0))
        .unwrap();
    assert!(
        pipeline
            .set_option("gain", OptionValue::Bool(true))
            .is_err()
    );
    assert!(
        pipeline
            .set_option("nope", OptionValue::Bool(true))
            .is_err()
    );
    assert_eq!(pipeline.enabled_passes().len(), 6);
    near(frame(&mut pipeline), [191, 255, 128, 255]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn geometry_programs_come_with_their_gbuffers() {
    let gpu = Gpu::headless().unwrap();
    let desc = r#"{"format":1,"name":"p",
        "gbuffers":[{"name":"normal"},{"name":"material","format":"rgba8unorm"}],
        "options":[{"name":"waving","value":true}],
        "programs":[{"kind":"terrain_solid","outputs":["material","normal"],"shader":{"source":"// terrain"}}],
        "passes":[{"name":"f","inputs":["scene"],"output":"output","shader":{"source":"@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return textureSample(scene, quasar_sampler, in.uv); }"}}]}"#;
    let mut pipeline = DataPipeline::new(
        &gpu,
        PipelineDesc::from_json(desc).unwrap(),
        |_| unreachable!(),
    )
    .unwrap();
    assert!(
        pipeline.geometry_program("terrain_solid").is_none(),
        "no G-buffers before scene_target"
    );
    pipeline
        .scene_target(&gpu, 8, 8, TextureFormat::Rgba8Unorm)
        .unwrap();
    let program = pipeline.geometry_program("terrain_solid").unwrap();
    let names: Vec<_> = program
        .outputs
        .iter()
        .map(|o| (o.0.as_str(), o.2))
        .collect();
    assert_eq!(
        names,
        [
            ("material", TextureFormat::Rgba8Unorm),
            ("normal", TextureFormat::Rgba16Float)
        ]
    );
    assert!(program.source.starts_with("const waving: bool = true;"));
    assert!(program.source.ends_with("// terrain"));
    assert!(pipeline.geometry_program("entities").is_none());
    assert_eq!(pipeline.program_kinds(), ["terrain_solid"]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mistakes_in_a_pack_show_before_anything_is_drawn() {
    let gpu = Gpu::headless().unwrap();
    let load = |_: &str| -> GraphicsResult<String> { unreachable!("no files") };
    let pack = |first: &str| {
        let text = format!(
            r#"{{"format":1,"name":"p","targets":[{{"name":"t"}}],"passes":[{first},
            {{"name":"last","inputs":["scene"],"output":"output","shader":{{"source":
            "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {{ return textureSample(scene, quasar_sampler, in.uv); }}"}}}}]}}"#
        );
        DataPipeline::new(&gpu, PipelineDesc::from_json(&text).unwrap(), load)
    };
    let many = r#"{"name":"many","compute":{"groups":[70000,1,1]},"output":"t","shader":{"source":
        "@compute @workgroup_size(1) fn cs() {}"}}"#;
    let e = pack(many).err().expect("too many").to_string();
    assert!(e.contains("work groups"), "{e}");
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    for (stage, shader) in [
        ("without fs", r#""shader":{"source":"fn nothing() {}"}"#),
        (
            "another kind of output",
            r#""shader":{"source":"@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<u32> { return vec4<u32>(1u); }"}"#,
        ),
        (
            "without cs",
            r#""compute":{},"shader":{"source":"fn nothing() {}"}"#,
        ),
    ] {
        let mut pipeline = pack(&format!(r#"{{"name":"bad","output":"t",{shader}}}"#)).unwrap();
        let e = pipeline
            .prepare(&gpu, &target.target().info())
            .expect_err(stage);
        assert!(e.to_string().contains("pass bad"), "{stage}: {e}");
    }
}
