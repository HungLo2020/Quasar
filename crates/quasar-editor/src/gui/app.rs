//! The window itself, and those of floating panels.
use super::*;

/// How often the window writes the session.
const SESSION_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct GuiError(pub String);

impl std::fmt::Display for GuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GuiError {}

/// How the window runs.
#[derive(Default)]
pub struct WindowOptions {
    /// Close after this many frames (smoke tests).
    pub quit_after: Option<u64>,
    /// Serve remote control on this address while the window is open.
    pub listen: Option<String>,
    /// Draws the game's content in the viewport.
    pub content: ViewportContent,
    /// Start the game as soon as the window is open.
    pub play: bool,
    /// What went wrong on the way here, to tell the person.
    pub problems: Vec<String>,
}

struct WorkbenchApp {
    watcher: Option<quasar_assets::AssetWatcher>,
    /// The folder the asset panel showed last, and whether files changed in
    /// others since it was read.
    asset_folder: String,
    changed_elsewhere: bool,
    handle: EditorHandle,
    bench: Workbench,
    control: quasar_runtime::App,
    measure: ShapedTextMeasure,
    text: Option<TextRenderer>,
    content: ViewportContent,
    gpu: Option<Gpu>,
    surface: Option<FrameSurface>,
    view: Option<WorkbenchView>,
    quit_after: Option<u64>,
    /// Draws only when something changed.
    gate: crate::workbench::RedrawGate,
    /// When this frame's update started (for the Profiler panel).
    frame_start: Option<std::time::Instant>,
    /// The workbench as the platform screen reader sees it.
    access: quasar_ui::access::AccessBridge,
    /// Pixels to a unit of the workbench.
    zoom: f32,
    /// The project's name, and the window's title.
    project: Option<String>,
    title: String,
    /// A file to make when the window shows the project.
    ready: Option<std::ffi::OsString>,
    /// Start the game when the window is up.
    play: bool,
    /// The session as last written, and when.
    session: (Option<crate::session::Session>, std::time::Instant),
    /// Floating panel windows, by float id.
    floats: BTreeMap<u32, FloatWindow>,
    /// This frame's redraw is for floating windows only.
    floats_only: bool,
    /// The running game got this window's input last frame.
    game_input: bool,
    /// The game has the mouse (hidden and locked).
    game_mouse: bool,
}

/// An OS window showing floating panels.
struct FloatWindow {
    key: quasar_app::WindowKey,
    surface: Option<FrameSurface>,
    view: Option<WorkbenchView>,
    /// The editor asked for it to close (otherwise the person closed it,
    /// and its panels dock back).
    closing: bool,
    /// Frames still to draw, and what was drawn last.
    draw: u8,
    drawn: (String, u64),
    title: String,
}

/// Where a window is on the screen and its size, in units of `zoom` pixels.
fn screen_rect(window: &quasar_window::GameWindow, zoom: f32) -> Option<quasar_ui::Rect> {
    let at = window.native().inner_position().ok()?;
    let size = window.inner_size();
    Some(units(
        (at.x as f32, at.y as f32),
        (size.width, size.height),
        zoom,
    ))
}

impl WorkbenchApp {
    /// Draws the interface as large as the person or else the screen, at
    /// `scale`, asks for.
    fn fit_zoom(&mut self, scale: f64) -> Result<(), GuiError> {
        let zoom = crate::prefs::of(&self.handle.lock()).zoom(scale);
        if zoom == self.zoom {
            return Ok(());
        }
        self.zoom = zoom;
        if let Some(view) = &mut self.view {
            self.bench.code_mut().cell = view.set_zoom(zoom).map_err(GuiError)?;
        }
        for float in self.floats.values_mut() {
            if let Some(view) = &mut float.view {
                view.set_zoom(zoom).map_err(GuiError)?;
            }
            float.draw = 2;
        }
        self.gate = Default::default();
        Ok(())
    }

