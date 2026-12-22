# quasar-desktop

What a desktop program asks of the desktop it runs on.

- `Appearance`, `AppearanceWatch`: dark or light, the accent colour, high
  contrast and the chosen fonts, now and when they change.
- `Picker`: the desktop's own dialogs to open files, pick a folder or save.
  Asking does not block, and tests and agents can give the answers in advance.
- `SingleInstance`: one running copy. A second launch hands its files to the
  first and ends.

On Linux the first two use the desktop portal over D-Bus, so there is no toolkit to link.
File pickers on Windows and macOS are the system's own; dark or light there
comes from `quasar_window::GameWindow::dark`. None of it has been run there yet,
only compiled.

The crate needs no window, renderer or other Quasar crate. How to use it:
[docs/desktop-programs.md](../../docs/desktop-programs.md).

## Using it

```toml
[dependencies]
quasar-desktop = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `desktop-services` feature (`quasar::desktop_services`).

All crates: [docs/crates.md](../../docs/crates.md).

## Tests

```sh
cargo test -p quasar-desktop
QUASAR_DBUS_TESTS=1 dbus-run-session --config-file crates/quasar-desktop/tests/bus.conf \
    -- cargo test -p quasar-desktop --test portal
```

The second runs the portal client against a small portal on a private message
bus. It never talks to your desktop.
