//! What to draw.
use alacritty_terminal::{
    term::{cell::Cell, cell::Flags, color::Colors},
    vte::ansi::{Color, NamedColor},
};
use serde::{Deserialize, Serialize};

/// The colours of a terminal: red, green, blue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    /// Black, red, green, yellow, blue, magenta, cyan and white, then their
    /// bright forms.
    pub ansi: [[u8; 3]; 16],
}

impl Default for Palette {
    fn default() -> Self {
        Self::dark()
    }
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            foreground: [214, 219, 228],
            background: [24, 26, 31],
            ansi: [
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
            ],
        }
    }

    pub fn light() -> Self {
        Self {
            foreground: [56, 58, 66],
            background: [250, 250, 250],
            ansi: [
                [56, 58, 66],
                [202, 58, 48],
                [62, 134, 60],
                [152, 104, 1],
                [48, 100, 212],
                [152, 36, 150],
                [1, 118, 158],
                [130, 132, 138],
                [100, 102, 110],
                [172, 40, 32],
                [40, 104, 38],
                [122, 82, 0],
                [28, 72, 170],
                [120, 20, 118],
                [0, 90, 122],
                [30, 32, 38],
            ],
        }
    }

    /// Colour `i` of the 256 that programs can name.
    pub fn indexed(&self, i: u8) -> [u8; 3] {
        match i {
            0..=15 => self.ansi[usize::from(i)],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(i / 36), level((i / 6) % 6), level(i % 6)]
            }
            _ => [8 + (i - 232) * 10; 3],
        }
    }

    /// A colour by the number programs ask for it with.
    pub(crate) fn numbered(&self, i: usize) -> [u8; 3] {
        match u8::try_from(i) {
            Ok(i) => self.indexed(i),
            Err(_) if i == NamedColor::Background as usize => self.background,
            Err(_) => self.foreground,
        }
    }

    fn color(&self, color: Color, set: &Colors) -> [u8; 3] {
        let i = match color {
            Color::Spec(rgb) => return [rgb.r, rgb.g, rgb.b],
            Color::Indexed(i) => usize::from(i),
            Color::Named(name) => name as usize,
        };
        if let Some(rgb) = set[i] {
            return [rgb.r, rgb.g, rgb.b];
        }
        const DIM: usize = NamedColor::DimBlack as usize;
        const DIM_END: usize = NamedColor::DimWhite as usize;
        match i {
            DIM..=DIM_END => dimmed(self.ansi[i - DIM]),
            _ if i == NamedColor::DimForeground as usize => dimmed(self.foreground),
            _ => self.numbered(i),
        }
    }
}

fn dimmed(c: [u8; 3]) -> [u8; 3] {
    c.map(|v| (u16::from(v) * 2 / 3) as u8)
}

/// One cell of the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermCell {
    /// Its character; a space when empty, and in the second half of a wide
    /// one.
    pub c: char,
    /// Accents and joiners that belong to it. Usually none.
    pub marks: Vec<char>,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    /// It takes this cell and the next.
    pub wide: bool,
    /// The second half of a wide character.
    pub continuation: bool,
    /// Part of the selection.
    pub selected: bool,
}

impl TermCell {
    pub(crate) fn read(cell: &Cell, set: &Colors, palette: &Palette, selected: bool) -> Self {
        let flags = cell.flags;
        let mut fg = palette.color(cell.fg, set);
        let mut bg = palette.color(cell.bg, set);
        if flags.contains(Flags::BOLD)
            && let Color::Named(name) = cell.fg
            && let i @ 0..8 = name as usize
        {
            fg = palette.ansi[i + 8];
        }
        if flags.contains(Flags::DIM) {
            fg = dimmed(fg);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        let continuation = flags.contains(Flags::WIDE_CHAR_SPACER);
        // A tab is stored as itself, and drawn as the space it leaves.
        let blank = continuation || flags.contains(Flags::HIDDEN) || cell.c.is_control();
        Self {
            c: if blank { ' ' } else { cell.c },
            marks: cell.zerowidth().unwrap_or_default().to_vec(),
            fg,
            bg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(Flags::ALL_UNDERLINES),
            strikeout: flags.contains(Flags::STRIKEOUT),
            wide: flags.contains(Flags::WIDE_CHAR),
            continuation,
            selected,
        }
    }
}

/// How the program wants its cursor to look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    HollowBlock,
    Underline,
    /// A line before the character.
    Beam,
}

/// The lines on screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TermView {
    pub cols: usize,
    pub lines: Vec<Vec<TermCell>>,
    /// Line and column of the cursor, when it shows.
    pub cursor: Option<(usize, usize)>,
    pub cursor_shape: CursorShape,
    /// How many lines it is scrolled back into history.
    pub scrolled: usize,
    /// How many lines of history there are.
    pub history: usize,
}