    /// Writes where the person is now and then, for the next start (also
    /// after a crash).
    fn keep_session(&mut self, context: &AppContext<'_>, editor: &mut Editor) {
        if self.session.1.elapsed() < SESSION_EVERY {
            return;
        }
        if let Some(window) = context.window {
            let window = window.native();
            let maximized = window.is_maximized();
            let size = window.inner_size();
            let old = crate::session::window(editor).filter(|_| maximized);
            // Maximized, it goes back to the place it had before.
            let place = old.or_else(|| {
                let at = window.outer_position().unwrap_or_default();
                Some(crate::session::WindowPlace {
                    x: at.x,
                    y: at.y,
                    width: size.width,
                    height: size.height,
                    maximized,
                })
            });
            if let Some(place) = place.filter(|p| p.width > 0 && p.height > 0) {
                crate::session::set_window(
                    editor,
                    crate::session::WindowPlace { maximized, ..place },
                );
            }
        }
        self.session.0 = crate::session::keep(editor, self.session.0.take());
        self.session.1 = std::time::Instant::now();
    }

    /// Gives the running game this frame's input when it is the one played,
    /// the viewport's size, and the mouse if it asked for it.
    fn feed_game(&mut self, context: &mut AppContext<'_>) {
        let handle = self.handle.clone();
        let mut editor = handle.lock();
        let play = editor.state().play;
        let takes = context.focused && self.bench.game_takes_input(&editor);
        let mut wants_mouse = false;
        if play.mode != crate::PlayMode::Stopped
            && !play.process
            && let Some(view) = self.bench.viewport_rect()
            && let Some(host) = editor.play_host()
        {
            let zoom = self.zoom;
            let view = quasar_ui::Rect::new(
                view.x * zoom,
                view.y * zoom,
                view.width * zoom,
                view.height * zoom,
            );
            host.set_view((view.width as u32, view.height as u32), zoom.into(), takes);
            let sent = if takes {
                host.input(&play_commands(context.input, view))
            } else if self.game_input {
                host.input(&[quasar_input::InputCommand::ReleaseAll])
            } else {
                Ok(())
            };
            if let Err(e) = sent {
                self.bench.set_status(e);
            }
            wants_mouse = takes && host.wants_mouse();
        }
        self.game_input = takes;
        if wants_mouse != self.game_mouse
            && let Some(window) = context.window
        {
            self.game_mouse = wants_mouse;
            if let Err(e) = window.capture_cursor(wants_mouse) {
                self.bench
                    .set_status(format!("the game cannot have the mouse: {e}"));
            }
        }
    }

