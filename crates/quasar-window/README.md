# quasar-window

A [winit](https://github.com/rust-windowing/winit) window that also tracks input,
fullscreen, cursor capture and focus. It gives the desktop the right name and icon for the
program. It doesn't draw: hand the window to a renderer.

```rust
use quasar_window::{GameWindow, WindowConfig};
use quasar_window::winit::{event::WindowEvent, event_loop::ActiveEventLoop};

fn open(event_loop: &ActiveEventLoop) -> Result<GameWindow, Box<dyn std::error::Error>> {
    GameWindow::create(event_loop, &WindowConfig {
        title: "Cave Diver".into(),
        application_id: "com.example.cave-diver".into(),
        ..WindowConfig::default()
    })
}

fn on_event(window: &mut GameWindow, event: &WindowEvent, event_loop: &ActiveEventLoop) {
    if window.process(event).close_requested {
        event_loop.exit();
    }
}
```

```toml
quasar-window = { git = "https://github.com/HungLo2020/Quasar" }
```

[`quasar-app`](../quasar-app/README.md) runs the event loop for you.

| Feature | |
|---|---|
| `x11`, `wayland` (default) | What winit leaves out on Linux, such as X11 window properties and dropped files on Wayland |
| `clipboard` | Copy and paste text |
| `serde` | Save a window's size with `WindowPlacement` |
| `accesskit` | Screen readers |
| `diagnostics` | Logs window events |

Guide: [Windows](../../docs/windows.md)
