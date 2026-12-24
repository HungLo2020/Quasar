# Windows

A game describes its window once, at the start, and changes it with requests while it
runs. Linux (Wayland and X11), Windows and macOS are supported. The code is in the
`quasar-window` crate, which wraps [winit](https://github.com/rust-windowing/winit) and
also works [without components](#without-components).

## Opening the window

`run_windowed` takes the window's settings in an `AppConfig`:

<!-- sample: let app = App::new(); -->
```rust
use quasar::{app::AppConfig, window::WindowConfig};

let config = AppConfig::for_window(WindowConfig {
    title: "Cave Diver".into(),
    application_id: "com.example.cave-diver".into(),
    size: (1280, 720),
    ..WindowConfig::default()
});
quasar::runtime::run_windowed(app, config)?;
```

| Field | Default | |
|---|---|---|
| `title` | `"Quasar"` | |
| `application_id` | `"quasar"` | [What the desktop calls the program](#identity-on-the-desktop) |
| `size` | 960 × 600 | In logical pixels, so the window looks the same size on a high-density screen |
| `minimum_size` | 320 × 200 | Also in logical pixels |
| `resizable` | `true` | |
| `maximized`, `fullscreen` | `false` | |
| `icon` | None | [The window's icon](#icon) |

## Changing it while the game runs

Systems read `WindowSize` and `WindowState` and write `WindowRequests`:

```rust
fn window_keys(input: Res<Input>, mut window: ResMut<WindowRequests>) {
    if input.0.pressed(Key::F11) {
        window.toggle_fullscreen();
    }
    if input.0.pressed(Key::F1) {
        window.set_size(1920, 1080);
    }
}
app.add_systems(Frame, window_keys);
```

`WindowSize` is in physical pixels, like the pointer position, and has the
`scale_factor`. `WindowState` says whether the window is `focused`, `fullscreen`,
`minimized` and `drawable` (false while nothing of it can be seen, where the system says
so). Both count as changed (`is_changed`) only when something in them did.
Requests take effect after the `Frame` schedule.

For a frame rate limit, give the least time between two frames. `None` takes it
away. The simulation keeps its tick rate:

```rust
use std::time::Duration;

fn save_power(state: Res<WindowState>, mut window: ResMut<WindowRequests>) {
    if let Some(focused) = state.focus_changed {
        let limit = (!focused).then_some(Duration::from_millis(100)); // 10 frames a second
        window.set_frame_interval(limit);
    }
}
```

To start with a limit, set `frame_interval` in `WindowedConfig`. A game that should only
slow down while nobody sees it can look at `state.minimized || !state.drawable` instead.
Wayland doesn't tell programs that they are minimized, so test both.

Going fullscreen covers the monitor with a borderless window at the desktop's
resolution. It doesn't change the monitor's mode.

### Video settings

A settings screen can also offer the monitor's own video modes (exclusive fullscreen).
Ask for the list when the screen opens, because the system takes a moment to answer.
`FullscreenState` has it from the next frame:

```rust
#[derive(Component)]
struct VideoSettings;

fn open_settings(opened: Query<(), Added<VideoSettings>>, mut window: ResMut<WindowRequests>) {
    if !opened.is_empty() {
        window.list_video_modes();
    }
}

/// The player chose a line of the list: `None` is borderless.
fn choose(screen: &FullscreenState, line: Option<usize>, window: &mut WindowRequests) {
    let mode = line.and_then(|line| screen.video_modes.get(line));
    window.set_fullscreen_mode(match mode {
        Some(mode) => FullscreenMode::Exclusive(*mode),
        None => FullscreenMode::Borderless,
    });
}

fn explain(screen: Res<FullscreenState>) {
    if screen.is_changed() && let Some(reason) = &screen.fallback {
        println!("Using borderless fullscreen: {reason}");
    }
}
app.add_systems(Frame, (open_settings, explain));
```

`VideoModeInfo` prints as `1920x1080 @ 144 Hz, 32-bit`. A mode from the player's saved
settings works too: the closest one of the same size is taken, and
`FullscreenState::mode` says which. If the monitor has none of that size, the window
becomes borderless and `fallback` says why.

Exclusive fullscreen works on X11 and Windows. Elsewhere `exclusive_unsupported` has the
reason, so you can leave the list out. `toggle_fullscreen` always goes to borderless.

## Capturing the cursor

For mouse look, capture the cursor. It is then hidden and stays in the window, and
`relative_motion()` reports the movement:

```rust
fn look(
    input: Res<Input>,
    state: Res<WindowState>,
    mut window: ResMut<WindowRequests>,
    mut cameras: Query<&mut Transform, With<Camera>>,
) {
    if input.0.mouse_pressed(MouseButton::Left) || state.focus_changed == Some(true) {
        window.capture_cursor(true);
    }
    if input.0.pressed(Key::Escape) {
        window.capture_cursor(false);
    }
    if state.cursor_captured {
        let (x, _) = input.0.relative_motion();
        for mut camera in &mut cameras {
            camera.rotation *= Quat::from_rotation_y(-0.002 * x as f32);
        }
    }
}
app.add_systems(Frame, look);
```

The cursor is released when the window loses focus, so the player can always leave.
Capture it again when focus returns, as above. When you release it, it appears in the
middle of the window. Menus made with
[game UI](game-ui.md) release the cursor while they are open and capture it again
afterwards.

## Remembering the size

Save the size when the game quits, and use it in the next `WindowConfig`:

```rust
fn remember(size: Res<WindowSize>, state: Res<WindowState>) {
    if !state.fullscreen {
        let logical = (
            (f64::from(size.width) / size.scale_factor) as u32,
            (f64::from(size.height) / size.scale_factor) as u32,
        );
        // Write `logical` to the player's settings.
    }
}
app.add_systems(Shutdown, remember);
```

[Settings](configuration.md#saving-settings) shows how to store them. A program that
owns its `GameWindow` can use `placement()` and `WindowConfig::with_placement`, which
also handle maximized windows. The position isn't saved, because Wayland doesn't tell
programs where their window is.

## Icon

Give `WindowConfig::icon` the pixels of a picture:

```rust
use quasar::window::{WindowConfig, WindowIcon};

let mut pixels = Vec::new();
for _ in 0..32 * 32 {
    pixels.extend([240, 160, 40, 255]);
}
let config = WindowConfig {
    icon: Some(WindowIcon::from_rgba(32, 32, pixels)?),
    ..WindowConfig::default()
};
```

X11 and Windows show this icon. Wayland uses the one in the installed `.desktop` file
that is named after the `application_id`, and macOS the one in the app bundle.

## Identity on the desktop

`application_id` is how the desktop recognizes the program, for grouping windows, for
matching them to a launcher and for window rules. Choose one name and don't change it.
On Linux, name the launcher after it: `com.example.cave-diver.desktop`.

- **Wayland:** it is the window's `app_id`.
- **X11:** it is the `WM_CLASS`. Quasar also sets the process id and the normal window
  type, and marks the window opaque so that compositors don't blend it.
- **Windows:** it is the window class name.
- **macOS:** the app bundle identifies the program, and the id isn't used.

Change the X11 details in `AppConfig::desktop`:

```rust
use quasar::window::{DesktopConfig, X11Identity};

let desktop = DesktopConfig {
    x11: Some(X11Identity::with_names("cave-diver", "CaveDiver")),
    ..DesktopConfig::for_application("com.example.cave-diver")
};
```

`DesktopConfig::transparent()` asks for a window that shows the desktop behind it.
If the X server refuses a property, the game prints the error and goes on.
`AppConfig::desktop_errors` can ignore such errors or stop the program instead.

## More than one window

A component game has one window. Programs that use the app runner can
[open more](app-runner.md#more-windows).

## Without components

`GameWindow` is a winit window that also keeps its input, size and focus up to date.
The [app runner](app-runner.md) creates one for you as `context.window`. In your own
winit event loop, create it and pass it every event:

```rust
use quasar_window::{GameWindow, WindowConfig};
use quasar_window::winit::{event::WindowEvent, event_loop::ActiveEventLoop};

// From `ApplicationHandler::resumed`:
fn open(event_loop: &ActiveEventLoop) -> Result<GameWindow, Box<dyn std::error::Error>> {
    GameWindow::create(event_loop, &WindowConfig::default())
}

// From `ApplicationHandler::window_event`:
fn on_event(window: &mut GameWindow, event: &WindowEvent, event_loop: &ActiveEventLoop) {
    let update = window.process(event);
    if update.close_requested {
        event_loop.exit();
    }
    if let Some(size) = update.resized {
        println!("draw at {} x {}", size.width, size.height);
    }
}
```

Pass device events to `window.process_device(&event)` too, for mouse look. Call
`window.sync_desktop()` once your graphics are set up, in case the window was
resized meanwhile. `native()` and `shared_native()` give the winit window, for
creating a surface.

[Video settings](#video-settings) work the same here, with `video_modes()` and
`set_fullscreen_mode`, which returns what came of it. `GameWindow` can also do a few
things that `WindowRequests` can't:

- `set_cursor_shape`, `set_icon`, `set_maximized` and `dark()` (whether the desktop
  uses a dark theme).
- `cursor_capture()` says how the cursor is held. Where it can't be locked, it is
  confined to the window or moved back to its center.
- `set_ime_area` tells the input method where to show its candidates.

The `clipboard` feature adds `Clipboard`, for copying and pasting text. Keep one alive
as long as the program runs, because on X11 the program that copied the text also has
to serve it. `serde` makes `WindowPlacement` serializable, and `accesskit` connects a
[desktop program's UI](desktop-programs.md) to screen readers. The default features
`x11` and `wayland` add what winit leaves out: the X11 properties above, and dropped
files and bringing a window forward on Wayland.