    /// Opens a window for each new float, closes windows of floats that
    /// went, and runs each floating window's frame. True to quit.
    fn update_floats(&mut self, context: &mut AppContext<'_>, editor: &mut Editor) -> bool {
        let wanted = self.bench.float_windows();
        for w in &wanted {
            if let Some(f) = self.floats.get_mut(&w.id) {
                if f.title != w.title {
                    f.title = w.title.clone();
                    if let Some(window) = context.secondary_window(f.key) {
                        window.native().set_title(&float_title(&w.title));
                    }
                }
                continue;
            }
            // Window sizes are in the screen's units, which the person may
            // have made the interface larger or smaller than.
            let own = self.zoom / context.scale_factor.max(0.1) as f32;
            let size = w.rect.map_or((480, 600), |r| {
                (
                    (r[2].max(160.0) * own) as u32,
                    (r[3].max(120.0) * own) as u32,
                )
            });
            let config = WindowConfig {
                title: float_title(&w.title),
                application_id: "quasar-editor".into(),
                size,
                minimum_size: (200, 120),
                fullscreen: false,
                resizable: true,
                ..Default::default()
            };
            if let Some(key) = context.open_window(config) {
                self.floats.insert(
                    w.id,
                    FloatWindow {
                        key,
                        surface: None,
                        view: None,
                        closing: false,
                        draw: 2,
                        drawn: (String::new(), 0),
                        title: w.title.clone(),
                    },
                );
            }
        }
        for (id, f) in &mut self.floats {
            if !f.closing && !wanted.iter().any(|w| w.id == *id) {
                f.closing = true;
                context.close_window(f.key);
            }
        }
        let mut quit = false;
        let dt = context.timing.frame_elapsed.as_secs_f32();
        let ids: Vec<u32> = self.floats.keys().copied().collect();
        for id in ids {
            let f = &self.floats[&id];
            if f.closing {
                continue;
            }
            let (Some(window), Some(frame_input)) =
                (context.secondary_window(f.key), context.window_input(f.key))
            else {
                continue;
            };
            let input = window_input(frame_input, self.zoom);
            let size = window.inner_size();
            let rect = units((0.0, 0.0), (size.width, size.height), self.zoom);
            let screen = screen_rect(window, self.zoom);
            if let Some(r) = screen {
                self.bench.set_float_rect(id, [r.x, r.y, r.width, r.height]);
            }
            let measure: &dyn TextMeasure = if f.view.is_some() {
                &self.measure
            } else {
                &BitmapTextMeasure
            };
            let out = self.bench.update_float(
                editor,
                id,
                &input,
                rect,
                1.0,
                measure,
                dt,
                screen.map(|r| quasar_ui::Vec2::new(r.x, r.y)),
            );
            quit |= out.quit;
            // Keys typed in this window: the code editor and terminal, then
            // the workbench's shortcuts.
            let keys = crate::keys::from_frame_input(frame_input);
            let taken = self.bench.float_keys(editor, id, &keys);
            for chord in chords(frame_input) {
                if taken && !matches!(chord.as_str(), "f1" | "f5" | "f6" | "f7" | "f8") {
                    continue;
                }
                quit |= self.bench.float_shortcut(editor, id, &chord).quit;
            }
            window.set_cursor_shape(cursor_shape(self.bench.float_cursor(id)));
            let zoom = self.zoom;
            let area = self.bench.ime_area(editor, Some(id));
            window.set_ime_area(area.map(|a| a.map(|v| v * zoom)));
            let key = (format!("{input:?}"), self.bench.paint_key(editor));
            let f = self.floats.get_mut(&id).expect("listed above");
            if key != f.drawn {
                f.drawn = key;
                f.draw = 2;
            }
            if f.view.as_ref().is_some_and(WorkbenchView::draws_pictures) {
                f.draw = f.draw.max(1);
            }
            if f.draw > 0 {
                context.request_redraw();
            }
        }
        quit
    }

    /// Makes the surface of a floating window that just opened, on the
    /// main window's device.
    fn float_opened(&mut self, context: &AppContext<'_>, key: quasar_app::WindowKey) {
        let Some((id, f)) = self.floats.iter_mut().find(|(_, f)| f.key == key) else {
            return;
        };
        let (Some(gpu), Some(window)) = (&self.gpu, context.secondary_window(key)) else {
            return;
        };
        if let Some(rect) = self
            .bench
            .float_windows()
            .into_iter()
            .find(|w| w.id == *id)
            .and_then(|w| w.rect)
        {
            let rect = rect.map(|v| v * self.zoom);
            // Keep it on the screen it opens on.
            let (mut x, mut y) = (rect[0], rect[1]);
            if let Some(monitor) = window.native().current_monitor() {
                let (at, size) = (monitor.position(), monitor.size());
                let right = at.x as f32 + size.width as f32 - rect[2];
                let bottom = at.y as f32 + size.height as f32 - rect[3];
                x = x.min(right).max(at.x as f32);
                y = y.min(bottom).max(at.y as f32);
            }
            window
                .native()
                .set_outer_position(quasar_window::winit::dpi::PhysicalPosition::new(
                    x as i32, y as i32,
                ));
        }
        let size = window.inner_size();
        let made = (|| -> Result<(FrameSurface, WorkbenchView), String> {
            let surface =
                FrameSurface::for_window_on(gpu, window.shared_native(), size.width, size.height)
                    .map_err(|e| e.to_string())?;
            let (_, text) = editor_text()?;
            let mut view = WorkbenchView::new(gpu, Some(text)).map_err(|e| e.to_string())?;
            view.set_zoom(self.zoom)?;
            view.set_pictures(self.content.renderer.clone());
            Ok((surface, view))
        })();
        match made {
            Ok((surface, view)) => {
                f.surface = Some(surface);
                f.view = Some(view);
                f.draw = 2;
            }
            Err(e) => {
                self.bench.set_status(format!("floating window: {e}"));
            }
        }
    }

