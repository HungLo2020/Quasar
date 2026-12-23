//! Widgets with text in fonts whose letters are parts of pictures.
#![cfg(feature = "render2d")]
use quasar_render_2d::{
    Canvas, FontPage, Image, Letter, LetterShadow, PictureFont, Quad, ShadowColor, TextureId,
    Textures, reference::rasterize,
};
use quasar_ui::{
    ActionId, Color, Edges, LabelWrap, Layer, LayoutItem, Length, NodeId, PaintCommand,
    PictureFace, PictureText, Rect, RichSpan, TextLook, TextStyle, Theme, Ui, UiInput, UiRenderer,
    UiText, Widget,
};

const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const PLAIN: TextLook = TextLook::PLAIN;

/// `i` is 1 wide, `n` 5, `m` 7 and `…` 3, one unit apart; a space is 4.
fn font(texture: TextureId) -> PictureFont {
    let mut font = PictureFont::new(8.0);
    font.line_height = 10.0;
    let page = font.add_page(FontPage::new(texture));
    for (char, width) in [('i', 1.0), ('n', 5.0), ('m', 7.0), ('…', 3.0)] {
        let part = Rect::new(0.0, 0.0, width, 7.0).into();
        font.set(char, Letter::new(page, part, part, width + 1.0));
    }
    font.set(' ', Letter::space(4.0));
    font
}

fn textures() -> (Textures, TextureId) {
    let mut textures = Textures::default();
    let sheet = textures.insert(Image::new(8, 8, vec![255; 256]).unwrap());
    (textures, sheet)
}

/// A theme with text of size 8.
fn theme() -> Theme {
    Theme {
        font_size: 8.0,
        heading_size: 16.0,
        small_size: 8.0,
        ..Theme::retro()
    }
}

struct Scene {
    ui: Ui,
    id: NodeId,
    text: PictureText,
    sheet: TextureId,
    textures: Textures,
}

impl Scene {
    fn new(widget: Widget, size: (Length, Length)) -> Self {
        let (textures, sheet) = textures();
        let mut ui = Ui::new(theme());
        let id = ui.add_root(
            widget,
            LayoutItem::size(size.0, size.1),
            Layer::Normal,
            false,
        );
        let text = PictureText::new(font(sheet));
        let mut scene = Self {
            ui,
            id,
            text,
            sheet,
            textures,
        };
        scene.update(UiInput::default());
        scene
    }
    fn update(&mut self, input: UiInput) {
        self.ui
            .update(&input, VIEW, 1.0, Edges::ZERO, &self.text, 1.0 / 60.0);
    }
    fn rect(&self) -> Rect {
        self.ui
            .layout_entries()
            .iter()
            .find(|entry| entry.id == self.id)
            .unwrap()
            .rect
    }
    fn canvas(&self) -> Canvas {
        let mut painter = UiRenderer::new();
        painter.set_picture_text(Some(self.text.clone()));
        let mut canvas = Canvas::new(400, 300).unwrap();
        painter.draw(&mut canvas, &self.ui);
        canvas
    }
    fn letters(&self) -> Vec<Quad> {
        let quads = self.canvas().quads().to_vec();
        let mut letters = quads;
        letters.retain(|quad| quad.texture == self.sheet);
        letters
    }
    /// The left edges of the letters.
    fn starts(&self) -> Vec<f32> {
        self.letters().iter().map(|quad| quad.origin[0]).collect()
    }
}

fn auto() -> (Length, Length) {
    (Length::Auto, Length::Auto)
}

fn label(text: &str) -> Widget {
    Widget::label(UiText::literal(text), TextStyle::Body)
}

