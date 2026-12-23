# quasar-app

A loop for programs that don't use components. You implement `Application`, and
`quasar-app` opens the window, collects input, runs ticks at a fixed rate and calls you
back to draw. It has no renderer of its own. The same application also runs without a
window, for tests.

```rust
use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
use quasar_input::Key;
use quasar_window::WindowConfig;

struct Game {
    x: f32,
}

impl Application for Game {
    type Error = std::io::Error;

    fn tick(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        if context.input.held(Key::KeyD) {
            self.x += 0.1;
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        // Draw into the window with a renderer of your choice.
        Ok(Flow::Continue)
    }
}

impl DesktopApplication for Game {}

run(Game { x: 0.0 }, AppConfig::for_window(WindowConfig::default()))?;
```

```toml
quasar-app = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `desktop` (default) | Windows. Turn it off for a server that only uses `run_headless`. |
| `accesskit` | Screen readers |

Games made of components use [`quasar-runtime`](../../docs/runtime.md) instead.

Guide: [App runner](../../docs/app-runner.md)
