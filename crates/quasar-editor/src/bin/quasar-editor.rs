//! The generic editor command line, for scenes without a game's Rust
//! types (values are checked against `--schema` or not at all). A
//! project's own editor binary (`quasar_editor::run`) has the same
//! commands and knows the game's types. See [`quasar_editor::cli`].
use std::process::ExitCode;

fn main() -> ExitCode {
    let project = match quasar_editor::Project::discover().transpose() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("quasar-editor: {e}");
            return ExitCode::FAILURE;
        }
    };
    quasar_editor::cli::Context {
        registry: None,
        project,
        program: "quasar-editor".into(),
        ..Default::default()
    }
    .main()
}