#[test]
fn labels_and_buttons_fit_letters_of_different_widths() {
    let scene = Scene::new(label("min mi"), auto());
    let rect = scene.rect();
    // 8 + 2 + 6 + 4 + 8 + 2.
    assert_eq!((rect.width, rect.height), (30.0, 10.0));
    let at = [0.0, 8.0, 10.0, 20.0, 28.0].map(|x| rect.x + x);
    assert_eq!(scene.starts(), at);

    let button = Widget::Button {
        text: UiText::literal("mi"),
        action: Some(ActionId::new(1)),
    };
    let scene = Scene::new(button, (Length::fixed(50.0), Length::fixed(20.0)));
    let left = scene.rect().x + 20.0;
    assert_eq!(scene.starts(), [left, left + 8.0]);
}

#[test]
fn wrapped_and_shortened_labels_use_the_letters_widths() {
    let wrapped = Widget::wrapped_label(UiText::literal("mm iii iii mm"), TextStyle::Body, None);
    let scene = Scene::new(wrapped, (Length::fixed(26.0), Length::Auto));
    // "mm iii" is 26 wide, and so is "iii mm".
    assert_eq!(scene.rect().height, 20.0);
    let left = scene.rect().x;
    let line = [0.0, 8.0, 20.0, 22.0, 24.0, 0.0, 2.0, 4.0, 10.0, 18.0];
    assert_eq!(scene.starts(), line.map(|x| left + x));
    let tops: Vec<f32> = scene.letters().iter().map(|q| q.origin[1]).collect();
    assert_eq!(tops[5] - tops[0], 10.0);

    let short = Widget::shortened_label(UiText::literal("iiimmm"), TextStyle::Body, 1);
    let scene = Scene::new(short, (Length::fixed(18.0), Length::Auto));
    let left = scene.rect().x;
    assert_eq!(scene.starts(), [0.0, 2.0, 4.0, 6.0, 14.0].map(|x| left + x));
}

fn field(text: &str) -> Scene {
    let widget = Widget::TextInput {
        text: text.into(),
        placeholder: UiText::literal(""),
        cursor: 0,
        anchor: 0,
        max_len: 64,
        password: false,
        action: None,
    };
    Scene::new(widget, (Length::fixed(200.0), Length::fixed(24.0)))
}

#[test]
fn the_caret_of_a_text_field_stands_between_the_right_letters() {
    let mut scene = field("mini m");
    let starts = scene.starts();
    let left = starts[0];
    assert_eq!(starts, [0.0, 8.0, 10.0, 16.0, 22.0].map(|x| left + x));
    let middle = scene.rect().y + 12.0;
    // Where a click goes, and between which letters that is.
    for (x, cursor, caret) in [
        (1.0, 0, 0.0),
        (7.0, 1, 8.0),
        (12.0, 2, 10.0),
        (15.0, 3, 16.0),
    ] {
        scene.update(UiInput::default().with_pointer(left + x, middle).pressed());
        scene.update(UiInput::default());
        let Widget::TextInput { cursor: at, .. } = scene.ui.node(scene.id).unwrap().widget else {
            unreachable!()
        };
        assert_eq!(at, cursor, "clicked at {x}");
        let commands = scene.ui.paint_list(&scene.text);
        let place = commands.iter().find_map(|command| match command {
            PaintCommand::TextField { caret, .. } => Some(caret.x),
            _ => None,
        });
        assert_eq!(place, Some(left + caret));
        let carets = scene.canvas();
        let drawn = carets.quads().iter().any(|quad| {
            quad.texture == TextureId::WHITE && (quad.origin[0], quad.x[0]) == (left + caret, 1.0)
        });
        assert!(drawn, "no caret at {caret}");
        // Move away, so that the next click is no double click.
        for _ in 0..60 {
            scene.update(UiInput::default());
        }
    }
}

fn rich(spans: Vec<RichSpan>, wrap: LabelWrap, width: Length) -> Scene {
    let widget = Widget::RichText {
        spans,
        style: TextStyle::Body,
        wrap,
        max_width: None,
    };
    Scene::new(widget, (width, Length::Auto))
}

