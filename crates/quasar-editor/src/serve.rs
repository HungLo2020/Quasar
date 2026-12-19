//! A headless editor that agents drive through remote control.
use crate::editor::Editor;
use crate::remote::{EditorExt, EditorHandle};
use quasar_runtime::prelude::*;
use quasar_tools::RemoteControlPlugin;

/// Advances play mode by the frame's time.
fn advance(handle: Res<EditorHandle>, time: Res<FrameTime>) {
    let mut editor = handle.lock();
    if let Err(e) = editor.advance(time.delta.as_secs_f64()) {
        eprintln!("play: {e}");
        let _ = editor.perform(crate::ActionRequest::new("stop", serde_json::Value::Null));
    }
}

/// The app that serves `handle` over remote control: requests are handled
/// at the start of each frame (60 per second) and play mode advances in
/// real time. Insert it into a loop of your own, or use [`serve`].
pub fn control_app(handle: EditorHandle, listen: Option<String>, stdio: bool) -> App {
    let mut app = App::new();
    app.set_clock(Clock::new(60.0, 4))
        .add_plugins(RemoteControlPlugin { listen, stdio })
        .add_editor(handle)
        .add_systems(Frame, advance);
    app
}

/// Serves `editor` until a remote `quit` request. Returns the exit code.
pub fn serve(editor: Editor, listen: Option<String>, stdio: bool) -> i32 {
    let app = control_app(EditorHandle::new(editor), listen, stdio);
    run_headless(app, HeadlessRun::default())
}