    /// Draws the floating windows that changed.
    fn render_floats(&mut self) -> Result<(), GuiError> {
        let (Some(gpu), Some(editor)) = (&mut self.gpu, Some(self.handle.lock())) else {
            return Ok(());
        };
        for (id, f) in &mut self.floats {
            if f.draw == 0 || f.closing {
                continue;
            }
            f.draw -= 1;
            if let (Some(surface), Some(view)) = (&mut f.surface, &mut f.view) {
                let bench = &self.bench;
                surface
                    .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                        view.commands_for(gpu, target, bench, &editor, Some(*id))
                    })
                    .map_err(|e| GuiError(e.to_string()))?;
            }
        }
        Ok(())
    }

    fn init(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        if self.view.is_some() {
            return Ok(());
        }
        let window = context.window.ok_or_else(|| GuiError("no window".into()))?;
        let size = window.inner_size();
        let (mut gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)
                .map_err(|e| GuiError(e.to_string()))?;
        crate::gui::keep_pipelines(&mut gpu);
        let mut view =
            WorkbenchView::new(&gpu, self.text.take()).map_err(|e| GuiError(e.to_string()))?;
        if let Err(e) = view.set_content(&gpu, &self.content) {
            eprintln!("editor: game renderer: {e}");
        }
        self.bench.code_mut().cell = view.set_zoom(self.zoom).map_err(GuiError)?;
        self.view = Some(view);
        self.gpu = Some(gpu);
        self.surface = Some(surface);
        Ok(())
    }

    fn release(&mut self) -> Result<(), GuiError> {
        if let Some(gpu) = self.gpu.take() {
            gpu.wait().map_err(|e| GuiError(e.to_string()))?;
            let floats = self.floats.values_mut();
            for mut view in self
                .view
                .take()
                .into_iter()
                .chain(floats.filter_map(|f| f.view.take()))
            {
                let _ = view.release(&gpu);
            }
            self.surface = None;
        }
        Ok(())
    }
}

