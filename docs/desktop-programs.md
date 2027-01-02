# Desktop programs

You can use Quasar for launchers, mod managers, level tools and other desktop
programs, not just games. This page covers what such a program needs from the
desktop: its theme and fonts, file dialogs, icons, saving documents and running
other programs.

[Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes)
is a small program that uses most of this.

![Desktop Notes: a menu, buttons with icons, a list of notes, settings and the open note](assets/desktop-notes.png)

A program like this usually runs on `quasar-app` and `quasar-ui`, without the ECS.
See [App runner](app-runner.md) for the window and the main loop and [UI
library](ui.md) for widgets. The other parts are separate crates, and features of
`quasar`:

| For | Crate | Feature of `quasar` |
|---|---|---|
| Theme, file dialogs, single instance | `quasar-desktop` | `desktop-services` |
| Installed fonts | `quasar-text`, feature `system-fonts` | `system-fonts` |
| Icons | `quasar-icons` | `icons` |
| Covers and thumbnails | `quasar-pictures` | `pictures` |
| Saving documents, standard folders | `quasar-storage` | `storage` |
| Opening files and links | `quasar-desktop` | `desktop-services` |
| Running other programs | `quasar-process` | `process` |
| A text editor or a terminal | [Text editors and terminals](text-editors.md) | |

