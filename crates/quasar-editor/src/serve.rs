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

/// Copies unsaved work now and then, as the window does.
fn autosave(handle: Res<EditorHandle>, time: Res<FrameTime>, mut since: Local<f64>) {
    *since += time.delta.as_secs_f64();
    if *since >= f64::from(crate::docs::AUTOSAVE_SECONDS) {
        *since = 0.0;
        if let Err(e) = handle.lock().autosave() {
            eprintln!("autosave failed: {e}");
        }
    }
}

/// Serves `editor` until a remote `quit` request. What is not saved then is
/// kept for the next start. Returns the exit code.
pub fn serve(editor: Editor, listen: Option<String>, stdio: bool) -> i32 {
    let handle = EditorHandle::new(editor);
    let mut app = control_app(handle.clone(), listen, stdio);
    app.add_systems(Frame, autosave);
    let code = run_headless(app, HeadlessRun::default());
    match handle.lock().keep_unsaved() {
        Ok(kept) if kept.is_empty() => {}
        Ok(kept) => eprintln!("not saved, kept for the next start: {}", kept.join(", ")),
        Err(e) => eprintln!("autosave failed: {e}"),
    }
    code
}
