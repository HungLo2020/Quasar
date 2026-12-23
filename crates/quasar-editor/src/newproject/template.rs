//! The project templates, embedded in the editor.
use serde::{Deserialize, Serialize};

/// The template's files: path in the project, contents.
pub const TEMPLATE: &[(&str, &str)] = &[
    (
        ".cargo/config.toml",
        include_str!("../../../../templates/game/.cargo/config.toml"),
    ),
    (
        "Cargo.toml",
        include_str!("../../../../templates/game/Cargo.toml"),
    ),
    (
        "README.md",
        include_str!("../../../../templates/game/README.md"),
    ),
    (
        "quasar.toml",
        include_str!("../../../../templates/game/quasar.toml"),
    ),
    (
        ".gitignore",
        include_str!("../../../../templates/game/.gitignore"),
    ),
    ("assets/.gitkeep", ""),
    (
        "editor/Cargo.toml",
        include_str!("../../../../templates/game/editor/Cargo.toml"),
    ),
    (
        "editor/src/main.rs",
        include_str!("../../../../templates/game/editor/src/main.rs"),
    ),
    (
        "game/Cargo.toml",
        include_str!("../../../../templates/game/game/Cargo.toml"),
    ),
    (
        "game/src/lib.rs",
        include_str!("../../../../templates/game/game/src/lib.rs"),
    ),
    (
        "game/src/render.rs",
        include_str!("../../../../templates/game/game/src/render.rs"),
    ),
    (
        "game/src/components/mod.rs",
        include_str!("../../../../templates/game/game/src/components/mod.rs"),
    ),
    (
        "game/src/components/pickup.rs",
        include_str!("../../../../templates/game/game/src/components/pickup.rs"),
    ),
    (
        "game/src/components/spin.rs",
        include_str!("../../../../templates/game/game/src/components/spin.rs"),
    ),
    (
        "game/src/systems/mod.rs",
        include_str!("../../../../templates/game/game/src/systems/mod.rs"),
    ),
    (
        "game/src/systems/spin.rs",
        include_str!("../../../../templates/game/game/src/systems/spin.rs"),
    ),
    (
        "game/src/main.rs",
        include_str!("../../../../templates/game/game/src/main.rs"),
    ),
    (
        "scenes/main.scene.json",
        include_str!("../../../../templates/game/scenes/main.scene.json"),
    ),
];

/// What `templates/game2d` has of its own; the rest is from [`TEMPLATE`].
const TEMPLATE_2D: &[(&str, &[u8])] = &[
    (
        "quasar.toml",
        include_bytes!("../../../../templates/game2d/quasar.toml"),
    ),
    (
        "assets/maps/cave.tilemap.json",
        include_bytes!("../../../../templates/game2d/assets/maps/cave.tilemap.json"),
    ),
    (
        "assets/maps/main.tilemap.json",
        include_bytes!("../../../../templates/game2d/assets/maps/main.tilemap.json"),
    ),
    (
        "assets/maps/tiles.png",
        include_bytes!("../../../../templates/game2d/assets/maps/tiles.png"),
    ),
    (
        "assets/sounds/coin.wav",
        include_bytes!("../../../../templates/game2d/assets/sounds/coin.wav"),
    ),
    (
        "assets/sounds/jump.wav",
        include_bytes!("../../../../templates/game2d/assets/sounds/jump.wav"),
    ),
    (
        "assets/sprites/coin.png",
        include_bytes!("../../../../templates/game2d/assets/sprites/coin.png"),
    ),
    (
        "assets/sprites/coin.sprites.json",
        include_bytes!("../../../../templates/game2d/assets/sprites/coin.sprites.json"),
    ),
    (
        "assets/sprites/door.png",
        include_bytes!("../../../../templates/game2d/assets/sprites/door.png"),
    ),
    (
        "assets/sprites/hero.png",
        include_bytes!("../../../../templates/game2d/assets/sprites/hero.png"),
    ),
    (
        "assets/sprites/hero.sprites.json",
        include_bytes!("../../../../templates/game2d/assets/sprites/hero.sprites.json"),
    ),
    (
        "game/Cargo.toml",
        include_bytes!("../../../../templates/game2d/game/Cargo.toml"),
    ),
    (
        "game/src/components/coin.rs",
        include_bytes!("../../../../templates/game2d/game/src/components/coin.rs"),
    ),
    (
        "game/src/components/door.rs",
        include_bytes!("../../../../templates/game2d/game/src/components/door.rs"),
    ),
    (
        "game/src/components/mod.rs",
        include_bytes!("../../../../templates/game2d/game/src/components/mod.rs"),
    ),
    (
        "game/src/components/player.rs",
        include_bytes!("../../../../templates/game2d/game/src/components/player.rs"),
    ),
    (
        "game/src/lib.rs",
        include_bytes!("../../../../templates/game2d/game/src/lib.rs"),
    ),
    (
        "game/src/main.rs",
        include_bytes!("../../../../templates/game2d/game/src/main.rs"),
    ),
    (
        "game/src/render.rs",
        include_bytes!("../../../../templates/game2d/game/src/render.rs"),
    ),
    (
        "game/src/systems/collect.rs",
        include_bytes!("../../../../templates/game2d/game/src/systems/collect.rs"),
    ),
    (
        "game/src/systems/go_through.rs",
        include_bytes!("../../../../templates/game2d/game/src/systems/go_through.rs"),
    ),
    (
        "game/src/systems/menu.rs",
        include_bytes!("../../../../templates/game2d/game/src/systems/menu.rs"),
    ),
    (
        "game/src/systems/mod.rs",
        include_bytes!("../../../../templates/game2d/game/src/systems/mod.rs"),
    ),
    (
        "game/src/systems/walk.rs",
        include_bytes!("../../../../templates/game2d/game/src/systems/walk.rs"),
    ),
    (
        "game/tests/play.rs",
        include_bytes!("../../../../templates/game2d/game/tests/play.rs"),
    ),
    (
        "scenes/cave.scene.json",
        include_bytes!("../../../../templates/game2d/scenes/cave.scene.json"),
    ),
    (
        "scenes/main.scene.json",
        include_bytes!("../../../../templates/game2d/scenes/main.scene.json"),
    ),
];

