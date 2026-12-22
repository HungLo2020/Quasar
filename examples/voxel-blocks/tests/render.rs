//! Golden images of the voxel fixture (`--include-ignored` on a Vulkan
//! device). Bless new goldens with `QUASAR_BLESS=1`.
//!
//! Terrain is retained on the GPU: geometry uploads once and frames without
//! edits upload nothing. The GPU-culled (multi-draw indirect) path and the
//! CPU direct-draw fallback must draw the same image, which must match the
//! golden. Far terrain fills the ground beyond the loaded area.
use quasar_components::ShaderPack;
use quasar_ecs::prelude::With;
use quasar_frame::{Gpu, Image};
use quasar_math::{IVec3, Vec3};
use quasar_render_graph::pipeline::DataPipeline;
use quasar_render_graph::standard::{VoxelDrawStats, VoxelDrawing};
use quasar_systems::voxel::{VoxelWorld, Voxels};
use quasar_test::image::{GoldenImage, RgbaImage, Tolerance};
use quasar_voxel::EditBatch;
use std::path::PathBuf;
use voxel_blocks::game::VoxelBlocks;
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;

const SIZE: (u32, u32) = (320, 180);
const PIXELS: usize = (SIZE.0 * SIZE.1) as usize;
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

/// The game with a player that hovers over the hills, ready to draw.
fn game(settings: Settings, pitch: f32) -> Session {
    let mut game = watched(Settings {
        seed: 0x5eed,
        workers: 2,
        ..settings
    });
    game.move_player(|player, at| {
        player.flying = true;
        player.yaw = 0.9;
        player.pitch = pitch;
        *at = Vec3::new(8.5, 52.0, 8.5);
    });
    game.start_drawing(SIZE).unwrap();
    game
}

fn watched(settings: Settings) -> Session {
    let game = VoxelBlocks::new(settings).unwrap().without_hud();
    Session::new(game).unwrap()
}

fn radius(radius: i32) -> Settings {
    Settings {
        radius,
        ..Settings::default()
    }
}

fn blocks(game: &mut Session, change: impl Fn(&mut VoxelWorld)) {
    let world = game.app.world_mut();
    let mut worlds = world.query_filtered::<&mut VoxelWorld, With<Voxels>>();
    change(&mut worlds.single_mut(world).unwrap());
}

fn draw(game: &mut Session) -> (Vec<u8>, VoxelDrawStats) {
    let (Image { rgba, .. }, stats) = game.picture().unwrap();
    (rgba, stats)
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
    for on_cpu in [false, true] {
        let mut game = game(radius(3), -0.6);
        VoxelDrawing::of(game.app.world_mut()).set_cpu_culling(on_cpu);
        let (first, stats) = draw(&mut game);
        let meshed = game.stats().meshed;
        assert!(meshed > 0 && stats.uploaded_chunks >= meshed);
        // Retained: nothing changes, nothing uploads, same pixels.
        let (second, stats) = draw(&mut game);
        assert_eq!((stats.uploaded_chunks, stats.uploaded_bytes), (0, 0));
        assert!(first == second);
        let pass = stats.pass;
        if on_cpu {
            assert!(pass.direct_draws > 0 && pass.indirect_batches == 0);
        } else {
            assert!(pass.indirect_batches > 0 && pass.direct_draws == 0);
        }
        images.push(second);

        // One edit uploads only the chunks it touches.
        let mut batch = EditBatch::new();
        let cell = IVec3::new(20, game.rules.terrain.height(20, 20), 20);
        batch.set(game.rules.ch.block, cell, game.rules.content.blocks.lamp);
        game.apply(&batch);
        let uploaded = draw(&mut game).1.uploaded_chunks;
        assert!(
            (1..=7).contains(&uploaded),
            "the edit uploaded {uploaded} chunks"
        );
        game.stop_drawing().unwrap();
    }
    assert!(
        images[0] == images[1],
        "the pictures culled by the GPU and the CPU differ"
    );
    check("retained_terrain", images.remove(0));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn far_terrain_fills_the_ground_beyond_the_loaded_area() {
    let sky = |rgba: &[u8]| {
        rgba.chunks(4)
            .filter(|p| p[2] > 200 && p[2] > p[0] + 40)
            .count()
    };
    let mut near = game(radius(2), -0.32);
    let (without, _) = draw(&mut near);

    blocks(&mut near, |world| world.far = 4);
    let (with, stats) = draw(&mut near);
    let far = stats.far;
    assert!(far.tiles > 20 && far.pending == 0, "{far:?}");
    // Distant hills cover sky that the loaded area alone leaves empty.
    assert!(
        sky(&with) + PIXELS / 50 < sky(&without),
        "far terrain covers too little: {} vs {} sky pixels",
        sky(&with),
        sky(&without)
    );
    check("far_terrain", with.clone());
    // Without it again, the picture is what it was.
    blocks(&mut near, |world| world.far = 0);
    assert!(draw(&mut near).0 == without);
    near.stop_drawing().unwrap();

    // Layered columns draw the same ground plus tree crowns.
    let mut layered = game(
        Settings {
            far_levels: 4,
            far_layered: true,
            ..radius(2)
        },
        -0.32,
    );
    let (crowns, stats) = draw(&mut layered);
    assert_eq!(stats.far.tiles, far.tiles, "same tile selection");
    assert!(crowns != with, "crowns show");
    assert!(
        sky(&crowns) <= sky(&with) + PIXELS / 500,
        "layered far terrain covers as much as the heightfield"
    );
    layered.stop_drawing().unwrap();
}

fn pack(name: &str) -> PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    root.join(format!("assets/pipelines/{name}/pipeline.json"))
}