const RED: Color = Color::rgb(255, 0, 0);

#[test]
fn runs_of_several_looks_are_as_wide_as_they_are_measured() {
    let line = |bold| {
        vec![
            RichSpan::text("mi  n"),
            RichSpan::run("in", Some(RED), PLAIN.bold().underline()),
            RichSpan::run("m", None, if bold { PLAIN.bold() } else { PLAIN.strike() }),
        ]
    };
    for (bold, end) in [(false, 42.0), (true, 43.0)] {
        // With lines under and through the end, the last pixel is the width.
        let mut spans = line(bold);
        spans.push(RichSpan::run(" ", None, PLAIN.underline()));
        let scene = rich(spans, LabelWrap::None, Length::Auto);
        let rect = scene.rect();
        assert_eq!(rect.width, end + 4.0);
        let pixels = rasterize(&scene.canvas(), &scene.textures).unwrap();
        let background = pixels[pixels.len() - 4..].to_vec();
        let drawn = |x: usize, y: usize| pixels[(y * 400 + x) * 4..][..4] != background[..];
        let edge = (0..300)
            .filter_map(|y| (0..400).rfind(|x| drawn(*x, y)))
            .max();
        assert_eq!(edge.unwrap() as f32 + 1.0, rect.x + end + 4.0);
        // Spaces inside stay, and the runs follow each other without a gap.
        let starts: Vec<f32> = [0.0, 8.0, 18.0, 24.0, 25.0, 27.0, 28.0, 34.0]
            .iter()
            .map(|x| rect.x + x)
            .collect();
        assert_eq!(scene.starts()[..8], starts);
        assert_eq!(scene.letters()[3].color, RED.into());
        assert_ne!(scene.letters()[0].color, RED.into());
    }
}

/// Text and place of what is painted.
fn painted(scene: &Scene) -> Vec<(String, f32, f32)> {
    let (left, top) = (scene.rect().x, scene.rect().y);
    let commands = scene.ui.paint_list(&scene.text);
    let run = |command: PaintCommand| match command {
        PaintCommand::Text { text, position, .. } => {
            Some((text, position.x - left, position.y - top))
        }
        _ => None,
    };
    commands.into_iter().filter_map(run).collect()
}

#[test]
fn runs_wrap_as_one_text() {
    let spans = vec![
        RichSpan::text("iii ii"),
        RichSpan::run("m", None, PLAIN.bold()),
        RichSpan::text("i n"),
    ];
    // "iii" is 6 wide, and the word of three runs after it 4 + 9 + 2.
    let scene = rich(spans.clone(), LabelWrap::Word, Length::fixed(24.0));
    let at = |text: &str, x, y| (text.to_owned(), x, y);
    let word = [at("ii", 0.0, 10.0), at("m", 4.0, 10.0)];
    let mut rows = vec![at("iii", 0.0, 0.0)];
    rows.extend(word);
    rows.extend([at("i", 13.0, 10.0), at("n", 0.0, 20.0)]);
    assert_eq!(painted(&scene), rows);
    assert_eq!(scene.rect().height, 30.0);
    let scene = rich(spans, LabelWrap::Word, Length::fixed(25.0));
    let rows = painted(&scene);
    assert_eq!(rows.last(), Some(&at("n", 0.0, 10.0)));

    // A word that no row holds goes on in the next one.
    let long = vec![
        RichSpan::text("i mm"),
        RichSpan::run("mmm", None, PLAIN.italic()),
        RichSpan::text(" i"),
    ];
    let scene = rich(long, LabelWrap::Word, Length::fixed(20.0));
    let rows = [
        at("i", 0.0, 0.0),
        at("mm", 0.0, 10.0),
        at("mm", 0.0, 20.0),
        at("m", 0.0, 30.0),
        at("i", 12.0, 30.0),
    ];
    assert_eq!(painted(&scene), rows);

    // Two breaks leave an empty row.
    let spans = vec![
        RichSpan::text("i\n\nn"),
        RichSpan::Break,
        RichSpan::text("m"),
    ];
    let scene = rich(spans, LabelWrap::Word, Length::fixed(99.0));
    let rows = [at("i", 0.0, 0.0), at("n", 0.0, 20.0), at("m", 0.0, 30.0)];
    assert_eq!(painted(&scene), rows);
}

