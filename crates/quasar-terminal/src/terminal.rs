use crate::{
    input::InputQueue,
    keys::{Key, Pointer, PointerKind, encode_key, encode_paste, encode_pointer},
    osc7::FolderReports,
    view::{CursorShape, Palette, TermCell, TermView},
};
use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, Term, TermMode, cell::Flags},
    vte::ansi::{self, Processor, Rgb, StdSyncHandler, Timeout},
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Longest title kept, in characters.
const TITLE: usize = 120;
/// How long the last output is waited for once the program has ended while
/// something else keeps the terminal open.
const LAST_OUTPUT: Duration = Duration::from_millis(300);
/// How long a program has to end after its terminal was closed.
const GRACE: Duration = Duration::from_secs(1);
/// Pieces of output that may wait to be read into the screen.
const WAITING: usize = 16;

/// How to start a [`Terminal`].
#[derive(Clone)]
pub struct TerminalOptions {
    /// The folder to start in.
    pub cwd: PathBuf,
    /// A program and its arguments; the user's shell when empty.
    pub command: Vec<String>,
    /// More environment variables.
    pub env: Vec<(String, String)>,
    pub cols: usize,
    pub lines: usize,
    /// Lines kept above the screen.
    pub scrollback: usize,
    pub palette: Palette,
    /// Called on another thread when something changed after the last
    /// [`Terminal::poll`]: wake the window there.
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self {
            cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
            command: Vec::new(),
            env: Vec::new(),
            cols: 80,
            lines: 24,
            scrollback: 10_000,
            palette: Palette::default(),
            wake: None,
        }
    }
}

impl std::fmt::Debug for TerminalOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalOptions")
            .field("cwd", &self.cwd)
            .field("command", &self.command)
            .field("cols", &self.cols)
            .field("lines", &self.lines)
            .field("scrollback", &self.scrollback)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    cols: usize,
    lines: usize,
}

impl Size {
    /// What programs and the emulator can cope with.
    fn new(cols: usize, lines: usize) -> Self {
        Self {
            cols: cols.clamp(2, 4096),
            lines: lines.clamp(1, 4096),
        }
    }