impl Application for WorkbenchApp {
    type Error = GuiError;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.init(context)
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, GuiError> {
        let started = std::time::Instant::now();
        // The game's input, remote requests and play mode first, then the
        // person's input for the editor.
        self.feed_game(context);
        let ended = self.handle.lock().play_error().is_some();
        self.control.frame(context.timing.frame_elapsed);
        if !ended && let Some(why) = self.handle.lock().play_error() {
            self.bench.set_status(format!("Play stopped: {why}"));
        }
        if self.control.exit_requested().is_some() {
            return Ok(Flow::Exit);
        }
        self.fit_zoom(context.scale_factor)?;
        let zoom = self.zoom;
        let mut input = window_input(context.input, zoom);
        // A screen reader's requests act like the matching keys and clicks.
        let reader = context.window.map(|w| w.screen_reader());
        if let Some(reader) = reader {
            input.access = self.access.requests(&reader.take_requests());
        }
        // Files changed on disk: rescan the asset panel and its thumbnails.
        if self.watcher.is_none() {
            let root = self.handle.lock().assets_root().to_path_buf();
            self.watcher = quasar_assets::AssetWatcher::new(&root, "").ok();
        }
        // Only changes in the folder the asset panel shows matter (an asset
        // root with busy subfolders must not keep the window redrawing).
        // The others wait until it shows another one.
        let folder = self.handle.lock().state().asset_folder.clone();
        let mut changed =
            folder != self.asset_folder && std::mem::take(&mut self.changed_elsewhere);
        if let Some(batch) = self.watcher.as_ref().map(|w| w.poll()) {
            let parent = |p: &str| p.rsplit_once('/').map_or("", |(parent, _)| parent) == folder;
            let here = batch.paths.iter().any(|p| parent(p.as_str()));
            changed |= here || !batch.errors.is_empty() || batch.dropped > 0;
            self.changed_elsewhere |= !changed && !batch.paths.is_empty();
        }
        self.asset_folder = folder;
        if changed {
            self.bench.refresh_assets();
            let floats = self.floats.values_mut().filter_map(|f| f.view.as_mut());
            for view in self.view.iter_mut().chain(floats) {
                view.forget_thumbnails();
            }
        }
        if let Some(view) = self.view.as_mut() {
            view.set_pointer(input.pointer.map(|p| [p.x, p.y]));
        }
        let rect = units((0.0, 0.0), context.size, zoom);
        let mut quit = false;
        {
            let handle = self.handle.clone();
            let mut editor = handle.lock();
            // A requested reload builds in the background; once built, the
            // window closes and the new editor opens in its place.
            let reload = crate::reload::poll(&mut editor);
            if let Some(mistake) = reload.mistake {
                self.bench.show_code(&mut editor, mistake);
            }
            if let Some(status) = reload.status {
                self.bench.set_status(status);
            }
            quit |= reload.reopen;
            if reload.play || std::mem::take(&mut self.play) && self.view.is_some() {
                self.bench.play(&mut editor);
            }
            self.keep_session(context, &mut editor);
            self.bench
                .set_screen_rect(context.window.and_then(|w| screen_rect(w, zoom)));
            let measure: &dyn TextMeasure = if self.view.is_some() {
                &self.measure
            } else {
                &BitmapTextMeasure
            };
            self.bench.set_fly_keys(fly_keys(context.input));
            let out = self.bench.update(
                &mut editor,
                &input,
                rect,
                1.0,
                measure,
                context.timing.frame_elapsed.as_secs_f32(),
            );
            quit |= out.quit;
            if let Some(page) = out.page
                && let Err(e) = open_page(&page)
            {
                self.bench.set_status(format!("{page}: {e}"));
            }
            if out.projects
                && let Err(e) = open_projects()
            {
                self.bench.set_status(format!("projects: {e}"));
            }
            // The code editor or terminal takes the keys when it has the
            // keyboard; the workbench's own shortcuts get the rest.
            let keys = crate::keys::from_frame_input(context.input);
            let taken = self.bench.keys(&mut editor, &keys);
            for chord in chords(context.input) {
                if taken && !matches!(chord.as_str(), "f1" | "f5" | "f6" | "f7" | "f8") {
                    continue;
                }
                quit |= self.bench.shortcut(&mut editor, &chord).quit;
            }
            // Draw only when something on screen may have changed: new
            // input, rebuilt panels, a new status line, a drag, or a
            // running game. An idle editor draws nothing.
            if let Some(reader) = reader {
                self.access.set_scale(zoom);
                if reader.is_active() {
                    let full = reader.take_full_tree_request();
                    self.bench.update_access_text(&editor);
                    if let Some(update) = self.access.update(self.bench.ui(), "Quasar Editor", full)
                    {
                        reader.update(|| update);
                    }
                } else {
                    self.access.reset();
                }
            }
            if let Some(window) = context.window {
                let title = window_title(&editor, &self.project);
                if title != self.title {
                    window.native().set_title(&title);
                    self.title = title;
                }
                window.set_cursor_shape(cursor_shape(self.bench.cursor(&editor)));
                let area = self.bench.ime_area(&editor, None);
                window.set_ime_area(area.map(|a| a.map(|v| v * zoom)));
            }
            quit |= self.update_floats(context, &mut editor);
            let draw = self.gate.should_draw(&self.bench, &editor, &input);
            // A redraw asked for only by floating windows leaves the main
            // window as it is.
            self.floats_only = !draw && self.floats.values().any(|f| f.draw > 0);
            if draw {
                context.request_redraw();
                self.frame_start = Some(started);
            } else {
                editor
                    .stats_mut()
                    .record_frame(started.elapsed().as_micros() as u64, false);
            }
        }
        if quit || self.quit_after.is_some_and(|n| context.frame >= n) {
            return Ok(Flow::Exit);
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, GuiError> {
        let started = self.frame_start.take();
        let main = started.is_some() || !std::mem::take(&mut self.floats_only);
        if main
            && let (Some(gpu), Some(surface), Some(view)) =
                (&mut self.gpu, &mut self.surface, &mut self.view)
        {
            let mut editor = self.handle.lock();
            let bench = &self.bench;
            surface
                .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                    view.commands(gpu, target, bench, &editor)
                })
                .map_err(|e| GuiError(e.to_string()))?;
            if let Some(ready) = self.ready.take() {
                // The launcher waits for this window.
                let _ = std::fs::write(ready, "");
            }
            if let Some(started) = started {
                editor
                    .stats_mut()
                    .record_frame(started.elapsed().as_micros() as u64, true);
            }
        }
        self.render_floats()?;
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.release()
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.release()
    }
}

