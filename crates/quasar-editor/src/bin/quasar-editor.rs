//! The generic editor command line, for scenes without a game's Rust
//! types (values are checked against `--schema` or not at all). A
//! project's own editor binary (`quasar_editor::run`) has the same
//! commands and knows the game's types. See [`quasar_editor::cli`].
use std::process::ExitCode;

#[cfg(feature = "memory-stats")]
#[global_allocator]
static ALLOC: quasar_memory::CountingAllocator = quasar_memory::CountingAllocator::new();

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
        setup: memory_setup(),
        ..Default::default()
    }
    .main()
}

#[cfg(feature = "memory-stats")]
fn memory_setup() -> Option<quasar_editor::cli::EditorSetup> {
    Some(std::sync::Arc::new(|editor: &mut quasar_editor::Editor| {
        editor.set_memory_probe(Some(quasar_editor::stats::counting_probe(&ALLOC)));
    }))
}

#[cfg(not(feature = "memory-stats"))]
fn memory_setup() -> Option<quasar_editor::cli::EditorSetup> {
    None
}
