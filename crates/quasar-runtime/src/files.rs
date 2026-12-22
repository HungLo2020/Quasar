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
/// When none has it, this is the program's folder, so an error names the
/// place a player can fix.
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

fn find(marker: &Path, program: Option<&Path>, project: &Path, here: Option<&Path>) -> PathBuf {
    let bundle = program.map(|p| p.join("../Resources"));
    [program, bundle.as_deref(), Some(project), here]
        .into_iter()
        .flatten()
        .find(|dir| dir.join(marker).exists())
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
        add(&here);
        assert_eq!(get(), here);
        add(&project);
        assert_eq!(get(), project);
        add(&dist);
        assert_eq!(get(), dist);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
