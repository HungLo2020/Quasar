//! The code editor's font: DejaVu Sans Mono, with the computer's fonts for
//! characters it lacks.
use quasar_text::{FontData, FontStack, TextStyle};
use quasar_text_view::{SharedFonts, TextView};
use std::sync::{Arc, Mutex, OnceLock};

/// DejaVu Sans Mono 2.37 (Bitstream Vera licence, see DejaVu-LICENSE.txt).
pub const MONO: &[u8] = include_bytes!("../../assets/fonts/DejaVuSansMono.ttf");
pub const FAMILY: &str = "DejaVu Sans Mono";
/// Font size in pixels.
pub const SIZE: f32 = 13.0;
/// A character's width and a line's height in pixels.
pub const CELL: (f32, f32) = (8.0, 17.0);

/// DejaVu Sans Mono alone, for text that is only ever Latin.
pub fn stack() -> FontStack {
    let mut stack = FontStack::new();
    stack.add_font(
        FontData::new("DejaVuSansMono.ttf", MONO)
            .with_license("Bitstream Vera / public-domain changes"),
    );
    stack.with_default_family(FAMILY);
    stack.with_default_monospace(FAMILY);
    stack
}

/// The fonts of every code view, loaded when the first file opens.
pub fn shared() -> SharedFonts {
    static FONTS: OnceLock<SharedFonts> = OnceLock::new();
    let load = || {
        let stack = &mut stack();
        #[cfg(feature = "gui")]
        stack.with_system_fonts(&quasar_text::SystemFonts::scan());
        let engine = stack.build("en-US").expect("the built-in font loads");
        Arc::new(Mutex::new(engine))
    };
    FONTS.get_or_init(load).clone()
}

/// A view of a file.
pub fn view() -> TextView {
    let style = TextStyle::new(SIZE)
        .with_family(FAMILY)
        .with_line_height(CELL.1)
        .with_cell(Some(CELL.0));
    TextView::new(shared(), style).expect("a sound style")
}
