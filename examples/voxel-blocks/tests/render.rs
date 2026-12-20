//! Golden images of the voxel fixture (`--include-ignored` on a Vulkan
//! device). Bless new goldens with `QUASAR_BLESS=1`.
//!
//! Terrain is retained on the GPU: geometry uploads once and frames without
//! edits upload nothing. The GPU-culled (multi-draw indirect) path and the
//! CPU direct-draw fallback must draw the same image, which must match the
//! golden. Far terrain fills the ground beyond the loaded area.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{IVec3, Vec3};
use quasar_render_voxel::{CullMode, VoxelRendererConfig};
use quasar_test::image::{GoldenImage, RgbaImage, Tolerance};
use quasar_voxel::EditBatch;
use voxel_blocks::render::Graphics;
use voxel_blocks::world::BlockWorld;

const SIZE: (u32, u32) = (320, 180);
/// Small rasterization differences between drivers are allowed; real
/// regressions change far more.
const TOLERANCE: Tolerance = Tolerance {
    channel: 24,
    max_differing: 0.02,
};

fn golden(name: &str) -> GoldenImage {
    GoldenImage::new(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"),
        name,
        TOLERANCE,
    )
}

fn world(radius: i32, pitch: f32) -> BlockWorld {
    let mut world = BlockWorld::new(0x5eed, radius, 2);
    world.sync_meshing = true;
    world.settle();
    world.player.flying = true;
    world.player.position = Vec3::new(8.5, 52.0, 8.5);
    world.player.yaw = 0.9;
    world.player.pitch = pitch;
    world
}

fn frame(
    gpu: &Gpu,
    graphics: &mut Graphics,
    target: &OffscreenTarget,
    world: &mut BlockWorld,
) -> Vec<u8> {
    let rgba = target
        .render(gpu, |gpu, t| graphics.commands(gpu, t, world, false))
        .unwrap()
        .rgba;
    graphics.submitted(gpu);
    rgba
}