/// Draws with the shader pack `name`, and with one number of its buffer
/// changed. Returns the pictures without it, with it and with the change,
/// and checks that both can be undone.
fn with_pack(name: &str, pitch: f32, buffer: &str, change: &[(usize, f32)]) -> [Vec<u8>; 3] {
    let gpu = Gpu::headless().unwrap();
    let pipeline = DataPipeline::load(&gpu, &pack(name)).unwrap();
    let mut values = pipeline.desc().buffers[0].values.clone();
    drop(pipeline);
    let mut game = game(
        Settings {
            far_levels: 3,
            pipeline: Some(pack(name)),
            ..radius(3)
        },
        pitch,
    );
    let mut set = |change: &dyn Fn(&mut ShaderPack)| {
        let world = game.app.world_mut();
        let mut packs = world.query::<&mut ShaderPack>();
        change(&mut packs.single_mut(world).unwrap());
        draw(&mut game).0
    };
    let packed = set(&|_| {});
    assert!(set(&|_| {}) == packed, "the same frame twice");
    let plain = set(&|pack| pack.enabled = false);
    // Its numbers can change while it runs.
    for (i, value) in change {
        values[*i] = *value;
    }
    let changed = set(&|pack| {
        pack.enabled = true;
        pack.buffers.insert(buffer.into(), values.clone());
    });
    assert!(set(&|pack| pack.buffers.clear()) == packed, "undone");
    game.stop_drawing().unwrap();
    [plain, packed, changed]
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_dusk_shader_pack_redraws_the_world_through_data_defined_passes() {
    // No haze and no glow.
    let [plain, dusk, clear] = with_pack("dusk", -0.2, "look", &[(3, 0.0), (7, 0.0)]);
    let changed = plain
        .chunks(4)
        .zip(dusk.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > PIXELS / 2,
        "the pack changed only {changed} pixels"
    );
    assert!(clear != dusk);
    check("shader_pack", dusk);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_sunlit_shader_pack_casts_sun_shadows_through_a_normal_gbuffer() {
    // Shadows without any strength.
    let [plain, sunlit, unshadowed] = with_pack("sunlit", -0.45, "sunlight", &[(3, 0.0)]);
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
        shadowed > PIXELS / 25,
        "only {shadowed} pixels are in shadow"
    );
    assert!(
        darker(&unshadowed) * 20 < shadowed,
        "without shadow strength {} pixels still darken",
        darker(&unshadowed)
    );
    check("sunlit_pack", sunlit);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_showcase_garden_glows_in_coloured_light_at_night() {
    let mut game = watched(Settings {
        showcase: true,
        night: true,
        seed: 0xb10c,
        workers: 2,
        ..radius(3)
    });
    // Build the garden and let its spring run.
    for _ in 0..300 {
        game.update(voxel_blocks::world::Input::default());
    }
    game.start_drawing(SIZE).unwrap();
    let (image, _) = draw(&mut game);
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
    game.stop_drawing().unwrap();
}