impl DesktopApplication for WorkbenchApp {
    fn close_requested(&mut self, context: &mut AppContext<'_>) -> Result<bool, GuiError> {
        let handle = self.handle.clone();
        let close = self.bench.request_quit(&mut handle.lock());
        if !close {
            context.request_redraw();
        }
        Ok(close)
    }

    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.init(context)
    }

    fn configure_window(&mut self, window: &mut quasar_window::GameWindow) -> Result<(), GuiError> {
        let mut bindings = Bindings::default();
        bindings
            .bind("ui_up", Binding::key(Key::ArrowUp))
            .bind("ui_down", Binding::key(Key::ArrowDown))
            .bind("ui_left", Binding::key(Key::ArrowLeft))
            .bind("ui_right", Binding::key(Key::ArrowRight))
            .bind("ui_next", Binding::key(Key::Tab))
            .bind("ui_activate", Binding::key(Key::Enter))
            .bind("ui_cancel", Binding::key(Key::Escape));
        window
            .input
            .set_bindings(bindings)
            .map_err(|e| GuiError(e.to_string()))?;
        let _ = window.capture_cursor(false);
        if let Some(place) = crate::session::window(&self.handle.lock()) {
            put_window(window.native(), place);
        }
        Ok(())
    }

    fn window_opened(
        &mut self,
        context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
    ) -> Result<(), GuiError> {
        self.float_opened(context, key);
        Ok(())
    }

    fn window_closing(
        &mut self,
        _context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
    ) -> Result<(), GuiError> {
        let Some(id) = self
            .floats
            .iter()
            .find(|(_, f)| f.key == key)
            .map(|(id, _)| *id)
        else {
            return Ok(());
        };
        let f = self.floats.remove(&id).expect("found above");
        if let Some(gpu) = &self.gpu {
            let _ = gpu.wait();
            if let Some(mut view) = f.view {
                let _ = view.release(gpu);
            }
        }
        drop(f.surface);
        // The person closed it: its panels go back to the main window.
        if !f.closing {
            let mut editor = self.handle.lock();
            self.bench.dock_float(&mut editor, id);
        }
        Ok(())
    }

    fn secondary_window_event(
        &mut self,
        context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), GuiError> {
        use quasar_window::winit::event::WindowEvent;
        if !matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            return Ok(());
        }
        let (Some(f), Some(window), Some(gpu)) = (
            self.floats.values_mut().find(|f| f.key == key),
            context.secondary_window(key),
            &self.gpu,
        ) else {
            return Ok(());
        };
        if let (Some(surface), Some(view)) = (&mut f.surface, &mut f.view) {
            let size = window.inner_size();
            let _ = surface.finish(gpu);
            let _ = view.release_targets(gpu);
            surface.resize(size.width, size.height);
            f.draw = 2;
        }
        Ok(())
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), GuiError> {
        use quasar_window::winit::event::WindowEvent;
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) && let (Some(window), Some(surface), Some(view), Some(gpu)) = (
            context.window,
            &mut self.surface,
            &mut self.view,
            &mut self.gpu,
        ) {
            let size = window.inner_size();
            let _ = surface.finish(gpu);
            let _ = view.release_targets(gpu);
            surface.resize(size.width, size.height);
        }
        Ok(())
    }
}