/// What a new project starts as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Starter {
    #[default]
    #[serde(rename = "3d")]
    ThreeD,
    #[serde(rename = "2d")]
    TwoD,
}

impl Starter {
    /// Every kind of project there is, for a list to choose from.
    pub const ALL: [Self; 2] = [Self::ThreeD, Self::TwoD];

    /// What the command line and scripts call it.
    pub fn id(self) -> &'static str {
        match self {
            Self::ThreeD => "3d",
            Self::TwoD => "2d",
        }
    }

    /// What it starts with, in a few words.
    pub fn about(self) -> &'static str {
        match self {
            Self::ThreeD => "A small 3D scene with a light and a coin, and 3D physics",
            Self::TwoD => "A small platform game: a player, tile maps, coins and two scenes",
        }
    }

    /// The one with this [`id`](Self::id).
    pub fn from_id(id: &str) -> Result<Self, String> {
        let found = Self::ALL.into_iter().find(|s| s.id() == id);
        found.ok_or_else(|| {
            let all = Self::ALL.map(Self::id).join(" or ");
            format!("'{id}' is no kind of project: it is {all}")
        })
    }

    /// The files of its template: path in the project, contents.
    pub fn files(self) -> Vec<(&'static str, &'static [u8])> {
        let base = TEMPLATE.iter().map(|(path, text)| (*path, text.as_bytes()));
        match self {
            Self::ThreeD => base.collect(),
            Self::TwoD => {
                let shared = |path: &str| {
                    let own = ["game/", "scenes/", "assets/", "quasar.toml"];
                    !own.iter().any(|o| path.starts_with(o))
                };
                let own = TEMPLATE_2D.iter().copied();
                base.filter(|(path, _)| shared(path)).chain(own).collect()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn template_lists_match_the_folders() {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(
                        p.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let three = TEMPLATE.iter().map(|(p, _)| (*p).to_owned()).collect();
        let two = TEMPLATE_2D.iter().map(|(p, _)| (*p).to_owned()).collect();
        let lists: [(&str, Vec<String>); 2] = [("game", three), ("game2d", two)];
        for (folder, mut listed) in lists {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
            let dir = dir.join(folder);
            let mut on_disk = Vec::new();
            walk(&dir, &dir, &mut on_disk);
            on_disk.sort();
            listed.sort();
            assert_eq!(
                listed, on_disk,
                "templates/{folder} changed: update its list in newproject"
            );
        }
    }
}