    fn pty(self) -> PtySize {
        PtySize {
            rows: self.lines as u16,
            cols: self.cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// What the program said that is not on the screen.
struct Said {
    title: Option<String>,
    clipboard: Option<String>,
    bells: u64,
    cwd: Option<PathBuf>,
    exit: Option<i32>,
    palette: Palette,
    size: Size,
    last_output: Instant,
}

struct Shared {
    said: Mutex<Said>,
    input: InputQueue,
    revision: AtomicU64,
    /// The application was woken and has not looked yet.
    woken: AtomicBool,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Shared {
    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if !self.woken.swap(true, Ordering::AcqRel)
            && let Some(wake) = &self.wake
        {
            wake();
        }
    }
}

/// Hears the emulator while it reads output.
#[derive(Clone)]
struct Listener(Arc<Shared>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let shared = &self.0;
        // Answers that do not fit are lost, like on a slow line.
        let answer = |text: String| {
            let _ = shared.input.send(text.as_bytes());
        };
        match event {
            Event::PtyWrite(text) => answer(text),
            Event::Title(title) => {
                let title: String = title.chars().filter(|c| !c.is_control()).collect();
                let title: String = title.trim().chars().take(TITLE).collect();
                shared.said().title = Some(title).filter(|t| !t.is_empty());
            }
            Event::ResetTitle => shared.said().title = None,
            Event::ClipboardStore(_, text) => shared.said().clipboard = Some(text),
            Event::ColorRequest(i, format) => {
                let [r, g, b] = shared.said().palette.numbered(i);
                answer(format(Rgb { r, g, b }));
            }
            Event::TextAreaSizeRequest(format) => {
                let size = shared.said().size;
                answer(format(WindowSize {
                    num_lines: size.lines as u16,
                    num_cols: size.cols as u16,
                    cell_width: 8,
                    cell_height: 16,
                }));
            }
            Event::Bell => shared.said().bells += 1,
            // A program may not read the clipboard: it could be a stranger's.
            Event::ClipboardLoad(..)
            | Event::MouseCursorDirty
            | Event::CursorBlinkingChange
            | Event::Wakeup
            | Event::Exit
            | Event::ChildExit(_) => {}
        }
    }
}

type Emulator = Arc<FairMutex<Term<Listener>>>;

/// A program running in a terminal, usually a shell.
///
/// Threads run it and read its output. An application draws
/// [`view`](Self::view) when [`poll`](Self::poll) says that something
/// changed. A script or an AI agent writes with [`write`](Self::write),
/// waits with [`settle`](Self::settle) and reads [`text`](Self::text).
///
/// Dropping it closes the terminal and ends the program.
pub struct Terminal {
    term: Emulator,
    shared: Arc<Shared>,
    /// `None` once closed.
    master: Option<Box<dyn MasterPty + Send>>,
    process: Option<u32>,
    program: String,
    size: Size,
    cwd: PathBuf,
    seen: u64,
    selecting: bool,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("program", &self.program)
            .field("process", &self.process)
            .field("exit_code", &self.exit_code())
            .finish_non_exhaustive()
    }
}

/// The user's shell.
fn shell() -> String {
    #[cfg(windows)]
    for name in ["pwsh.exe", "powershell.exe"] {
        if let Some(path) = quasar_process::find_program(name) {
            return path.to_string_lossy().into_owned();
        }
    }
    CommandBuilder::new_default_prog().get_shell()
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(run)
        .map(|_| ())
}

impl Terminal {
    pub fn start(options: TerminalOptions) -> io::Result<Self> {
        let size = Size::new(options.cols, options.lines);
        let failed =
            |what: &str, e: &dyn std::fmt::Display| io::Error::other(format!("{what}: {e}"));
        let pty = native_pty_system()
            .openpty(size.pty())
            .map_err(|e| failed("no terminal could be opened", &e))?;
        let mut words = options.command;
        if words.is_empty() {
            words.push(shell());
        }
        let program = words[0].clone();
        let mut command = CommandBuilder::new(&program);
        command.args(&words[1..]);
        command.cwd(&options.cwd);
        for (name, value) in quasar_process::clean_environment() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            }
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        for (name, value) in &options.env {
            command.env(name, value);
        }
        let mut child = pty
            .slave
            .spawn_command(command)
            .map_err(|e| failed(&program, &format!("{e:#}")))?;
        drop(pty.slave);
        let process = child.process_id();
        let pipes = || {
            let reader = pty.master.try_clone_reader()?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((reader, pty.master.take_writer()?))
        };
        let (reader, writer) = match pipes() {
            Ok(pipes) => pipes,
            Err(e) => {
                let _ = child.kill();
                return Err(failed("terminal", &e));
            }
        };
        let shared = Arc::new(Shared {
            said: Mutex::new(Said {
                title: None,
                clipboard: None,
                bells: 0,
                cwd: None,
                exit: None,
                palette: options.palette,
                size,
                last_output: Instant::now(),
            }),
            input: InputQueue::start(writer)?,
            revision: AtomicU64::new(1),
            woken: AtomicBool::new(false),
            wake: options.wake,
        });
        let config = Config {
            scrolling_history: options.scrollback,
            ..Config::default()
        };
        let term = Term::new(config, &size, Listener(shared.clone()));
        let term = Arc::new(FairMutex::new(term));
        let (output, pieces) = mpsc::sync_channel(WAITING);
        let (drained, finished) = mpsc::channel::<()>();
        thread("terminal output", move || read_output(reader, &output))?;
        let (screen, heard) = (term.clone(), shared.clone());
        thread("terminal screen", move || {
            show_output(&pieces, &screen, &heard);
            drop(drained);
        })?;
        let heard = shared.clone();
        thread("terminal program", move || {
            watch(child, &heard, &finished);
        })?;
        Ok(Self {
            term,
            shared,
            master: Some(pty.master),
            process,
            program,
            size,
            cwd: options.cwd,
            seen: 0,
            selecting: false,
        })
    }

