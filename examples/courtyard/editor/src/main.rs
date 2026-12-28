//! The editor for Courtyard: `cargo run --release -p courtyard-editor`. It is
//! never part of the finished game.
fn main() -> std::process::ExitCode {
    quasar::editor::run(courtyard::Courtyard)
}