#[test]
fn each_style_has_its_font_and_shadow() {
    let mut scene = Scene::new(
        Widget::label(UiText::literal("i"), TextStyle::Heading),
        auto(),
    );
    let mut large = font(scene.sheet);
    large.size = 4.0;
    let shadow = LetterShadow::new(ShadowColor::Darker(0.25));
    let face = PictureFace::from(large).with_shadow(shadow);
    scene.text = scene.text.clone().with_face(TextStyle::Heading, face);
    scene.update(UiInput::default());
    // Text of size 16 in a font of size 4.
    assert_eq!(scene.rect().height, 40.0);
    let letters = scene.letters();
    assert_eq!(letters.len(), 2);
    let (dark, light) = (&letters[0], &letters[1]);
    assert_eq!(dark.origin, light.origin.map(|at| at + 4.0));
    assert!(dark.color.0[0] < light.color.0[0]);
}

#[test]
fn a_pixel_grid_keeps_letters_whole() {
    let mut scene = Scene::new(label("nin"), auto());
    // Letters at half the size of their pixels.
    let part = Rect::new(0.0, 0.0, 7.0, 7.0).into();
    let place = Rect::new(0.0, 0.0, 3.5, 3.5).into();
    let small = Letter::new(0, part, place, 4.5);
    scene.text.body.font.set('n', small);
    scene.ui.set_pixel_grid(Some(2));
    scene.update(UiInput::default());
    let left = scene.rect().x;
    assert_eq!(scene.starts(), [left, left + 9.0, left + 13.0]);
    // 4.5 + 2 + 4.5 is a whole number already; one more letter is rounded up.
    assert_eq!(scene.rect().width, 22.0);
    let mut odd = Scene::new(label("n"), auto());
    odd.text = scene.text.clone();
    odd.ui.set_pixel_grid(Some(2));
    odd.update(UiInput::default());
    assert_eq!(odd.rect().width, 10.0);
}

#[cfg(feature = "text")]
#[test]
fn shaped_fonts_stand_in_for_letters_that_are_missing() {
    use quasar_ui::{ShapedTextMeasure, TextMeasure, UiTextStyles, Vec2};
    const DEJAVU: &[u8] = include_bytes!("../../quasar-text/tests/fonts/DejaVuSans.ttf");
    let mut fonts = quasar_text::FontStack::new();
    fonts.add_font(quasar_text::FontData::new("DejaVuSans.ttf", DEJAVU));
    fonts.with_default_family("DejaVu Sans");
    let engine = std::rc::Rc::new(std::cell::RefCell::new(fonts.build("en-US").unwrap()));
    let shaped = ShapedTextMeasure::new(engine, UiTextStyles::new("DejaVu Sans"));
    let own = PictureText::new(font(TextureId::WHITE));
    let both = own.clone().with_shaped(shaped.clone());

    let width = |measure: &dyn TextMeasure, text: &str| measure.measure(text, 8.0).x;
    let word = width(&shaped, "Привет");
    assert_eq!(width(&own, "mi Привет n"), 24.0);
    assert_eq!(width(&both, "mi Привет n"), 24.0 + word);
    assert_eq!(width(&both, "mi n"), 20.0);
    let end = |index| {
        both.caret_x("mi Привет n", TextStyle::Body, 8.0, index)
            .unwrap()
    };
    assert_eq!(
        [end(2), end(3), end(9), end(11)],
        [10.0, 14.0, 14.0 + word, 24.0 + word]
    );
    let second = shaped.caret_x("Привет", TextStyle::Body, 8.0, 1).unwrap();
    assert_eq!(end(4), 14.0 + second);
    let index = |x| both.caret_index("mi Привет n", TextStyle::Body, 8.0, x);
    assert_eq!(index(8.5), Some(1));
    assert_eq!(index(14.0 + second), Some(4));
    assert_eq!(index(999.0), Some(11));
    let size = both.measure_look("m\nmm", TextStyle::Body, PLAIN.bold(), 8.0);
    assert_eq!(size, Vec2::new(18.0, 20.0));
}

