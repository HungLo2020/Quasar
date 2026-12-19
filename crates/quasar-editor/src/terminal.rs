//! The Terminal panel: a real shell in a pseudo-terminal (Linux, macOS and
//! Windows ConPTY), emulated by `alacritty_terminal` (colours, cursor,
//! alternate screen, scrollback), several at once as tabs.
//!
//! Agents use the same terminals through `terminal.*` actions:
//! `terminal.new`, `terminal.send` (text, optionally waiting for the output
//! to settle), `terminal.read` (the screen and scrollback as text),
//! `terminal.close` and `terminal.list`.
use crate::keys::KeyPress;
use crate::{ActionInfo, Editor};
use alacritty_terminal::event::{Event, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Proxy(mpsc::Sender<Event>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

#[derive(Clone, Copy, Debug)]
struct Size {
    cols: usize,
    lines: usize,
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

/// One cell to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermCell {
    pub c: char,
    pub fg: [u8; 4],
    pub bg: [u8; 4],
    pub bold: bool,
    pub underline: bool,
    /// Part of the selection.
    pub selected: bool,
}

/// What the panel draws: the visible grid and the cursor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TermView {
    pub cols: usize,
    pub lines: Vec<Vec<TermCell>>,
    /// (line, column) of the cursor, when shown.
    pub cursor: Option<(usize, usize)>,
    /// Lines scrolled back into history.
    pub scrolled: usize,
}

/// The default background and foreground.
pub const BACKGROUND: [u8; 4] = [24, 26, 31, 255];
pub const FOREGROUND: [u8; 4] = [214, 219, 228, 255];

/// The 16 ANSI colours (a dark theme).
const ANSI: [[u8; 3]; 16] = [
    [40, 44, 52],
    [224, 108, 117],
    [152, 195, 121],
    [229, 192, 123],
    [97, 175, 239],
    [198, 120, 221],
    [86, 182, 194],
    [171, 178, 191],
    [92, 99, 112],
    [240, 128, 138],
    [176, 219, 145],
    [240, 208, 140],
    [125, 195, 250],
    [215, 145, 235],
    [110, 205, 215],
    [230, 234, 240],
];

/// The xterm 256-colour palette entry `i`.
pub fn palette(i: u8) -> [u8; 4] {
    let rgb = match i {
        0..=15 => ANSI[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [level(i / 36), level((i / 6) % 6), level(i % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    };
    [rgb[0], rgb[1], rgb[2], 255]
}

/// A running terminal.
pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    events: mpsc::Receiver<Event>,
    pub title: String,
    /// Set when the shell exited (with its code).
    pub exited: Option<i32>,
    size: Size,
    /// Bumped when new output arrived.
    pub revision: u64,
    /// When output last arrived.
    pub last_output: Instant,
    pub cwd: PathBuf,
    /// Text the terminal asked to put on the clipboard.
    pub clipboard: Option<String>,
    selecting: bool,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("title", &self.title)
            .field("exited", &self.exited)
            .finish_non_exhaustive()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

impl Terminal {
    /// Starts `shell` (the user's shell when `None`) in `cwd`.
    pub fn spawn(
        cwd: &Path,
        shell: Option<(String, Vec<String>)>,
        cols: usize,
        lines: usize,
    ) -> Result<Self, String> {
        let size = Size {
            cols: cols.max(10),
            lines: lines.max(3),
        };
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".to_owned(), "xterm-256color".to_owned());
        env.insert("COLORTERM".to_owned(), "truecolor".to_owned());
        let options = tty::Options {
            shell: shell.map(|(p, a)| tty::Shell::new(p, a)),
            working_directory: Some(cwd.to_path_buf()),
            drain_on_exit: true,
            env,
            #[cfg(target_os = "windows")]
            escape_args: true,
        };
        let window = WindowSize {
            num_lines: size.lines as u16,
            num_cols: size.cols as u16,
            cell_width: 8,
            cell_height: 16,
        };
        let pty = tty::new(&options, window, 0).map_err(|e| format!("terminal: {e}"))?;
        let (tx, events) = mpsc::channel();
        let proxy = Proxy(tx);
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &size,
            proxy.clone(),
        )));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)
            .map_err(|e| format!("terminal: {e}"))?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok(Self {
            term,
            sender,
            events,
            title: "shell".into(),
            exited: None,
            size,
            revision: 0,
            last_output: Instant::now(),
            cwd: cwd.to_path_buf(),
            clipboard: None,
            selecting: false,
        })
    }

    /// Writes bytes to the program.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes: Vec<u8> = bytes.into();
        if !bytes.is_empty() {
            Notifier(self.sender.clone()).notify(bytes);
        }
    }

    /// Handles terminal events; returns whether the screen changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Wakeup | Event::MouseCursorDirty | Event::CursorBlinkingChange => {
                    changed = true;
                    self.last_output = Instant::now();
                }
                Event::PtyWrite(text) => self.write(text.into_bytes()),
                Event::Title(t) => {
                    self.title = t;
                    changed = true;
                }
                Event::ResetTitle => self.title = "shell".into(),
                Event::ClipboardStore(_, text) => self.clipboard = Some(text),
                Event::ClipboardLoad(_, format) => {
                    let text = self.clipboard.clone().unwrap_or_default();
                    self.write(format(&text).into_bytes());
                }
                Event::ColorRequest(i, format) => {
                    let c = if i == NamedColor::Background as usize {
                        BACKGROUND
                    } else if i == NamedColor::Foreground as usize {
                        FOREGROUND
                    } else {
                        palette(i.min(255) as u8)
                    };
                    self.write(
                        format(Rgb {
                            r: c[0],
                            g: c[1],
                            b: c[2],
                        })
                        .into_bytes(),
                    );
                }
                Event::TextAreaSizeRequest(format) => {
                    let w = WindowSize {
                        num_lines: self.size.lines as u16,
                        num_cols: self.size.cols as u16,
                        cell_width: 8,
                        cell_height: 16,
                    };
                    self.write(format(w).into_bytes());
                }
                Event::ChildExit(status) => {
                    self.exited = Some(status.code().unwrap_or(-1));
                    changed = true;
                }
                Event::Exit => {
                    self.exited.get_or_insert(0);
                    changed = true;
                }
                Event::Bell => {}
            }
        }
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// Resizes to `cols` x `lines` cells.
    pub fn resize(&mut self, cols: usize, lines: usize) {
        let size = Size {
            cols: cols.max(10),
            lines: lines.max(3),
        };
        if size.cols == self.size.cols && size.lines == self.size.lines {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(WindowSize {
            num_lines: size.lines as u16,
            num_cols: size.cols as u16,
            cell_width: 8,
            cell_height: 16,
        }));
        Notifier(self.sender.clone()).on_resize(WindowSize {
            num_lines: size.lines as u16,
            num_cols: size.cols as u16,
            cell_width: 8,
            cell_height: 16,
        });
        self.revision += 1;
    }

    pub fn size(&self) -> (usize, usize) {
        (self.size.cols, self.size.lines)
    }

    /// Scrolls the view through history (positive is up).
    pub fn scroll(&mut self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
        self.revision += 1;
    }

    /// Sends a key, as a terminal would encode it.
    pub fn key(&mut self, key: &KeyPress) {
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = encode_key(key, app_cursor) {
            // Typing scrolls back to the bottom.
            self.term.lock().scroll_display(Scroll::Bottom);
            self.write(bytes);
        }
    }

    /// Pastes text (bracketed when the program asked for it).
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            self.write(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    fn point(&self, line: usize, col: usize) -> Point {
        let offset = self.term.lock().grid().display_offset() as i32;
        Point::new(
            Line(line as i32 - offset),
            Column(col.min(self.size.cols - 1)),
        )
    }

    /// Starts a selection at a cell (`clicks` 2 selects a word, 3 a line).
    pub fn select_start(&mut self, line: usize, col: usize, clicks: u32) {
        let p = self.point(line, col);
        let ty = match clicks {
            2 => SelectionType::Semantic,
            n if n >= 3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.lock().selection = Some(Selection::new(ty, p, Side::Left));
        self.selecting = true;
        self.revision += 1;
    }

    pub fn select_to(&mut self, line: usize, col: usize) {
        if !self.selecting {
            return;
        }
        let p = self.point(line, col);
        if let Some(s) = self.term.lock().selection.as_mut() {
            s.update(p, Side::Right);
        }
        self.revision += 1;
    }

    pub fn select_end(&mut self) {
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(Selection::is_empty) {
            term.selection = None;
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    pub fn clear_selection(&mut self) {
        self.term.lock().selection = None;
        self.revision += 1;
    }

    fn color(
        &self,
        c: Color,
        colors: &alacritty_terminal::term::color::Colors,
        fg: bool,
    ) -> [u8; 4] {
        match c {
            Color::Spec(rgb) => [rgb.r, rgb.g, rgb.b, 255],
            Color::Indexed(i) => colors[i as usize]
                .map(|rgb| [rgb.r, rgb.g, rgb.b, 255])
                .unwrap_or_else(|| palette(i)),
            Color::Named(n) => {
                let i = n as usize;
                if let Some(rgb) = colors[i] {
                    return [rgb.r, rgb.g, rgb.b, 255];
                }
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => FOREGROUND,
                    NamedColor::Background => BACKGROUND,
                    NamedColor::Cursor => FOREGROUND,
                    NamedColor::DimForeground => [150, 155, 165, 255],
                    _ if i < 16 => palette(i as u8),
                    _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                        .contains(&i) =>
                    {
                        let c = palette((i - NamedColor::DimBlack as usize) as u8);
                        [c[0] * 2 / 3, c[1] * 2 / 3, c[2] * 2 / 3, 255]
                    }
                    _ if fg => FOREGROUND,
                    _ => BACKGROUND,
                }
            }
        }
    }

    /// The screen to draw.
    pub fn view(&self) -> TermView {
        let term = self.term.lock();
        let content = term.renderable_content();
        let colors = content.colors;
        let offset = content.display_offset;
        let selection = content.selection;
        let mut lines = vec![
            vec![
                TermCell {
                    c: ' ',
                    fg: FOREGROUND,
                    bg: BACKGROUND,
                    bold: false,
                    underline: false,
                    selected: false,
                };
                self.size.cols
            ];
            self.size.lines
        ];
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + offset as i32;
            let col = indexed.point.column.0;
            if line < 0 || line as usize >= lines.len() || col >= self.size.cols {
                continue;
            }
            let cell = indexed.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = self.color(cell.fg, colors, true);
            let mut bg = self.color(cell.bg, colors, false);
            if cell.flags.contains(Flags::BOLD)
                && let Color::Named(n) = cell.fg
                && (n as usize) < 8
            {
                fg = palette(n as u8 + 8);
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::DIM) {
                fg = [fg[0] * 2 / 3, fg[1] * 2 / 3, fg[2] * 2 / 3, 255];
            }
            let selected = selection.is_some_and(|s| s.contains(indexed.point));
            lines[line as usize][col] = TermCell {
                c: if cell.flags.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                },
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                selected,
            };
        }
        let cursor = (content.mode.contains(TermMode::SHOW_CURSOR) && self.exited.is_none())
            .then(|| {
                let l = content.cursor.point.line.0 + offset as i32;
                (l >= 0 && (l as usize) < self.size.lines)
                    .then_some((l as usize, content.cursor.point.column.0))
            })
            .flatten();
        TermView {
            cols: self.size.cols,
            lines,
            cursor,
            scrolled: offset,
        }
    }

    /// The last `n` lines of scrollback and screen as text (trailing
    /// blanks trimmed).
    pub fn text(&self, n: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32;
        let mut out: Vec<String> = Vec::new();
        for l in top..bottom {
            let row = &grid[Line(l)];
            let mut s: String = (0..grid.columns())
                .filter(|&c| !row[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(|c| row[Column(c)].c)
                .collect();
            s.truncate(s.trim_end().len());
            out.push(s);
        }
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        let start = out.len().saturating_sub(n);
        out[start..].join("\n")
    }
}

/// Encodes a key press for a terminal program (xterm sequences).
pub fn encode_key(key: &KeyPress, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let modifier = 1 + u8::from(key.shift) + 2 * u8::from(key.alt) + 4 * u8::from(key.ctrl);
    let arrow = |c: char| {
        if modifier > 1 {
            csi(&format!("1;{modifier}{c}"))
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            csi(&c.to_string())
        }
    };
    let tilde = |n: u8| {
        if modifier > 1 {
            csi(&format!("{n};{modifier}~"))
        } else {
            csi(&format!("{n}~"))
        }
    };
    Some(match key.key.as_str() {
        "enter" => b"\r".to_vec(),
        "backspace" => {
            if key.ctrl {
                vec![0x08]
            } else {
                vec![0x7f]
            }
        }
        "tab" => {
            if key.shift {
                csi("Z")
            } else {
                b"\t".to_vec()
            }
        }
        "escape" => vec![0x1b],
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        k if key.ctrl && k.chars().count() == 1 => {
            let c = k.chars().next()?.to_ascii_lowercase();
            let byte = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '6' => 0x1e,
                '/' | '7' | '-' => 0x1f,
                ' ' | '2' | '@' => 0,
                _ => return None,
            };
            if key.alt {
                vec![0x1b, byte]
            } else {
                vec![byte]
            }
        }
        _ => {
            let text = key.text.as_deref().filter(|t| !t.is_empty())?;
            if text.chars().all(char::is_control) {
                return None;
            }
            let mut out = Vec::new();
            if key.alt {
                out.push(0x1b);
            }
            out.extend_from_slice(text.as_bytes());
            out
        }
    })
}

/// The editor's terminals (an [`Editor`] extension).
#[derive(Debug, Default)]
pub struct Terminals {
    pub list: Vec<Terminal>,
    pub active: usize,
    /// Bumped when tabs open or close.
    pub revision: u64,
}

impl Terminals {
    pub fn active(&self) -> Option<&Terminal> {
        self.list.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut Terminal> {
        self.list.get_mut(self.active)
    }

    /// Polls every terminal; returns whether any changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for t in &mut self.list {
            changed |= t.poll();
        }
        changed
    }

    /// Opens a terminal in `cwd`.
    pub fn open(
        &mut self,
        cwd: &Path,
        command: Option<(String, Vec<String>)>,
    ) -> Result<usize, String> {
        let (cols, lines) = self.active().map_or((100, 30), Terminal::size);
        let t = Terminal::spawn(cwd, command, cols, lines)?;
        self.list.push(t);
        self.active = self.list.len() - 1;
        self.revision += 1;
        Ok(self.active)
    }

    pub fn close(&mut self, i: usize) -> Result<(), String> {
        if i >= self.list.len() {
            return Err(format!("no terminal {i}"));
        }
        self.list.remove(i);
        self.active = self.active.min(self.list.len().saturating_sub(1));
        self.revision += 1;
        Ok(())
    }
}

