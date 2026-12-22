# Desktop programs

A launcher, an editor or another tool can use Quasar the way a game does, and
fit in with the desktop it runs on. Each part below is its own crate or
setting; take the ones you need.

| You want | Use |
|---|---|
| No CPU use while nothing happens | [`AppConfig::for_program`](app-runner.md#desktop-programs) |
| The window where it was, and an icon | [`WindowPlacement`, `WindowIcon`](window-identity.md#remembering-the-window-and-its-icon) |
| Settings, data and cache in the usual folders | `quasar_storage::ProgramPaths` |
| Forms, lists and long text boxes | [`quasar-ui` widgets](ui.md#widgets) |
| Dark or light like the desktop | [`quasar_desktop::Appearance`](#dark-light-and-the-accent-colour) |
| Fonts the person has installed | [`quasar_text::SystemFonts`](#installed-fonts) |
| The desktop's file picker | [`quasar_desktop::Picker`](#file-pickers) |

## Dark, light and the accent colour

`AppearanceWatch` reads what the person chose in the desktop's settings and
follows changes. `Theme::for_desktop` turns it into a theme.

```rust
let wake = context.wake_handle();
let watch = AppearanceWatch::start(move || wake.wake());

let theme = |look: &Appearance| {
    let accent = look.accent.map(|[r, g, b]| Color::rgb(r, g, b));
    Theme::for_desktop(look.dark_or(true), accent)
};
ui.theme = theme(&watch.now());

// In frame_update:
if let Some(look) = watch.take_change() {
    ui.theme = theme(&look);
    context.request_redraw();
}
```

An accent that would be hard to read is moved toward the text colour until it
is not. `Theme::light()` and `Theme::modern()` are the two bases, and
`Theme::with_accent` works on any theme.

`Appearance` also has the desktop's fonts and whether it asks for high
contrast. Anything a desktop does not say is `None`.

- **Linux:** read from the desktop portal (`xdg-desktop-portal`), which KDE and
  GNOME ship. Without one everything is `None`. A desktop that is slow to
  answer never holds up the start: `start` waits at most 250 ms, and the look
  then arrives as a change.
- **Windows and macOS:** use `GameWindow::dark()` for dark or light, and winit's
  `ThemeChanged` event for a change. `Appearance` says nothing there yet.

## Installed fonts

A game ships its fonts, so text looks the same everywhere. A desktop program
usually wants the person's own font, and has to show file names in any script.
Turn on `quasar-text`'s `system-fonts` feature:

```rust
let system = SystemFonts::scan();
let mut fonts = FontStack::new();
fonts.with_system_fonts(&system);
let engine = fonts.build("en-US")?;
```

Fonts you add yourself come first; the installed ones fill in what is missing.
The default family is the desktop's own unless you set one.
`system.find("Cantarell")` looks a name up, such as the one in
`Appearance::font`, and `system.families()` lists what is installed, with
fixed-width families marked, for a font menu. Font files are opened only when
used. Scanning takes some milliseconds, so keep the `SystemFonts` rather than
scan again.

## File pickers

```rust
let wake = context.wake_handle();
let request = PickRequest::new(PickKind::OpenFile)
    .title("Open a note")
    .filter("Notes", &["txt", "md"])
    .parent(window.portal_parent());
self.pick = Some(self.picker.ask(request, move || wake.wake()));

// In frame_update:
if let Some(answer) = self.pick.as_mut().and_then(|pick| pick.take()) {
    self.pick = None;
    match answer {
        Ok(paths) if paths.is_empty() => {} // cancelled
        Ok(paths) => self.open(&paths[0]),
        Err(error) => self.show_error(error),
    }
}
```

`PickKind` is `OpenFile`, `OpenFiles`, `Folder` or `Save`. The window keeps
running while the picker is open. On Linux this is the desktop's own picker,
through the portal; on Windows and macOS it is the system's. Where there is no
picker the answer is `PickerError::Unavailable`: offer a text box for the path.

A save picker returns the path as the person left it. Add the file extension
yourself if it is missing.

**Tests and agents** answer in advance, and no picker opens:

- `Picker::scripted([vec!["/tmp/a.txt".into()], vec![]])` picks a file, then
  cancels.
- `QUASAR_PICKER_ANSWERS=answers.txt` does it for a finished program: one line
  for each question, tabs between several paths, an empty line to cancel. Lines
  can be added while the program runs.

## What has been tested

The Linux parts run in the full checks against a stand-in portal, and the
window parts under X11. The Windows and macOS parts are compiled but have not
been run.
