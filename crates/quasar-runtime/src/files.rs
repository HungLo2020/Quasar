//! Finding the game's files, in a project and in a finished build.
use std::path::{Path, PathBuf};

/// The folder that holds the game's files (`scenes/`, `assets/`): the first
/// of these that contains `marker`, a relative path every copy of the game
/// has, such as `scenes/main.scene.json`.
///
/// 1. The folder of the running program (a finished build: the program
///    with its folders beside it), or `../Resources` from it (a macOS app
///    bundle).
/// 2. `project`, the source project (`cargo run`). Pass
///    `concat!(env!("CARGO_MANIFEST_DIR"), "/..")` for a game crate one
///    folder below the project's root.
/// 3. The working directory.
///
/// When none has it, this is `project` as long as that folder exists: a
/// project whose first scene was not made yet, or was renamed. For a player
/// it is the program's folder, so an error names the place they can fix.
///
/// ```
/// let root = quasar_runtime::game_dir("Cargo.toml", env!("CARGO_MANIFEST_DIR"));
/// assert!(root.join("Cargo.toml").is_file());
/// ```
pub fn game_dir(marker: impl AsRef<Path>, project: impl AsRef<Path>) -> PathBuf {
    let program = std::env::current_exe()
        // A link to the program (in `~/bin`, say) leads to the real folder.
        .and_then(|exe| exe.canonicalize().or(Ok(exe)))
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    find(
        marker.as_ref(),
        program.as_deref(),
        project.as_ref(),
        std::env::current_dir().ok().as_deref(),
    )
}

/// The scene that a game starts with: `main_scene` in the text of its
/// `quasar.toml`, or `scenes/main.scene.json` when it names none. A game
/// builds it in, so that the file is the only place that says it:
///
/// ```
/// const PROJECT: &str = "name = \"mygame\"\nmain_scene = \"scenes/title.scene.json\"\n";
/// // In a game: include_str!("../../quasar.toml").
/// const MAIN_SCENE: &str = quasar_runtime::main_scene(PROJECT);
/// assert_eq!(MAIN_SCENE, "scenes/title.scene.json");
/// ```
pub const fn main_scene(project: &'static str) -> &'static str {
    const KEY: &[u8] = b"main_scene";
    let text = project.as_bytes();
    let mut at = 0;
    while at < text.len() {
        at = skip_blanks(text, at);
        // The tables come after the project's own keys.
        if at < text.len() && text[at] == b'[' {
            break;
        }
        let mut k = 0;
        while k < KEY.len() && at + k < text.len() && text[at + k] == KEY[k] {
            k += 1;
        }
        if k == KEY.len() {
            let equals = skip_blanks(text, at + k);
            if equals < text.len() && text[equals] == b'=' {
                let quote = skip_blanks(text, equals + 1);
                if quote < text.len() && (text[quote] == b'"' || text[quote] == b'\'') {
                    let mut end = quote + 1;
                    while end < text.len() && text[end] != text[quote] && text[end] != b'\n' {
                        end += 1;
                    }
                    return project.split_at(end).0.split_at(quote + 1).1;
                }
            }
        }
        while at < text.len() && text[at] != b'\n' {
            at += 1;
        }
        at += 1;
    }
    "scenes/main.scene.json"
}

const fn skip_blanks(text: &[u8], mut at: usize) -> usize {
    while at < text.len() && (text[at] == b' ' || text[at] == b'\t') {
        at += 1;
    }
    at
}

fn find(marker: &Path, program: Option<&Path>, project: &Path, here: Option<&Path>) -> PathBuf {
    let bundle = program.map(|p| p.join("../Resources"));
    [program, bundle.as_deref(), Some(project), here]
        .into_iter()
        .flatten()
        .find(|dir| dir.join(marker).exists())
        .or(Some(project).filter(|dir| dir.is_dir()))
        .or(program)
        .unwrap_or(project)
        .to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_build_uses_the_files_beside_it() {
        let base = std::env::temp_dir().join(format!("quasar-game-dir-{}", std::process::id()));
        let (dist, project, here) = (base.join("dist"), base.join("project"), base.join("here"));
        let marker = Path::new("scenes/main.scene.json");
        let add = |dir: &Path| {
            std::fs::create_dir_all(dir.join("scenes")).unwrap();
            std::fs::write(dir.join(marker), "{}").unwrap();
        };
        std::fs::create_dir_all(&dist).unwrap();
        let get = || find(marker, Some(&dist), &project, Some(&here));
        // Nothing anywhere: errors name the program's folder.
        assert_eq!(get(), dist);
        std::fs::create_dir_all(&project).unwrap();
        assert_eq!(get(), project);
        add(&here);
        assert_eq!(get(), here);
        add(&project);
        assert_eq!(get(), project);
        add(&dist);
        assert_eq!(get(), dist);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_first_scene_is_what_the_project_says() {
        let default = "scenes/main.scene.json";
        assert_eq!(main_scene(""), default);
        assert_eq!(
            main_scene("name = \"x\"\n[play]\nmain_scene = \"a\""),
            default
        );
        assert_eq!(
            main_scene("# main_scene = \"a\"\nmain_scenes = \"b\""),
            default
        );
        assert_eq!(
            main_scene("name = 'x'\r\n  main_scene='a/b.json' # c\r\n"),
            "a/b.json"
        );
        assert_eq!(main_scene("main_scene = \"é.json\""), "é.json");
    }
}