/// The terminals of `editor`.
pub fn terminals(editor: &mut Editor) -> &mut Terminals {
    if editor.extension::<Terminals>().is_none() {
        editor.set_extension(Terminals::default());
    }
    editor.extension_mut::<Terminals>().expect("just set")
}

fn root_of(editor: &Editor) -> PathBuf {
    editor
        .project_root()
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn info(name: &str, description: &str, args: Value) -> ActionInfo {
    ActionInfo {
        name: name.into(),
        description: description.into(),
        args,
        edits_scene: false,
    }
}

/// The terminal an action means: `args.id` or the active one (opened when
/// there is none).
fn target(editor: &mut Editor, args: &Value) -> Result<usize, String> {
    let root = root_of(editor);
    let terms = terminals(editor);
    match args.get("id").and_then(Value::as_u64) {
        Some(i) if (i as usize) < terms.list.len() => Ok(i as usize),
        Some(i) => Err(format!("no terminal {i}")),
        None if terms.list.is_empty() => terms.open(&root, None),
        None => Ok(terms.active),
    }
}

/// Waits until a terminal's output has been quiet for `quiet` (at most
/// `timeout`).
fn settle(t: &mut Terminal, quiet: Duration, timeout: Duration) {
    let start = Instant::now();
    t.last_output = Instant::now();
    while start.elapsed() < timeout {
        t.poll();
        if t.last_output.elapsed() >= quiet || t.exited.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    t.poll();
}

/// Registers the `terminal.*` actions.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        info(
            "terminal.new",
            "Opens a terminal running the user's shell (or command) in the project folder (or cwd)",
            json!({"type": "object", "properties": {
                "cwd": {"type": "string"},
                "command": {"type": "array", "items": {"type": "string"}, "description": "Program and arguments instead of the shell"}
            }}),
        ),
        |editor, args| {
            let root = root_of(editor);
            let cwd = args.get("cwd").and_then(Value::as_str).map_or(root.clone(), |c| root.join(c));
            let command = args.get("command").and_then(Value::as_array).and_then(|a| {
                let parts: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                parts.split_first().map(|(p, r)| (p.clone(), r.to_vec()))
            });
            let i = terminals(editor).open(&cwd, command)?;
            Ok(json!({"id": i}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.send",
            "Types text into a terminal (enter=true presses Enter after it) and waits for the output to settle (wait_ms, default 500, at most timeout_ms); returns the last lines",
            json!({"type": "object", "properties": {
                "id": {"type": "integer"},
                "text": {"type": "string"},
                "enter": {"type": "boolean"},
                "wait_ms": {"type": "integer"},
                "timeout_ms": {"type": "integer"},
                "lines": {"type": "integer"}
            }, "required": ["text"]}),
        ),
        |editor, args| {
            let i = target(editor, args)?;
            let t = &mut terminals(editor).list[i];
            let mut text = args["text"].as_str().unwrap_or_default().to_owned();
            if args["enter"].as_bool().unwrap_or(false) {
                text.push('\r');
            }
            t.write(text.into_bytes());
            let quiet = Duration::from_millis(args["wait_ms"].as_u64().unwrap_or(500));
            let timeout = Duration::from_millis(args["timeout_ms"].as_u64().unwrap_or(60_000));
            settle(t, quiet, timeout);
            Ok(json!({"id": i, "text": t.text(args["lines"].as_u64().unwrap_or(40) as usize), "exited": t.exited}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.read",
            "The last lines of a terminal's scrollback and screen as text",
            json!({"type": "object", "properties": {"id": {"type": "integer"}, "lines": {"type": "integer"}}}),
        ),
        |editor, args| {
            let i = target(editor, args)?;
            let t = &mut terminals(editor).list[i];
            t.poll();
            Ok(json!({"id": i, "title": t.title, "text": t.text(args["lines"].as_u64().unwrap_or(200) as usize), "exited": t.exited}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.close",
            "Closes a terminal (ends its program)",
            json!({"type": "object", "properties": {"id": {"type": "integer"}}}),
        ),
        |editor, args| {
            let terms = terminals(editor);
            let i = args
                .get("id")
                .and_then(Value::as_u64)
                .map_or(terms.active, |i| i as usize);
            terms.close(i)?;
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        info("terminal.list", "The open terminals", json!({"type": "object"})),
        |editor, _| {
            let terms = terminals(editor);
            Ok(Value::Array(
                terms
                    .list
                    .iter()
                    .enumerate()
                    .map(|(i, t)| json!({"id": i, "title": t.title, "cwd": t.cwd, "exited": t.exited, "active": i == terms.active}))
                    .collect(),
            ))
        },
    )?;
    editor.register_action(
        info("terminal.select", "Shows a terminal's tab", json!({"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]})),
        |editor, args| {
            let terms = terminals(editor);
            let i = args["id"].as_u64().unwrap_or(0) as usize;
            if i >= terms.list.len() {
                return Err(format!("no terminal {i}"));
            }
            terms.active = i;
            terms.revision += 1;
            Ok(Value::Null)
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> KeyPress {
        KeyPress::new(k)
    }

    #[test]
    fn key_encoding() {
        assert_eq!(encode_key(&key("enter"), false).unwrap(), b"\r");
        assert_eq!(encode_key(&key("up"), false).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(&key("up"), true).unwrap(), b"\x1bOA");
        let mut c = key("c");
        c.ctrl = true;
        assert_eq!(encode_key(&c, false).unwrap(), vec![3]);
        let mut a = key("a");
        a.text = Some("a".into());
        assert_eq!(encode_key(&a, false).unwrap(), b"a");
        let mut del = key("delete");
        del.shift = true;
        assert_eq!(encode_key(&del, false).unwrap(), b"\x1b[3;2~");
        assert_eq!(palette(196), [255, 0, 0, 255]);
        assert_eq!(palette(232), [8, 8, 8, 255]);
    }

    #[cfg(unix)]
    #[test]
    fn runs_a_shell_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Terminal::spawn(dir.path(), Some(("sh".into(), vec![])), 80, 24).unwrap();
        t.write(b"echo quasar-$((40+2))\r".to_vec());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !t.text(50).contains("quasar-42") && Instant::now() < deadline {
            t.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(t.text(50).contains("quasar-42"), "{}", t.text(50));
        let view = t.view();
        assert_eq!(view.cols, 80);
        assert_eq!(view.lines.len(), 24);
        t.resize(100, 30);
        assert_eq!(t.size(), (100, 30));
        t.write(b"exit\r".to_vec());
        let deadline = Instant::now() + Duration::from_secs(10);
        while t.exited.is_none() && Instant::now() < deadline {
            t.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(t.exited, Some(0));
    }
}
