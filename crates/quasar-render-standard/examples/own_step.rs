//! A game swaps one step of the standard renderer for a shader of its own:
//! the last one, `looks`, becomes a comic with ink lines and few colours.
//! Everything else is drawn as always.
//!
//! ```sh
//! cargo run -p quasar-render-standard --example own_step -- comic.png
//! ```
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_frame::{Gpu, GraphicsResult, Image, RenderTarget, TargetInfo};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::RenderSnapshot;
use quasar_render_graph::pipeline::{DataPipeline, PipelineDesc};
use quasar_render_standard::{
    StandardPart, StandardParts, StandardRenderPlugin, Step, StepContext, screenshot,
};
use quasar_runtime::prelude::*;

const PIPELINE: &str = r#"{
  "format": 1, "name": "comic",
  "passes": [
    { "name": "comic", "inputs": ["scene", "depth"], "output": "output",
      "shader": { "path": "comic.wgsl" } }
  ]
}"#;

const COMIC: &str = r"
fn depth_at(pixel: vec2<i32>) -> f32 {
    let last = vec2<i32>(textureDimensions(depth)) - 1;
    return 1.0 / max(1.0 - textureLoad(depth, clamp(pixel, vec2<i32>(0), last), 0), 0.0001);
}

@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let color = textureLoad(scene, pixel, 0).rgb;
    let bright = max(max(color.r, color.g), color.b);
    let steps = ceil(bright * 4.0) / 4.0;
    // Ink where the ground behind is much further away.
    let here = depth_at(pixel);
    var edge = 0.0;
    for (var i = 0; i < 4; i++) {
        let aside = array(vec2(2, 0), vec2(-2, 0), vec2(0, 2), vec2(0, -2))[i];
        edge = max(edge, (depth_at(pixel + aside) - here) / here);
    }
    let ink = 1.0 - smoothstep(0.05, 0.1, edge);
    return vec4(color / max(bright, 0.001) * steps * ink, 1.0);
}
";

struct Comic(DataPipeline);

impl StandardPart for Comic {
    fn name(&self) -> &str {
        "comic"
    }

    /// The frame is drawn in here, so that the shader can read it.
    fn scene_target(
        &mut self,
        gpu: &Gpu,
        _: &RenderSnapshot<'_>,
        output: &TargetInfo,
    ) -> GraphicsResult<Option<RenderTarget>> {
        let (width, height) = output.size();
        let target = self.0.scene_target(gpu, width, height, output.format)?;
        Ok(Some(target))
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Post {
            let commands = self.0.run(ctx.gpu, ctx.output)?;
            ctx.submit(commands);
        }
        Ok(())
    }
}

fn comic(gpu: &Gpu) -> GraphicsResult<Box<dyn StandardPart>> {
    let pipeline = PipelineDesc::from_json(PIPELINE)?;
    let pipeline = DataPipeline::new(gpu, pipeline, |_| Ok(COMIC.to_owned()))?;
    Ok(Box::new(Comic(pipeline)))
}

fn scene(mut commands: Commands) {
    commands.spawn((
        Camera {
            clear_color: [0.5, 0.75, 0.95, 1.0],
            ..Camera::default()
        },
        Transform::from_xyz(3.0, 3.0, 7.0)
            .with_rotation(Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.38)),
    ));
    commands.spawn((
        Light {
            kind: LightKind::Directional,
            ..Light::default()
        },
        Transform::default()
            .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9)),
    ));
    let mut shape = |shape, color, at, scale| {
        let mesh = Mesh {
            shape,
            color,
            ..Mesh::default()
        };
        commands.spawn((mesh, Transform::from_translation(at).with_scale(scale)));
    };
    shape(
        Shape::Plane,
        [0.4, 0.7, 0.35, 1.0],
        Vec3::NEG_Y,
        Vec3::splat(20.0),
    );
    shape(
        Shape::Cube,
        [0.9, 0.35, 0.25, 1.0],
        Vec3::NEG_X * 1.5,
        Vec3::splat(2.0),
    );
    shape(
        Shape::Sphere,
        [0.95, 0.8, 0.3, 1.0],
        Vec3::X * 1.5,
        Vec3::splat(2.0),
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::args().nth(1).unwrap_or("comic.png".into());
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()))
        .add_systems(Startup, scene);
    // The name of one of Quasar's own parts: this one takes its place.
    StandardParts::of(app.world_mut()).add(100, "looks", comic);
    app.startup();
    let size = (960, 540);
    let picture = screenshot(&mut app, size)?;
    Image::new(size.0, size.1, picture)?.write_png(&file)?;
    println!("wrote {file}");
    Ok(())
}