    // ----- News -----

    /// Whether anything changed since the last call. Call it when woken, or
    /// each frame.
    pub fn poll(&mut self) -> bool {
        self.shared.woken.store(false, Ordering::Release);
        let revision = self.revision();
        std::mem::replace(&mut self.seen, revision) != revision
    }

    /// Changes whenever the view, the title or anything else does.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }

    /// What the program calls its window; else the program's name.
    pub fn title(&self) -> String {
        self.shared.said().title.clone().unwrap_or_else(|| {
            let name = Path::new(&self.program).file_stem().unwrap_or_default();
            name.to_string_lossy().into_owned()
        })
    }

    /// The program's exit code, once it has ended and all it wrote is here.
    pub fn exit_code(&self) -> Option<i32> {
        self.shared.said().exit
    }

    /// The folder the shell is in now, as far as can be told.
    pub fn cwd(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        if self.exit_code().is_none()
            && let Some(id) = self.process
            && let Ok(path) = std::fs::read_link(format!("/proc/{id}/cwd"))
        {
            return path;
        }
        let told = self.shared.said().cwd.clone();
        told.unwrap_or_else(|| self.cwd.clone())
    }

    /// Text the program copied since the last call. (A program can never
    /// read the clipboard.)
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.shared.said().clipboard.take()
    }

    /// How often the program rang the bell.
    pub fn bells(&self) -> u64 {
        self.shared.said().bells
    }

    /// Waits until there was no output for `quiet`, the program ended, or
    /// `timeout` passed.
    pub fn settle(&mut self, quiet: Duration, timeout: Duration) {
        let started = Instant::now();
        while self.exit_code().is_none() {
            let last = self.shared.said().last_output.max(started);
            let left = quiet.saturating_sub(last.elapsed());
            if left.is_zero() || started.elapsed() >= timeout {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }

    // ----- Input -----

    /// Sends bytes to the program, as if typed. Fails when it has ended, or
    /// reads nothing while [`INPUT_LIMIT`](crate::INPUT_LIMIT) bytes wait;
    /// then none of them were sent.
    pub fn write(&self, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        self.shared.input.send(bytes.as_ref())
    }

    /// Sends a key and scrolls down to the cursor. False when the key means
    /// nothing to a terminal.
    pub fn key(&mut self, key: &Key<'_>) -> io::Result<bool> {
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        let Some(bytes) = encode_key(key, app_cursor) else {
            return Ok(false);
        };
        self.type_in(&bytes)?;
        Ok(true)
    }

    /// Pastes text. Control characters in it are dropped, so it cannot press
    /// keys, and programs that ask are told that it is a paste.
    pub fn paste(&mut self, text: &str) -> io::Result<()> {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.type_in(&encode_paste(text, bracketed))
    }

    fn type_in(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write(bytes)?;
        let mut term = self.term.lock();
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        drop(term);
        self.touch();
        Ok(())
    }

    /// Whether the program asked for the mouse. Shift is the user's way to
    /// select text all the same.
    pub fn wants_mouse(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    /// Whether [`pointer`](Self::pointer) would give this event to the program.
    pub fn takes_pointer(&self, event: &Pointer) -> bool {
        let mode = self.mode();
        let wheel = matches!(event.kind, PointerKind::WheelUp | PointerKind::WheelDown);
        !event.shift
            && (mode.intersects(TermMode::MOUSE_MODE)
                || wheel && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL))
    }

    /// Gives the program a mouse event. False when it wants none, or Shift
    /// is held: then select text or scroll instead. A wheel over a program
    /// that fills the screen, such as `less`, sends arrow keys.
    pub fn pointer(&mut self, mut event: Pointer) -> io::Result<bool> {
        if !self.takes_pointer(&event) {
            return Ok(false);
        }
        let mode = self.mode();
        event.line = event.line.min(self.size.lines - 1);
        event.col = event.col.min(self.size.cols - 1);
        if mode.intersects(TermMode::MOUSE_MODE) {
            if let Some(bytes) = encode_pointer(&event, mode) {
                self.write(bytes)?;
            }
            return Ok(true);
        }
        let arrow = match event.kind {
            PointerKind::WheelUp => "up",
            PointerKind::WheelDown => "down",
            _ => return Ok(false),
        };
        let key = Key {
            name: arrow,
            ..Key::default()
        };
        let one = encode_key(&key, mode.contains(TermMode::APP_CURSOR)).unwrap_or_default();
        self.write(one.repeat(3))?;
        Ok(true)
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    // ----- The screen -----

    /// Columns and lines.
    pub fn size(&self) -> (usize, usize) {
        (self.size.cols, self.size.lines)
    }

    pub fn resize(&mut self, cols: usize, lines: usize) {
        let size = Size::new(cols, lines);
        if size == self.size {
            return;
        }
        self.size = size;
        self.shared.said().size = size;
        self.term.lock().resize(size);
        if let Some(master) = &self.master {
            let _ = master.resize(size.pty());
        }
        self.touch();
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.shared.said().palette = palette;
        self.touch();
    }

    /// Scrolls through history; positive is up.
    pub fn scroll(&mut self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
        self.touch();
    }

    /// Forgets the lines above the screen.
    pub fn clear_history(&mut self) {
        self.term.lock().grid_mut().clear_history();
        self.touch();
    }

    fn touch(&self) {
        self.shared.revision.fetch_add(1, Ordering::AcqRel);
    }

    /// The lines on screen, to draw.
    pub fn view(&self) -> TermView {
        let palette = self.shared.said().palette.clone();
        let ended = self.exit_code().is_some();
        let term = self.term.lock();
        let content = term.renderable_content();
        let scrolled = content.display_offset;
        let mut lines: Vec<Vec<TermCell>> = Vec::with_capacity(self.size.lines);
        for at in content.display_iter {
            if at.point.column == Column(0) {
                lines.push(Vec::with_capacity(self.size.cols));
            }
            let selected = content.selection.is_some_and(|s| s.contains(at.point));
            if let Some(line) = lines.last_mut() {
                line.push(TermCell::read(at.cell, content.colors, &palette, selected));
            }
        }
        let shape = match content.cursor.shape {
            ansi::CursorShape::Block => Some(CursorShape::Block),
            ansi::CursorShape::HollowBlock => Some(CursorShape::HollowBlock),
            ansi::CursorShape::Underline => Some(CursorShape::Underline),
            ansi::CursorShape::Beam => Some(CursorShape::Beam),
            ansi::CursorShape::Hidden => None,
        };
        let line = content.cursor.point.line.0 + scrolled as i32;
        let cursor = usize::try_from(line)
            .ok()
            .filter(|line| *line < lines.len() && shape.is_some() && !ended)
            .map(|line| (line, content.cursor.point.column.0));
        TermView {
            cols: self.size.cols,
            lines,
            cursor,
            cursor_shape: shape.unwrap_or_default(),
            scrolled,
            history: term.grid().history_size(),
        }
    }

    /// The last `lines` lines of history and screen as text, without the
    /// blanks at their ends.
    pub fn text(&self, lines: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let mut out: Vec<String> = Vec::new();
        for line in (-(grid.history_size() as i32)..grid.screen_lines() as i32).rev() {
            if out.len() >= lines {
                break;
            }
            let row = &grid[Line(line)];
            let mut text = String::new();
            for col in 0..grid.columns() {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                text.push(if cell.c.is_control() { ' ' } else { cell.c });
                text.extend(cell.zerowidth().into_iter().flatten());
            }
            text.truncate(text.trim_end().len());
            // Blank lines below everything do not count.
            if !text.is_empty() || !out.is_empty() {
                out.push(text);
            }
        }
        out.reverse();
        out.join("\n")
    }

    // ----- Selecting -----

    /// Where on the grid a place on screen is, and in which half of the
    /// cell.
    fn point(&self, term: &Term<Listener>, line: usize, col: f32) -> (Point, Side) {
        let last = self.size.cols - 1;
        let cell = col.max(0.0) as usize;
        let side = if cell > last || col.fract() >= 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        let line = line.min(self.size.lines - 1) as i32;
        let line = Line(line - term.grid().display_offset() as i32);
        (Point::new(line, Column(cell.min(last))), side)
    }

    /// Starts to select at a place on screen; the column's fraction says
    /// where in the cell. Two `clicks` select words and three whole lines.
    pub fn select_start(&mut self, line: usize, col: f32, clicks: u32) {
        let kind = match clicks {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        let mut term = self.term.lock();
        let (point, side) = self.point(&term, line, col);
        term.selection = Some(Selection::new(kind, point, side));
        drop(term);
        self.selecting = true;
        self.touch();
    }

    /// Whether a selection was started and not ended.
    pub fn is_selecting(&self) -> bool {
        self.selecting
    }

    /// The mouse moved with the button held.
    pub fn select_to(&mut self, line: usize, col: f32) {
        if !self.selecting {
            return;
        }
        let mut term = self.term.lock();
        let (point, side) = self.point(&term, line, col);
        if let Some(selection) = &mut term.selection {
            selection.update(point, side);
        }
        drop(term);
        self.touch();
    }

    pub fn select_end(&mut self) {
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(Selection::is_empty) {
            term.selection = None;
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    pub fn clear_selection(&mut self) {
        self.term.lock().selection = None;
        self.touch();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shared.input.close();
        // This tells whatever runs in the foreground that the terminal is
        // gone.
        self.master = None;
        let Some(id) = self.process.filter(|_| self.exit_code().is_none()) else {
            return;
        };
        quasar_process::hang_up(id);
        let shared = self.shared.clone();
        let end = move || {
            let until = Instant::now() + GRACE;
            while shared.said().exit.is_none() {
                if Instant::now() >= until {
                    return quasar_process::kill_group(id);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        if thread("terminal end", end).is_err() {
            quasar_process::kill_group(id);
        }
    }
}

fn read_output(mut reader: impl Read, output: &mpsc::SyncSender<Vec<u8>>) {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => {
                if output.send(buffer[..n].to_vec()).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // Linux says so when the last program has closed the terminal.
            Err(_) => return,
        }
    }
}

/// Puts output on the screen until there is no more.
fn show_output(pieces: &mpsc::Receiver<Vec<u8>>, term: &Emulator, shared: &Shared) {
    let mut processor = Processor::<StdSyncHandler>::new();
    let mut folders = FolderReports::default();
    loop {
        // A program may ask to hold drawing back for a moment. When it
        // forgets to end that, what it wrote is shown after a while.
        let piece = match processor.sync_timeout().sync_timeout() {
            Some(until) => {
                match pieces.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        processor.stop_sync(&mut *term.lock());
                        shared.changed();
                        continue;
                    }
                    other => other.ok(),
                }
            }
            None => pieces.recv().ok(),
        };
        let Some(piece) = piece else {
            if processor.sync_timeout().pending_timeout() {
                processor.stop_sync(&mut *term.lock());
                shared.changed();
            }
            return;
        };
        processor.advance(&mut *term.lock(), &piece);
        let folder = folders.read(&piece);
        let mut said = shared.said();
        said.last_output = Instant::now();
        if folder.is_some() {
            said.cwd = folder;
        }
        drop(said);
        shared.changed();
    }
}

/// Waits for the program to end and says so once its output is shown.
fn watch(mut child: Box<dyn Child + Send + Sync>, shared: &Shared, drained: &mpsc::Receiver<()>) {
    let code = child
        .wait()
        .map_or(-1, |status| i32::try_from(status.exit_code()).unwrap_or(-1));
    let _ = drained.recv_timeout(LAST_OUTPUT);
    shared.input.close();
    shared.said().exit = Some(code);
    shared.changed();
}
