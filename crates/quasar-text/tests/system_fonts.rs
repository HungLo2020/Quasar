//! Fonts installed on the computer. What is installed differs, so these
//! check what must hold for any set of fonts, and pass on a computer without
//! any.
#![cfg(feature = "system-fonts")]
use quasar_text::{FontStack, SystemFonts, TextError, TextStyle};

#[test]
fn installed_fonts_draw_text_without_shipping_any() {
    let fonts = SystemFonts::scan();
    let mut stack = FontStack::new();
    stack.with_system_fonts(&fonts);
    if fonts.is_empty() {
        assert!(matches!(stack.build("en-US"), Err(TextError::NoFonts)));
        return;
    }
    let families = fonts.families();
    assert!(families.windows(2).all(|pair| pair[0].name < pair[1].name));
    let normal = fonts
        .default_family()
        .expect("a family for text")
        .to_owned();
    assert_eq!(fonts.find(&normal.to_uppercase()).as_ref(), Some(&normal));
    assert_eq!(fonts.find("No Such Family"), None);

    let mut engine = stack.build("en-US").unwrap();
    assert_eq!(engine.default_family(), normal);
    let (width, _) = engine.measure("Hello", &TextStyle::new(16.0)).unwrap();
    assert!(width > 0.0);
    if let Some(mono) = fonts.default_monospace() {
        let style = TextStyle::new(16.0).with_family(mono);
        let (narrow, _) = engine.measure("iiii", &style).unwrap();
        let (wide, _) = engine.measure("mmmm", &style).unwrap();
        assert!((narrow - wide).abs() < 0.01, "{mono} is not monospaced");
    }
}

#[test]
fn a_programs_own_font_stays_first() {
    let mut stack = FontStack::new();
    stack.add_bytes("own", include_bytes!("fonts/DejaVuSans.ttf").as_slice());
    stack.with_system_fonts(&SystemFonts::scan());
    let engine = stack.build("en-US").unwrap();
    assert_eq!(engine.default_family(), "DejaVu Sans");
}