fn check(name: &str, rgba: Vec<u8>) {
    let image = RgbaImage::new(SIZE.0, SIZE.1, rgba);
    let diff = golden(name).check(&image).unwrap();
    assert!(diff.passes(TOLERANCE), "{name}: {diff}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn retained_terrain_matches_the_golden_on_gpu_culling_and_the_fallback() {
    let mut images = Vec::new();
    for cull in [CullMode::Auto, CullMode::Cpu] {
        let mut world = world(3, -0.6);
        let gpu = Gpu::headless().unwrap();
        let mut graphics = Graphics::with_config(
            &gpu,
            VoxelRendererConfig {
                cull,
                ..VoxelRendererConfig::default()
            },
        )
        .unwrap();
        if cull == CullMode::Cpu {
            assert!(!graphics.uses_gpu_culling());
        }
        let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
        let first = frame(&gpu, &mut graphics, &target, &mut world);
        let meshed = world.stats.meshed;
        // Settling remeshes some chunks, so the first sync uploads at least
        // every meshed chunk once.
        assert!(meshed > 0 && graphics.sync_stats.uploaded_chunks >= meshed);
        // Retained: nothing changes, nothing uploads, same pixels.
        let second = frame(&gpu, &mut graphics, &target, &mut world);
        assert_eq!(graphics.sync_stats.uploaded_chunks, 0);
        assert_eq!(graphics.sync_stats.uploaded_bytes, 0);
        assert_eq!(first, second);
        let stats = graphics.voxel_stats;
        if graphics.uses_gpu_culling() {
            assert!(stats.indirect_batches > 0 && stats.direct_draws == 0);
        } else {
            assert!(stats.direct_draws > 0 && stats.indirect_batches == 0);
        }
        images.push((graphics.uses_gpu_culling(), second));

        // One edit re-uploads only the chunks it touches.
        let mut batch = EditBatch::new();
        let cell = IVec3::new(20, world.terrain.height(20, 20), 20);
        batch.set(world.ch.block, cell, world.content.blocks.lamp);
        world.apply(&batch);
        world.update(Default::default());
        frame(&gpu, &mut graphics, &target, &mut world);
        let uploaded = graphics.sync_stats.uploaded_chunks;
        assert!(
            (1..=7).contains(&uploaded),
            "edit re-uploaded {uploaded} chunks"
        );

        target.release(&gpu).unwrap();
        graphics.release(&gpu).unwrap();
        gpu.wait().unwrap();
    }
    assert!(
        images[0].0,
        "the default path culls on the GPU on this device"
    );
    assert!(!images[1].0);
    assert!(
        images[0].1 == images[1].1,
        "GPU-culled and fallback images differ"
    );
    check("retained_terrain", images.remove(0).1);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn far_terrain_fills_the_ground_beyond_the_loaded_area() {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let sky = |rgba: &[u8]| {
        rgba.chunks(4)
            .filter(|p| p[2] > 200 && p[2] > p[0] + 40)
            .count()
    };
    let mut near_world = world(2, -0.32);
    let mut near = Graphics::new(&gpu).unwrap();
    let without = frame(&gpu, &mut near, &target, &mut near_world);
    near.release(&gpu).unwrap();

    let mut world = world(2, -0.32);
    let mut graphics = Graphics::new(&gpu).unwrap();
    graphics.set_far_levels(4);
    while graphics.update_far(&gpu, &world).unwrap() > 0 {}
    let stats = graphics.far_stats;
    assert!(stats.tiles > 20 && stats.pending == 0, "{stats:?}");
    let with = frame(&gpu, &mut graphics, &target, &mut world);
    // Distant hills cover sky that the loaded area alone leaves empty.
    assert!(
        sky(&with) + ((SIZE.0 * SIZE.1 / 50) as usize) < sky(&without),
        "far terrain covers too little: {} vs {} sky pixels",
        sky(&with),
        sky(&without)
    );
    // Removing far terrain restores the near-only image.
    graphics.set_far_levels(0);
    let restored = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(
        restored == without,
        "near-only image changed after removing far terrain"
    );
    check("far_terrain", with.clone());

    // Layered columns draw the same ground plus tree crowns, and clear the
    // same way.
    graphics.far_layered = true;
    graphics.set_far_levels(4);
    while graphics.update_far(&gpu, &world).unwrap() > 0 {}
    let layered_stats = graphics.far_stats;
    assert_eq!(layered_stats.tiles, stats.tiles, "same tile selection");
    assert!(
        layered_stats.quads > stats.quads,
        "crowns add faces: {layered_stats:?} vs {stats:?}"
    );
    let layered = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(
        sky(&layered) <= sky(&with) + (SIZE.0 * SIZE.1 / 500) as usize,
        "layered far terrain covers as much as the heightfield"
    );
    graphics.set_far_levels(0);
    let restored = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(restored == without, "layered far slices all removed");
    target.release(&gpu).unwrap();
    graphics.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_dusk_shader_pack_redraws_the_world_through_data_defined_passes() {
    use quasar_render_graph::pipeline::DataPipeline;
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut world = world(3, -0.2);
    let mut graphics = Graphics::new(&gpu).unwrap();
    graphics.set_far_levels(3);
    while graphics.update_far(&gpu, &world).unwrap() > 0 {}
    let plain = frame(&gpu, &mut graphics, &target, &mut world);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/pipelines/dusk/pipeline.json"
    );
    let pipeline = DataPipeline::load(&gpu, std::path::Path::new(path)).unwrap();
    assert_eq!(
        pipeline.pass_names(),
        ["composite", "bright", "blur", "final"]
    );
    graphics.set_pipeline(Some(pipeline));
    let dusk = frame(&gpu, &mut graphics, &target, &mut world);
    let changed = plain
        .chunks(4)
        .zip(dusk.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > (SIZE.0 * SIZE.1 / 2) as usize,
        "the pack changed only {changed} pixels"
    );
    // Parameters are live: no haze and no glow changes the image.
    let look = graphics.pipeline_mut().unwrap();
    let mut values = look.desc().buffers[0].values.clone();
    values[3] = 0.0;
    values[7] = 0.0;
    look.set_buffer(&gpu, "look", &values).unwrap();
    let clear = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(clear != dusk);
    values[3] = 0.005;
    values[7] = 0.6;
    graphics
        .pipeline_mut()
        .unwrap()
        .set_buffer(&gpu, "look", &values)
        .unwrap();
    let again = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(again == dusk, "restored parameters draw the same frame");
    check("shader_pack", dusk);
    target.release(&gpu).unwrap();
    graphics.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_sunlit_shader_pack_casts_sun_shadows_through_a_normal_gbuffer() {
    use quasar_render_graph::pipeline::DataPipeline;
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut world = world(3, -0.45);
    let mut graphics = Graphics::new(&gpu).unwrap();
    graphics.set_far_levels(3);
    while graphics.update_far(&gpu, &world).unwrap() > 0 {}
    let plain = frame(&gpu, &mut graphics, &target, &mut world);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/pipelines/sunlit/pipeline.json"
    );
    let pipeline = DataPipeline::load(&gpu, std::path::Path::new(path)).unwrap();
    assert_eq!(pipeline.pass_names(), ["light", "final"]);
    assert!(pipeline.desc().shadow.is_some());
    graphics.set_pipeline(Some(pipeline));
    let sunlit = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(
        frame(&gpu, &mut graphics, &target, &mut world) == sunlit,
        "the same frame draws the same shadows"
    );
    let luma = |p: &[u8]| p[0] as i32 * 3 + p[1] as i32 * 6 + p[2] as i32;
    let darker = |image: &[u8]| {
        plain
            .chunks(4)
            .zip(image.chunks(4))
            .filter(|(a, b)| luma(b) + 300 < luma(a))
            .count()
    };
    // Shadowed ground and faces turned from the sun darken; the grade alone
    // barely changes brightness.
    let shadowed = darker(&sunlit);
    assert!(
        shadowed > (SIZE.0 * SIZE.1 / 25) as usize,
        "only {shadowed} pixels are in shadow"
    );
    let pack = graphics.pipeline_mut().unwrap();
    let mut values = pack.desc().buffers[0].values.clone();
    values[3] = 0.0;
    pack.set_buffer(&gpu, "sunlight", &values).unwrap();
    let unshadowed = frame(&gpu, &mut graphics, &target, &mut world);
    assert!(
        darker(&unshadowed) * 20 < shadowed,
        "without shadow strength {} pixels still darken",
        darker(&unshadowed)
    );
    values[3] = 0.6;
    graphics
        .pipeline_mut()
        .unwrap()
        .set_buffer(&gpu, "sunlight", &values)
        .unwrap();
    assert!(frame(&gpu, &mut graphics, &target, &mut world) == sunlit);
    check("sunlit_pack", sunlit);
    target.release(&gpu).unwrap();
    graphics.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_showcase_garden_glows_in_coloured_light_at_night() {
    let content = voxel_blocks::content::Content::new().with_showcase(true);
    let mut world = BlockWorld::with_content(content, 0xb10c, 3, 2);
    world.sync_meshing = true;
    world.settle();
    // Build the garden and let its spring run.
    for _ in 0..300 {
        world.update(voxel_blocks::world::Input::default());
    }
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut graphics = Graphics::with_options(&gpu, VoxelRendererConfig::default(), true).unwrap();
    graphics.night = true;
    let image = frame(&gpu, &mut graphics, &target, &mut world);
    // Pixels lit clearly red, green and blue by the lamps (and the lamps).
    let tinted = |channel: usize| {
        image
            .chunks(4)
            .filter(|p| {
                let others = (0..3)
                    .filter(|&c| c != channel)
                    .map(|c| p[c])
                    .max()
                    .unwrap();
                p[channel] > 60 && p[channel] > others.saturating_add(40)
            })
            .count()
    };
    for (channel, name) in [(0, "red"), (1, "green"), (2, "blue")] {
        assert!(
            tinted(channel) > 40,
            "{name} light: {} pixels",
            tinted(channel)
        );
    }
    check("showcase_night", image);
    target.release(&gpu).unwrap();
    graphics.release(&gpu).unwrap();
    gpu.wait().unwrap();
}