**Linux is the primary runtime test platform.** The automated desktop checks include
X11 windows under Xvfb and headless application tests. These do not establish native
Wayland compositor behavior. Windows and macOS have compile checks, not equivalent
runtime coverage. See [platform verification](getting-started.md#platforms-and-toolchains).

## Sleeping while idle

Start from `AppConfig::for_program`. Its event-driven loop waits when idle and
redraws on request instead of running a continuous game frame loop. OS events, timers
and background tasks can still wake it; this reduces idle work rather than promising
zero CPU use for the whole process:

<!-- sample:
use std::time::Duration; let mut shown = Vec::new(); let measure: &quasar_ui::ShapedTextMeasure = todo!();
let context: &mut quasar_app::AppContext<'_> = todo!(); let ui: &quasar_ui::Ui = todo!(); -->
```rust
// In frame_update, after Ui::update:
let picture = ui.paint_list(measure);
if picture != shown {
    shown = picture;
    context.request_redraw();
}
// Wake up for the next change without input, such as a blinking caret.
if let Some(seconds) = ui.next_change() {
    context.wake_after(Duration::from_secs_f32(seconds.max(1.0 / 60.0)));
}
```

Pass the full `context.elapsed` to `Ui::update`, also after a long sleep. When a
background thread has something to show, call `wake` on a handle from
`context.wake_handle()`. The samples below use that a lot.

A window needs Vulkan or OpenGL on Linux, Direct3D 12 on Windows or Metal on macOS.
A compatible Mesa software adapter can render without a physical GPU, but availability
and performance depend on the platform and workload. Headless application tests do
not establish working window presentation. If there is no suitable adapter,
`FrameSurface::for_window` returns an error; show it to the user.

## Standard folders

`ProgramPaths` finds the user's folders for settings, data and caches on each
system:

```rust
let paths = quasar_storage::ProgramPaths::discover("notes")?;
let settings = paths.config.join("settings.json"); // ~/.config/notes/settings.json
```

| Field | For |
|---|---|
| `config` | Settings |
| `data` | Files the program can't recreate |
| `state` | Window size, recent files, logs |
| `cache` | Files the program can recreate |

`write_json` and `write_atomic` create missing folders and never leave a half-written
file. To reopen the window where it was, save `GameWindow::placement()` and pass it
to `WindowConfig::with_placement`.

## Dark mode and accent color

`AppearanceWatch` reads the desktop's settings and follows changes.
`Theme::for_desktop` turns them into a UI theme:

<!-- sample:
use quasar_ui::{Color, Theme}; use quasar_desktop::{Appearance, AppearanceWatch};
let context: &mut quasar_app::AppContext<'_> = todo!(); let ui: &mut quasar_ui::Ui = todo!(); -->
```rust
let wake = context.wake_handle();
let watch = AppearanceWatch::start(move || wake.wake());

let theme = |look: &Appearance| {
    let accent = look.accent.map(|[r, g, b]| Color::rgb(r, g, b));
    Theme::for_desktop(look.dark_or(true), accent)
};
ui.set_theme(theme(&watch.now()));

// In frame_update:
if let Some(look) = watch.take_change() {
    ui.set_theme(theme(&look));
    context.request_redraw();
}
```

If the accent color is hard to read on the background, the theme adjusts it.
`Theme::with_accent` applies an accent to any other theme. `Appearance` also has the
desktop's fonts and its high-contrast setting. Settings the desktop doesn't report
are `None`.

On Linux this uses the desktop portal (`xdg-desktop-portal`), which KDE and GNOME
include. On Windows and macOS use `GameWindow::dark()`, and winit's `ThemeChanged`
event for changes; there is no accent color there yet.

## Installed fonts

Games ship their fonts. A desktop program usually uses the user's font, and has to
show file names in any script:

```rust
use quasar_text::{FontStack, SystemFonts};

let system = SystemFonts::scan();
let mut fonts = FontStack::new();
fonts.with_system_fonts(&system);
let engine = fonts.build("en-US")?;
```

Fonts you add to the stack yourself take priority. `system.find("Cantarell")` looks
up a family, such as the one in `Appearance::font`, and `system.families()` lists all
of them for a font menu, with fixed-width ones marked. Scanning takes a few
milliseconds, so keep the `SystemFonts`.

## Icons

`quasar-icons` has [about 70 line icons](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-icons/icons)
for common toolbar and menu commands, and you can add SVG files of your own. Put one
on a button, a label, a menu item or a list row by name:

<!-- sample:
use quasar_ui::{Icon, menu::MenuItem};
let ui: &mut quasar_ui::Ui = todo!(); let save_button: quasar_ui::NodeId = todo!(); let play_button = save_button; -->
```rust
ui.set_icon(save_button, Some(Icon::new("save")))?;
ui.set_icon(play_button, Some(Icon::new("play").sized(24.0)))?;
ui.set_access_name(play_button, Some("Play".into()))?; // for screen readers
let open = MenuItem::new("Open…", "open").icon("open");
```

An icon takes the color of the text beside it. `Icon::tinted` sets another one; use
`Color::WHITE` for a picture with colors of its own. Turn on `quasar-ui`'s `icons`
feature and prepare the icons where you prepare the text:

<!-- sample:
use quasar_icons::IconSet; use quasar_window::WindowIcon;
let ui: &quasar_ui::Ui = todo!(); let renderer: &mut quasar_ui::UiRenderer = todo!();
let (mut state, gpu, mut textures): (quasar_render_2d::RenderState2D, &quasar_frame::Gpu, quasar_render_2d::Textures) = todo!();
let svg: &[u8] = todo!(); let mut config: quasar_window::WindowConfig = todo!(); -->
```rust
let mut icons = IconSet::builtin();
icons.add_svg("my-app", svg)?;

// Each frame, after Ui::update:
renderer.prepare_icons(&mut state, gpu, &mut textures, &ui, &mut icons)?;

// The icon of the window:
let picture = icons.render("my-app", 64).unwrap();
config.icon = Some(WindowIcon::from_rgba(picture.size, picture.size, picture.rgba.clone())?);
```

`Ui::set_list_rows` gives the rows of a list an icon, an indent and an arrow to fold
them, for trees of files or layers. `Ui::list_row_at` says which part of a row is
under the pointer, and `Ui::set_list_drop` marks where a dragged row will land.

Keyboard shortcuts for the commands of a menu are in the
[UI guide](ui.md#keyboard-shortcuts).

## Pictures from files

`PictureLoader` loads and scales covers, thumbnails and screenshots in the
background, for lists of hundreds of them. An `Image` widget shows a placeholder
until its picture is ready:

![Picture Shelf: six covers in a row, one of them a placeholder, and a progress bar above](assets/picture-shelf.png)

<!-- sample:
use quasar_ui::Picture; use quasar_pictures::{PictureConfig, PictureLoader};
let context: &mut quasar_app::AppContext<'_> = todo!(); let ui: &mut quasar_ui::Ui = todo!(); let image: quasar_ui::NodeId = todo!();
let renderer: &mut quasar_ui::UiRenderer = todo!();
let (mut state, gpu, mut textures): (quasar_render_2d::RenderState2D, &quasar_frame::Gpu, quasar_render_2d::Textures) = todo!(); -->
```rust
let mut pictures = PictureLoader::new(PictureConfig::default())?;
let wake = context.wake_handle();
pictures.on_ready(move || wake.wake());

ui.set_picture(image, Some(Picture::new("covers/pong.png").cover()))?;

// Each frame, after Ui::update and before painting:
ui.load_pictures(&mut pictures);
// Where you prepare the text:
renderer.prepare_pictures(&mut state, gpu, &mut textures, &mut pictures)?;
```

`cover()` fills the widget and crops the picture; without it the whole picture
shows. Only pictures in view are loaded. Others are kept until they exceed
`PictureConfig::memory`, 128 MB by default.

A broken file fails once and appears in `failures()`. Call `forget(path)` to load a
file again, also after it changed. PNG and JPEG always work; the features `webp`,
`gif` and `bmp` add more. `PictureLoader::with_reader` loads from something other
than files.

This needs `quasar-ui`'s `pictures-gpu` feature, which `quasar`'s `pictures` turns
on. With your own UI, call `PictureLoader::want` for each picture you show.
[Picture Shelf](https://github.com/HungLo2020/Quasar/tree/main/examples/picture-shelf)
is a complete example, with a progress bar for a [background job](jobs.md).

## File pickers

`Picker` opens the desktop's own dialogs. The window keeps running while one is open:

<!-- sample:
use quasar_desktop::{Pick, Picker, PickKind, PickRequest};
fn open(p: &std::path::Path) {} fn show_error(e: quasar_desktop::PickerError) {}
let context: &mut quasar_app::AppContext<'_> = todo!(); let window: &quasar_window::GameWindow = todo!(); -->
```rust
let picker = Picker::system();
let wake = context.wake_handle();
let request = PickRequest::new(PickKind::OpenFile)
    .title("Open a note")
    .filter("Notes", &["txt", "md"])
    .parent(window.portal_parent());
let mut pick = Some(picker.ask(request, move || wake.wake()));

// In frame_update:
if let Some(answer) = pick.as_mut().and_then(|pick| pick.take()) {
    pick = None;
    match answer {
        Ok(paths) if paths.is_empty() => {} // canceled
        Ok(paths) => open(&paths[0]),
        Err(error) => show_error(error),
    }
}
```

`PickKind` is `OpenFile`, `OpenFiles`, `Folder` or `Save`. A save dialog returns the
path as the user typed it, so add a missing file extension yourself. If the desktop
has no picker, the answer is `PickerError::Unavailable`; offer a text field for the
path instead.

For tests, `Picker::scripted` takes the answers in advance. To script a finished
program, set `QUASAR_PICKER_ANSWERS` to a text file with one answer a line: a path,
several paths separated by tabs, or nothing to cancel.

## Files dropped on the window

<!-- sample:
fn open(p: &[std::path::PathBuf]) {} fn highlight(on: bool) {}
let context: &mut quasar_app::AppContext<'_> = todo!(); -->
```rust
// In frame_update:
for drop in context.input.take_dropped_files() {
    open(&drop.paths); // drop.position is where they landed
}
highlight(!context.input.hovered_files().is_empty());
```

`hovered_files` lists files that are being dragged over the window, and the cursor
position follows the drag. If you use `quasar-window` without `quasar-app`, call
`GameWindow::follow_files` each frame while `files_over` is true.

Dropping works on X11 and Wayland. On Wayland it needs `quasar-window`'s `wayland`
feature, which is on by default.

## Single instance

`SingleInstance` lets a second launch hand its files to the window that is already
open:

<!-- sample:
fn open(p: &std::path::Path) {}
let context: &mut quasar_app::AppContext<'_> = todo!(); let window: &quasar_window::GameWindow = todo!(); -->
```rust
use quasar_desktop::{Claim, Launch, SingleInstance};

// First thing in main:
let instance = match SingleInstance::claim("org.example.notes", &Launch::current()) {
    Ok(Claim::First(instance)) => instance,
    Ok(Claim::HandedOver) => return Ok(()), // the open window has the files now
    Err(error) => return Err(error.into()), // or open a second window
};

// Once there is a window:
let wake = context.wake_handle();
instance.on_launch(move || wake.wake());

// In frame_update:
for launch in instance.launches() {
    for argument in &launch.arguments {
        open(&launch.path(argument)); // relative to the second launch's folder
    }
    window.bring_forward(launch.token.as_deref());
}
```

After a crash the next launch works normally. For one window per project, use a
different name for each or `claim_in` with the project's folder. Some desktops don't
let a program take the focus and highlight it in the taskbar instead. On macOS, files
opened from Finder don't reach a program that is already running.

## Saving documents

`write_json` is enough for your own settings. For the user's files, use `FileWatch`. It
notices when another program changes the file, and doesn't save over that:

<!-- sample:
let path = std::path::Path::new("a.txt"); let new_text: Vec<u8> = todo!(); -->
```rust
use quasar_storage::{FileWatch, SaveOptions, SaveProblem};

let mut file = FileWatch::new(path)?;
let text = file.read()?; // None when there is no file yet

// About once a second, or when the window gets the focus:
if file.check()?.is_some() {
    // Another program changed or deleted the file: load it again or ask.
}

match file.save(&new_text, &SaveOptions::default()) {
    Ok(()) => {}
    Err(e) if e.problem == SaveProblem::Changed => {
        // Ask the user which text to keep.
    }
    Err(e) => eprintln!("{e}"),
}
```

`save` only replaces the contents that your text was made from (`base()`), which are those
last read or saved. You can keep checking while the user decides; the save is refused until
you answer with one of these:

| Call | What it does |
|---|---|
| `read()` | Loads the file again. Use it when nothing is unsaved, or when the user takes the other text |
| `accept()` | Keeps your text: the next save may replace what the last check has seen. If the file has changed again since then, that save is refused too |
| `overwrite(..)` | Saves over whatever is there |

`set_base` is for a draft from the last run, which was made from older contents.
`save_file` does a single save without a `FileWatch`. Its `Expect` says what it may replace.

Expected-version saves of a file by cooperating `quasar_storage` callers coordinate final
publication on the same computer, where file locks are supported. When two writers expect
the same contents and one changes them, the other gets `SaveProblem::Changed`. If a writer
holds the turn for over two seconds, a careful save fails with `SaveProblem::Busy`; try
again later. `Expect::Anything` (including `overwrite`) may proceed after that timeout.
Other programs that don't use this coordination, other computers on a shared folder and
filesystems without supported locks do not provide this isolation. The expected-version
check cannot make their overlapping writes atomic.

The ordinary atomic replacement path stages new bytes before replacing the file. A file
with several hard links, or one that cannot be replaced while preserving its metadata,
may instead be written in place. The writer keeps a `.before-*` copy in the destination
folder or a temporary directory while doing so. That recovery copy is not a guarantee
against every crash or multi-file publication failure. `free_space(path)` returns how many
bytes are left, so you can warn earlier.
A program that is killed while saving can leave a `.saving-*.tmp` file behind.
`remove_unfinished_saves(folder)` deletes those that no running program is writing.

Permissions, owner and links are kept where supported. `SaveOptions` can keep a backup
(`notes.txt~`) and replace a file that is marked read-only. The optional backup is prepared
before the final publication check; it is not an independently versioned transaction with
the primary. Keep separate recovery copies for documents edited by multiple programs.

Quitting saves too, and that can fail. Save in `close_requested`, and return `false` when
something could not be saved, so that the window stays and you can ask. In the same way, a
command line that could not save should end with an error. Desktop Notes does both.

### Large files in pieces

`NewFile` takes contents that don't fit in memory, such as an export or a backup. The
file appears under its name once it is complete, and a dropped one leaves nothing behind.
`finish` replaces a file with that name. `finish_with` can keep it:

<!-- sample:
let folder = std::path::Path::new("backups"); let pieces: Vec<Vec<u8>> = vec![]; -->
```rust
use quasar_storage::{FinishError, FinishOptions, NewFile};
use std::io::Write;

let mut file = NewFile::create(&folder.join("monday.zip"))?;
for piece in &pieces {
    file.write_all(piece)?;
}
let options = FinishOptions { replace: false, durable: true };
match file.finish_with(options) {
    Ok(()) => {}
    // The name is taken or the disk failed. `file` still has all its contents, so you
    // can call `set_name` and finish it again.
    Err(FinishError::NotPlaced { file, error }) => eprintln!("{error}: {file:?}"),
    // It is there and whole. `left.sync()` tries the rest again.
    Err(FinishError::NotDurable(left)) => eprintln!("{left}"),
}
```

For a name conflict, give `set_name` another filename and finish again. It refuses paths
and `..`, so the file stays in the folder that it was made for.

With `durable`, `finish_with` syncs the file before publishing it and attempts to sync
its parent directory and ancestors on the same filesystem. On an inaccessible ancestor,
a permission-denied error can be ignored. Windows does not support these directory
syncs through this API; a directory sync failure that is reported returns `NotDurable`
after publication, not `NotPlaced`. Retry with `left.sync()` rather than rewriting the
file. These are filesystem durability barriers, not a guarantee against every storage
device or power failure.

## Opening files and links

`Opener` opens a folder in the file manager, a picture in the viewer or a link in the
browser, whichever programs the user has chosen:

<!-- sample:
use std::path::Path; let save_folder = Path::new("."); -->
```rust
use quasar_desktop::Opener;

let opener = Opener::system();
opener.open_path(save_folder)?;
opener.open_link("https://example.org")?;
```

`open_path` fails if nothing is there, and `open_link` if the text isn't a link. `Ok` means
that the system accepted the request, not that a window has appeared. Each call can take up
to a quarter of a second per program it tries.

It opens whatever you pass. Opening a program runs it, and a link can start other programs
than the browser. For links from other people, allow only `https:` and ask first.

In tests, `Opener::recorded()` opens nothing, and `opened()` lists what it was asked for. This
was tested on Linux with a stand-in for `xdg-open`. The code for Windows and macOS has only been
compiled.

## Running other programs

`Run` starts a program without blocking and gives you its output line by line:

<!-- sample:
let (lines, output) = std::sync::mpsc::channel::<String>(); let context: &mut quasar_app::AppContext<'_> = todo!(); let wake = context.wake_handle(); let url = ""; let folder = std::path::PathBuf::new(); -->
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

// In frame_update:
if let Some(done) = clone.finished() {
    match done.ended {
        Ended::Exited if done.success() => {}
        _ => eprintln!("git {done}: {}", done.err_text()),
    }
}

// On the cancel button:
clone.stopper().stop();
```

Stopping it, reaching the time limit and dropping `clone` also stop every program that
it started. `run()` blocks until the end instead, and `input` sends text to the
program.

`find_program("git")` looks a program up in `PATH`. It skips relative entries, so
opening an untrusted folder can't run a program from it.
