# quasar-window

Standalone native windows and device input. Applications own the event loop.
`winit` is re-exported so callers can handle every native event and use its
ordinary `ApplicationHandler`, rather than entering a Quasar-specific runner.

## Desktop identity and compositor hints

`GameWindow::create` preserves the existing `WindowConfig` API and applies
an opaque desktop policy derived from `application_id`. Use
`GameWindow::create_with_desktop` when a game needs distinct X11
instance/class names or an actually transparent surface. On X11 the crate
writes `WM_CLASS` through winit before the window is mapped, then applies
`_NET_WM_PID`, `_NET_WM_WINDOW_TYPE_NORMAL`,
`_NET_WM_WINDOW_OPACITY` and the physical-size `_NET_WM_OPAQUE_REGION`
immediately after native creation. This happens before the caller creates a
VulkanicGAL presenter or any other graphics API.

Wayland uses winit's `xdg_toplevel.app_id`; Windows uses a Win32 class name;
macOS keeps bundle identity. X11-only properties are not fabricated on those
platforms, and `desktop_capabilities` reports what is compiled. The default
`x11` feature is the only path that adds `x11rb`, and its dependencies are
target-gated to Linux.

Resize, DPI and fullscreen updates are reconciled by `GameWindow::process`
from the current physical drawable size, so games do not poll or repair
compositor metadata themselves. `GameWindow::sync_desktop` provides the same
reconciliation immediately after caller-owned graphics initialization.

The repository document `docs/window-identity.md` contains the reference-game
audit, property contract, migration examples and native X11/KWin validation
procedure.

## Remembered size and icon

`GameWindow::placement` and `WindowConfig::with_placement` reopen a window as it
was left (feature `serde` saves it). `WindowConfig::icon` sets the window icon.

## Dropped files and coming to the front

Files dragged onto the window arrive in `GameWindow::input` with the place they
were let go. `GameWindow::bring_forward` raises the window for another launch of
the program. winit does neither on Wayland, so the default feature `wayland` does.
Guide: [Desktop programs](../../docs/desktop-programs.md#files-dropped-on-the-window).

## Using it

```toml
[dependencies]
quasar-window = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `window` feature (`quasar::window`).

Guide: [Window identity](../../docs/window-identity.md). All crates: [docs/crates.md](../../docs/crates.md).
