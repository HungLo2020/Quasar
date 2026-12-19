//! The editor for this game. Run it with `cargo run -p mygame-editor`
//! (`cargo editor` in a project made from the template); it is never part
//! of the shipped game.
fn main() -> std::process::ExitCode {
    quasar::editor::run(mygame::HelloGame)
}