/// Puts the window where it was, if a screen is still there.
fn put_window(window: &quasar_window::winit::window::Window, place: crate::session::WindowPlace) {
    use quasar_window::winit::dpi::{PhysicalPosition, PhysicalSize};
    let _ = window.request_inner_size(PhysicalSize::new(place.width, place.height));
    // Enough of its top edge to take hold of.
    let (x, y) = (i64::from(place.x), i64::from(place.y));
    let seen = window.available_monitors().any(|m| {
        let (at, size) = (m.position(), m.size());
        let (left, top) = (i64::from(at.x), i64::from(at.y));
        x + i64::from(place.width) > left + 100
            && x + 100 < left + i64::from(size.width)
            && y >= top
            && y + 40 < top + i64::from(size.height)
    });
    if seen {
        window.set_outer_position(PhysicalPosition::new(place.x, place.y));
    }
    window.set_maximized(place.maximized);
}

/// The main window's title: the scene, with a star while something is not
/// saved, and the project.
fn window_title(editor: &Editor, project: &Option<String>) -> String {
    let star = if editor.unsaved().is_empty() { "" } else { "*" };
    let scene = crate::workbench::scene_name(editor);
    match project {
        Some(name) => format!("{star}{scene} - {name} - Quasar Editor"),
        None => format!("{star}{scene} - Quasar Editor"),
    }
}

/// Shows a web page in the person's browser.
fn open_page(page: &str) -> Result<(), String> {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("cmd", &["/c", "start", ""])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    detached(std::process::Command::new(program).args(args).arg(page))
}

/// Opens the launcher, to open or make another project beside this one.
fn open_projects() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    detached(std::process::Command::new(exe).arg("launcher"))
}

/// Starts a program that lives on its own.
fn detached(command: &mut std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Someone has to take note of its end.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A floating panel window's title.
fn float_title(panels: &str) -> String {
    format!("{panels} - Quasar Editor")
}

/// Opens the editor window on `editor`. Agents can drive the same editor
/// over remote control while it is open (`options.listen`).
pub fn run(editor: Editor, options: WindowOptions) -> Result<(), String> {
    let handle = EditorHandle::new(editor);
    handle.lock().set_windowed(true);
    let (project, title) = {
        let e = handle.lock();
        let project = e.project_root().map(crate::launcher::project_name);
        let title = window_title(&e, &project);
        (project, title)
    };
    let control = crate::serve::control_app(handle.clone(), options.listen, false);
    let editor = handle.clone();
    let (measure, text) = editor_text()?;
    let mut bench = Workbench::default();
    bench.set_clipboard(system_clipboard());
    if !options.problems.is_empty() {
        bench.tell("Something needs your attention", options.problems);
    }
    let config = AppConfig {
        window: WindowConfig {
            title: title.clone(),
            application_id: "quasar-editor".into(),
            size: (1600, 960),
            minimum_size: (960, 600),
            fullscreen: false,
            resizable: true,
            ..Default::default()
        },
        desktop: DesktopConfig::for_application("quasar-editor"),
        timing: TimingConfig::Variable,
        render: RenderPolicy::Manual,
        max_frame_wait: Duration::from_millis(16),
        frame_interval: None,
        pacing: quasar_app::FramePacing::Wait,
        desktop_errors: Default::default(),
    };
    quasar_app::run(
        WorkbenchApp {
            watcher: None,
            asset_folder: String::new(),
            changed_elsewhere: false,
            handle,
            bench,
            control,
            measure,
            text: Some(text),
            content: options.content,
            gpu: None,
            surface: None,
            view: None,
            quit_after: options.quit_after,
            gate: Default::default(),
            play: options.play,
            project,
            title,
            ready: std::env::var_os(crate::newproject::READY_FILE),
            session: (None, std::time::Instant::now()),
            access: Default::default(),
            frame_start: None,
            zoom: 1.0,
            floats: BTreeMap::new(),
            floats_only: false,
            game_input: false,
            game_mouse: false,
        },
        config,
    )
    .map_err(|e| e.to_string())?;
    let pending = crate::reload::take_pending(&mut editor.lock());
    if pending.is_some() {
        // The new editor may not open the scene, or not start at all.
        if let Err(e) = editor.lock().autosave_scene() {
            eprintln!("autosave: {e}");
        }
    } else {
        editor.lock().drop_scene_copy();
    }
    crate::session::close(&mut editor.lock());
    if let Some((exe, session)) = pending {
        crate::reload::relaunch(&exe, &session)?;
    }
    Ok(())
}