#[cfg(feature = "text-render2d")]
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn shaped_letters_are_drawn_among_those_of_pictures() {
    use quasar_frame::{Gpu, OffscreenTarget};
    use quasar_render_2d::{DisplayOptions, LoadOp, RenderState2D};
    use quasar_ui::{TextMeasure, TextRenderer, TextRendererOptions, UiTextStyles};
    const DEJAVU: &[u8] = include_bytes!("../../quasar-text/tests/fonts/DejaVuSans.ttf");
    let mut fonts = quasar_text::FontStack::new();
    fonts.add_font(quasar_text::FontData::new("DejaVuSans.ttf", DEJAVU));
    fonts.with_default_family("DejaVu Sans");
    let engine = std::rc::Rc::new(std::cell::RefCell::new(fonts.build("en-US").unwrap()));
    let styles = UiTextStyles::new("DejaVu Sans");
    let shaped = TextRenderer::new(engine, styles, TextRendererOptions::default()).unwrap();

    let spans = vec![
        RichSpan::text("mi Привет n"),
        RichSpan::run("mñm", Some(RED), PLAIN.bold().underline()),
    ];
    let mut scene = rich(spans, LabelWrap::None, Length::Auto);
    scene.text = scene.text.clone().with_shaped(shaped.measure());
    scene.text.body.shadow = Some(LetterShadow::new(ShadowColor::Darker(0.25)));
    scene.ui.set_theme(Theme {
        font_size: 16.0,
        ..theme()
    });
    scene.update(UiInput::default());
    let mut painter = UiRenderer::new();
    painter.enable_text(shaped);
    painter.set_picture_text(Some(scene.text.clone()));

    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let (ui, textures) = (&scene.ui, &mut scene.textures);
    painter
        .prepare_text(&mut state, &gpu, textures, ui)
        .unwrap();
    let mut canvas = Canvas::new(400, 300).unwrap();
    painter.draw(&mut canvas, ui);
    let target = OffscreenTarget::new(&gpu, 400, 300).unwrap();
    let report = target
        .render(&gpu, |gpu, target| {
            let options = DisplayOptions::default();
            let drawn = state.prepare(gpu, &canvas, textures, target, options, LoadOp::Clear)?;
            Ok(vec![drawn.commands])
        })
        .unwrap();
    if let Some(path) = std::env::var_os("QUASAR_TEXT_PICTURE") {
        let picture = image::RgbaImage::from_raw(400, 300, report.rgba.clone()).unwrap();
        picture.save(path).unwrap();
    }
    let rect = scene.rect();
    let from = scene.text.measure("mi ", 16.0).x + rect.x;
    let to = from + scene.text.measure("Привет", 16.0).x;
    let column = |x: usize| {
        let rows = rect.y as usize..rect.bottom() as usize;
        rows.filter(|y| {
            report.rgba[(y * 400 + x) * 4..][..3]
                .iter()
                .any(|c| *c > 150)
        })
        .count()
    };
    let filled = (from as usize..to as usize).filter(|x| column(*x) > 0);
    assert!(filled.count() > 25, "the shaped word is missing");
    let red = report.rgba.chunks(4).filter(|p| p[0] > 200 && p[1] < 60);
    assert!(red.count() > 100);
    target.release(&gpu).unwrap();
}
