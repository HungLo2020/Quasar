# Desktop programs

A launcher, an editor or another tool can use Quasar the way a game does, and
fit in with the desktop it runs on. Each part below is its own crate or
setting; take the ones you need.
[Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes)
is a small program that uses most of them, and
[Picture Shelf](https://github.com/HungLo2020/Quasar/tree/main/examples/picture-shelf)
shows the pictures and the progress bar.

![Desktop Notes: a menu, buttons with icons, a list of notes, settings and the open note](assets/desktop-notes.png)

| You want | Use |
|---|---|
| No CPU use while nothing happens | [`AppConfig::for_program`](app-runner.md#desktop-programs) |
| The window where it was, and an icon | [`WindowPlacement`, `WindowIcon`](window-identity.md#remembering-the-window-and-its-icon) |
| Settings, data and cache in the usual folders | `quasar_storage::ProgramPaths` |
| Forms, lists and long text boxes | [`quasar-ui` widgets](ui.md#widgets) |
| Dark or light like the desktop | [`quasar_desktop::Appearance`](#dark-light-and-the-accent-colour) |
| Fonts the person has installed | [`quasar_text::SystemFonts`](#installed-fonts) |
| Icons on buttons and menus | [`quasar-icons`](#icons) |
| Hundreds of covers or thumbnails | [`quasar-pictures`](#pictures-from-files) |
| A progress bar and a cancel button | [Job progress](jobs.md#progress) |
| A text or code editor, or a terminal | [Text editors and terminals](text-editors.md) |
| The desktop's file picker | [`quasar_desktop::Picker`](#file-pickers) |
| Files dropped on the window | [`FrameInput::take_dropped_files`](#files-dropped-on-the-window) |
| One window, however often it is started | [`quasar_desktop::SingleInstance`](#one-window) |
| To save the person's files without losing any | [`quasar_storage::save_file`](#saving-the-persons-files) |
| To run other programs, with their output | [`quasar_process::Run`](#running-other-programs) |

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

## Icons

An icon has a name. Put one before the text of a button or label, on its own in
a button without text, or on a menu item:

```rust
ui.set_icon(save_button, Some(Icon::new("save")))?;
ui.set_icon(play_button, Some(Icon::new("play").sized(24.0)))?;
ui.set_access_name(play_button, Some("Play".into()))?; // no text to read out
MenuItem::new("Open…", "open").icon("open").shortcut("Ctrl+O");
```

An icon has the colour of the text beside it, also when disabled;
`Icon::tinted` picks another. Turn on `quasar-ui`'s `icons` feature and prepare
them where you prepare text:

```rust
let mut icons = IconSet::builtin();
icons.add_svg("my-app", include_bytes!("my-app.svg"))?;

// Each frame, after Ui::update:
renderer.prepare_icons(&mut state, gpu, &mut textures, &ui, &mut icons)?;
```

The rows of a list can have icons too, with an indent and an arrow to fold them,
for trees, layers and files:

```rust
ui.set_list_rows(list, vec![
    ListRow { open: Some(true), icon: Some(Icon::new("folder")), ..ListRow::default() },
    ListRow { indent: 16.0, icon: Some(Icon::new("file")), ..ListRow::default() },
])?;
```

`Ui::list_row_at` says which part of which row is under the pointer, and
`Ui::set_list_drop` shows where something dragged would land.

Icons are drawn from the SVG for the window's scale, so they are sharp on every
screen. The [built-in names](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-icons/icons)
cover the usual toolbar and menu commands. For a picture in its own colours, use
`.tinted(Color::WHITE)`. The window's own icon can come from the same set:

```rust
let picture = icons.render("my-app", 64).unwrap();
config.icon = Some(WindowIcon::from_rgba(picture.size, picture.size, picture.rgba.clone())?);
```

A game with its own renderer asks `Ui::icons()` which pictures to draw and finds
them as `PaintCommand::Sprite` images.

## Pictures from files

An `Image` widget can name a file. Those in view are read and shrunk to their
size on background threads; until then, or if a file is broken, the widget shows
a plain placeholder.

![Picture Shelf: six covers in a row, one of them a placeholder, and a progress bar above](assets/picture-shelf.png)

```rust
let mut pictures = PictureLoader::new(PictureConfig {
    memory: 64 << 20, // bytes to keep
    ..Default::default()
})?;
let wake = context.wake_handle();
pictures.on_ready(move || wake.wake());

ui.set_picture(image, Some(Picture::new("covers/pong.png").cover()))?;

// Each frame, after Ui::update and before painting:
ui.load_pictures(&mut pictures);
// Where you prepare text:
renderer.prepare_pictures(&mut state, gpu, &mut textures, &mut pictures)?;
```

- `cover()` fills the widget and cuts off two sides; without it the whole picture
  shows.
- What scrolls out of view before it is loaded is skipped. Recent pictures stay
  until the memory limit is reached, then the ones unused for longest go. Those in
  view always stay.
- When the window is resized, the old size shows until the new one is ready.
- `pictures.failures()` says which files failed and why. They are not tried again
  until `pictures.forget(path)`; use that for a file that changed, too.
- PNG and JPEG files work, and with the features `webp`, `gif` and `bmp` those
  too. Photos are turned the way the camera was held. Very
  large files are refused; the limits are in `PictureConfig`.
- `with_reader` reads from somewhere else, such as an asset bundle.

Turn on `quasar-ui`'s `pictures-gpu` feature, or `pictures` if the game draws the
interface itself. Without `quasar-ui`, call `PictureLoader::want` for each picture
you show and draw the pixels your own way. When the GPU is replaced, call
`pictures.clear()`.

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

## Files dropped on the window

```rust
// In frame_update:
for drop in context.input.take_dropped_files() {
    self.open(&drop.paths, drop.position);
}
self.show_target(!context.input.hovered_files().is_empty());
```

`hovered_files` lists the files held over the window, and the cursor position
follows the drag, so what is under the cursor can light up. A program that sleeps
between events wakes up for all of this. Without `quasar-app`, call
`GameWindow::follow_files` in each frame while `files_over` is true.

Tests and agents write `cursor 40 30`, `hoverfile /tmp/a.txt` and
`dropfile /tmp/a.txt` as [input commands](tools.md#playing-the-game).

| System | |
|---|---|
| X11 | Works. Files that do not exist are not reported |
| Wayland | winit 0.30 reports nothing there, so `quasar-window` listens for drags itself (feature `wayland`, on by default). Files are always copied, never moved |
| Windows, macOS | winit names the files and Quasar asks for the pointer. Compiled, not run |

## One window

A second launch can hand its files to the window that is already open:

```rust
use quasar_desktop::{Claim, Launch, SingleInstance};

let instance = match SingleInstance::claim("org.example.notes", &Launch::current()) {
    Ok(Claim::First(instance)) => Some(instance),
    Ok(Claim::HandedOver) => return Ok(()),
    Err(error) => {
        eprintln!("{error}"); // better a second window than none
        None
    }
};

// Once there is a window:
let wake = context.wake_handle();
instance.on_launch(move || wake.wake());

// In frame_update:
for launch in instance.launches() {
    for argument in &launch.arguments {
        self.open(&launch.path(argument));
    }
    window.bring_forward(launch.token.as_deref());
}
```

- Claim before anything slow. A second launch of Desktop Notes ends after about
  5 ms.
- `launch.path` reads a relative path from the folder the second launch was made
  in.
- After a crash the next launch starts normally: the claim ends with the process.
- Only the same person's launches are heard.
- Use another name, or `claim_in` with a folder, for programs that may have one
  window for each project.

`bring_forward` passes on the click that started the second launch, which is what
desktops ask for before they let a program take the focus. Without one, for
example from a terminal, some desktops only mark the window in the task bar. On
macOS, files opened from Finder reach the running program in another way that
winit 0.30 does not pass on.

## Saving the person's files

A program's own settings can be written with `write_json`. A document belongs to
the person, so more has to stay as it was:

```rust
use quasar_storage::{FileWatch, SaveOptions, SaveProblem};

let mut file = FileWatch::new(&path)?;
let text = std::fs::read(&path)?;
// About once a second, or when the window gets the focus:
if file.check()?.is_some() {
    // Another program changed or deleted the file.
}
match file.save(&new_text, &SaveOptions::default()) {
    Ok(()) => {}
    Err(e) if e.problem == SaveProblem::Changed => {
        // Ask: `file.overwrite(..)` keeps the program's text.
    }
    Err(e) => eprintln!("{e}"),
}
```

- A failed save, for example on a full disk, leaves the old contents.
- Permissions, owner and extended attributes stay, and links are followed.
- What another program wrote in the meantime is not overwritten.
- `SaveOptions` can keep a backup (`notes.txt~`) and, after asking, replace a
  file that is marked read-only.
- `SaveError::problem` says why it did not work: changed, removed, read-only, not
  allowed, or failed.

`save_file` does one save without watching. A file with several hard links is
written in place, which is the one case where a power cut can leave it half
written; a copy of the old contents then lies beside it.

## Running other programs

```rust
use quasar_process::{Ended, Run};
use std::{process::Command, time::Duration};

let mut git = Command::new("git");
git.args(["clone", "--progress", url]).current_dir(&folder);
let clone = Run::new(git)
    .time_limit(Duration::from_secs(600))
    .on_line(move |_stream, line| { let _ = lines.send(line.to_owned()); })
    .on_end(move || wake.wake())
    .start()?;

// On the cancel button:
clone.stopper().stop();
// Later:
if let Some(done) = clone.finished() {
    match done.ended {
        Ended::Exited if done.success() => {}
        _ => eprintln!("git {done}: {}", done.err_text()),
    }
}
```

- `start` returns at once; `run` waits for the end.
- Cancelling, the time limit and dropping a running program stop everything it
  started, not only the first process.
- `input` gives it something to read. The output is kept too, up to a limit.
- `find_program` finds a program without ever running one from the folder that
  happens to be open.

## Drawing only when needed

`AppConfig::for_program` draws when you ask, so ask when the picture changed and
sleep until the next change that needs no input, such as the caret's blink:

```rust
let picture = ui.paint_list(&measure);
if picture != self.shown {
    self.shown = picture;
    context.request_redraw();
}
if let Some(seconds) = ui.next_change() {
    context.wake_after(Duration::from_secs_f32(seconds.max(1.0 / 60.0)));
}
```

Give `Ui::update` all of `context.elapsed`, also after a long sleep, or the caret
blinks too slowly.

## Weak or missing graphics drivers

A window needs Vulkan or OpenGL on Linux, Direct3D 12 on Windows and Metal on
macOS. Mesa's software drawing is enough for a program like this. With nothing
at all, `FrameSurface::for_window` fails with a message that says what to
install; print it or put it in your own error dialog.

## What it costs

Desktop Notes, release build, on Linux with software drawing only (no graphics
card, 22 December 2026):

| | Untouched window | Open note, caret blinking |
|---|---:|---:|
| Start to first picture | 0.13 to 0.3 s | 0.2 to 0.5 s |
| CPU while idle (one core) | 0% | 3 to 6% |
| Memory | 128 to 149 MB | 129 to 155 MB |

About 55 MB of the memory is the program itself; most of the rest is Mesa's
software driver, which a computer with a graphics card does not load. The program
file is 23 MB. `examples/desktop-notes/budgets.json` keeps limits on all of
these, and the full checks measure them.

Picture Shelf scrolls through 1,000 covers (400 by 600 pixels each) in 600 frames
on the same computer: half of the frames take about 17 ms and 99 of 100 under
27 ms, drawing in software, and the covers never take more than their 32 MB.

## What has been tested

The Linux parts run in the full checks against a stand-in portal, and the
window parts under X11. Dropped files and bringing the window forward were also
tried by hand on Wayland, in Sway 1.9 with a GTK program as the other side. The
Windows and macOS parts are compiled but have not
been run.
