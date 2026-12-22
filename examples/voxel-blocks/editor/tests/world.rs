//! The whole block world opens, is edited and plays in the editor, and what
//! was built is in the game that runs without it.
use quasar::editor::gui::ViewportContent;
use quasar::editor::{ActionRequest, Editor};
use quasar::math::IVec3;
use quasar::systems::voxel::Voxels;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use voxel_blocks::game::{self, VoxelBlocks};
use voxel_blocks::settings::Settings;

fn act(e: &mut Editor, action: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(action, args.clone()))
        .unwrap_or_else(|err| panic!("{action} {args}: {err}"))
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for file in std::fs::read_dir(from).unwrap() {
        let (file, to) = (file.unwrap().path(), to.to_owned());
        let to = to.join(file.file_name().unwrap());
        if file.is_dir() {
            copy_folder(&file, &to);
        } else {
            std::fs::copy(&file, &to).unwrap();
        }
    }
}

/// A copy of the project, so that nothing in the real one changes.
struct Copy {
    dir: tempfile::TempDir,
}

impl Copy {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for file in ["quasar.toml", "scenes/main.scene.json"] {
            let to = dir.path().join(file);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(from.join(file), to).unwrap();
        }
        copy_folder(&from.join("assets"), &dir.path().join("assets"));
        Self { dir }
    }

    /// The game as it is in the copy.
    fn game(&self) -> VoxelBlocks {
        let settings = Settings {
            assets: self.dir.path().join("assets"),
            scene: Some(self.scene()),
            ..Settings::default()
        };
        VoxelBlocks::new(settings).unwrap()
    }

    fn scene(&self) -> PathBuf {
        self.dir.path().join("scenes/main.scene.json")
    }

    fn editor(&self) -> (Editor, ViewportContent) {
        let mut context = quasar::editor::game_context(self.game()).unwrap();
        context.project = Some(quasar::editor::project::Project::load(self.dir.path()).unwrap());
        let scene = quasar::editor::cli::load_or_new(&self.scene()).unwrap();
        let editor = context.editor(scene, Some(self.scene())).unwrap();
        (editor, context.viewport())
    }
}

#[test]
fn what_is_built_in_the_editor_is_in_the_game() {
    let copy = Copy::new();
    let (mut e, _) = copy.editor();
    let opened = act(&mut e, "voxel.open", json!({}));
    assert!(
        opened["blocks"]
            .as_array()
            .unwrap()
            .contains(&json!("planks"))
    );
    // The game's own hills are there: find the ground.
    let down = json!({"origin": [20.5, 79, 20.5], "direction": [0, -1, 0]});
    let ground = act(&mut e, "voxel.inspect", down);
    let y = ground["cell"][1].as_i64().unwrap();
    assert!(y > 10, "{ground}");
    let floor = json!({"from": [18, y + 1, 18], "to": [22, y + 1, 22], "block": "planks"});
    act(&mut e, "voxel.fill", floor);
    act(
        &mut e,
        "voxel.place",
        json!({"cell": [20, y + 2, 20], "block": "lamp"}),
    );

    // Play has it before it is saved, and the rules of the game run on it.
    act(&mut e, "play", json!({}));
    let mut lamp = Value::Null;
    for _ in 0..1000 {
        act(&mut e, "step", json!({"ticks": 1}));
        lamp = act(&mut e, "voxel.inspect", json!({"cell": [20, y + 2, 20]}));
        if lamp["chunk"]["state"] == "loaded" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(lamp["block"], "lamp", "{lamp}");
    act(&mut e, "stop", json!({}));

    act(&mut e, "scene.save", json!({}));
    act(&mut e, "doc.save", json!({}));
    let mut app = copy.game().unseen().app().unwrap();
    game::load(&mut app);
    let mut found = app.world_mut().query::<&Voxels>();
    let voxels = found.single(app.world()).unwrap();
    assert_eq!(voxels.name(IVec3::new(20, y as i32 + 2, 20)), "lamp");
    assert_eq!(voxels.name(IVec3::new(18, y as i32 + 1, 22)), "planks");
}

/// The picture of the editor has the ground, all of it loaded, and a hill
/// that was sculpted just before.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_viewport_draws_the_world_with_its_changes() {
    let copy = Copy::new();
    let (mut e, content) = copy.editor();
    act(&mut e, "voxel.open", json!({}));
    let camera = json!({"mode": "three_d", "target": [8.0, 34.0, 8.0], "yaw": 0.7, "pitch": 0.6, "distance": 60.0});
    act(&mut e, "camera.set", json!({ "camera": camera }));
    let wooden = |e: &Editor, name: &str| {
        let file = copy.dir.path().join(name);
        quasar::editor::gui::workbench_screenshot(e, (1280, 800), &file, &content).unwrap();
        if let Some(dir) = std::env::var_os("QUASAR_TOUR_DIR") {
            std::fs::copy(&file, Path::new(&dir).join(name)).unwrap();
        }
        let file = std::io::BufReader::new(std::fs::File::open(&file).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut pixels).unwrap();
        let (cells, _) = pixels.as_chunks::<4>();
        let green = |p: &&[u8; 4]| {
            p[1] > 70 && p[1] > p[0].saturating_add(15) && p[1] > p[2].saturating_add(30)
        };
        let brown = |p: &&[u8; 4]| {
            p[0] > 110 && p[0] > p[2].saturating_add(50) && p[0] > p[1].saturating_add(20)
        };
        (
            cells.iter().filter(green).count(),
            cells.iter().filter(brown).count(),
        )
    };
    let (green, before) = wooden(&e, "voxel-world.png");
    assert!(green > 50_000, "{green} pixels of grass");
    let ball = json!({"center": [8, 44, 8], "radius": 9, "mode": "add", "block": "planks"});
    act(&mut e, "voxel.sculpt", ball);
    let (_, after) = wooden(&e, "voxel-world-built.png");
    assert!(
        after > before + 10_000,
        "{before} and then {after} pixels of planks"
    );
}
