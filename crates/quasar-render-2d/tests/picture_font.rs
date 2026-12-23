//! Fonts whose letters are parts of pictures, down to the pixel.
use quasar_render_2d::{
    Camera2D, Canvas, Color, CoverageImage, FontPage, Image, Letter, LetterLook, LetterShadow,
    Mask, PictureFont, Rect, ShadowColor, Textures, Transform2D, reference::rasterize,
};
use std::sync::Arc;

const WHITE: Color = Color::WHITE;

/// Letters that are filled boxes 6 units tall: `l` 1 wide, `m` 5 wide, and on
/// a page of twice the detail `é`, 3.5 units wide.
fn font(textures: &mut Textures) -> PictureFont {
    let sheet = Image::new(16, 8, vec![255; 16 * 8 * 4]).unwrap();
    let fine = CoverageImage::new(32, 16, vec![255; 32 * 16]).unwrap();
    let mut font = PictureFont::new(8.0);
    font.line_height = 9.0;
    let page = font.add_page(FontPage::new(textures.insert(sheet)));
    let fine = font.add_page(FontPage::new(textures.insert_coverage(fine)).with_step(0.5));
    let letter = |width: f32| {
        let (source, place) = (
            Rect::new(0.0, 0.0, width, 6.0),
            Rect::new(0.0, 1.0, width, 6.0),
        );
        Letter::new(page, source, place, width + 1.0)
    };
    font.set('l', letter(1.0));
    font.set('m', letter(5.0));
    let source = Rect::new(0.0, 0.0, 7.0, 12.0);
    let place = Rect::new(0.0, 1.0, 3.5, 6.0);
    font.set('é', Letter::new(fine, source, place, 4.5));
    font.set(' ', Letter::space(4.0));
    font.set('\u{f801}', Letter::space(-1.0));
    font
}

/// What is drawn, one character for each pixel: `#` for white, `-` for
/// anything else that is not the background.
fn shown(canvas: &Canvas, textures: &Textures) -> Vec<String> {
    let pixels = rasterize(canvas, textures).unwrap();
    let sign = |p: &[u8]| match p[..3] {
        [0, 0, 0] => '.',
        [255, 255, 255] => '#',
        _ => '-',
    };
    let row = canvas.width() as usize * 4;
    let line = |r: &[u8]| r.chunks(4).map(sign).collect::<String>();
    pixels.chunks(row).map(line).collect()
}

fn draw(text: &str, look: &LetterLook, (width, height): (u32, u32)) -> Vec<String> {
    let mut textures = Textures::default();
    let font = font(&mut textures);
    let mut canvas = Canvas::new(width, height).unwrap();
    font.draw(&mut canvas, text, [0.0, 0.0], 8.0, look);
    shown(&canvas, &textures)
}

/// The column after the last pixel that is drawn.
fn right_edge(rows: &[String]) -> usize {
    let edge = |row: &String| row.rfind(['#', '-']).map_or(0, |at| at + 1);
    rows.iter().map(edge).max().unwrap()
}

#[test]
fn letters_stand_as_far_apart_as_they_are_wide() {
    let rows = draw("ml m", &LetterLook::new(WHITE), (20, 8));
    assert_eq!(rows[0], ".".repeat(20));
    for row in &rows[1..7] {
        assert_eq!(row, "#####.#.....#####...");
    }
    assert_eq!(rows[7], ".".repeat(20));
    // A letter that only moves back.
    let back = draw("m\u{f801}m", &LetterLook::new(WHITE), (12, 8));
    assert_eq!(back[1], "##########..");
}

#[test]
fn text_is_as_wide_as_it_is_measured() {
    let mut textures = Textures::default();
    let font = font(&mut textures);
    for text in ["m", "lml", "l mm l", "éé", "mél", "m\u{f801}l"] {
        for (size, bold) in [(8.0, false), (8.0, true), (24.0, false), (24.0, true)] {
            let mut look = LetterLook::new(WHITE);
            look.bold = bold;
            // The line under the text is as wide as the text.
            look.underline = true;
            let mut canvas = Canvas::new(128, 32).unwrap();
            font.draw(&mut canvas, text, [0.0, 0.0], size, &look);
            let [width, height] = font.measure(text, size, bold);
            assert_eq!(height, 9.0 * size / 8.0);
            let line = &shown(&canvas, &textures)[size as usize];
            let drawn = line.rfind('#').unwrap() + 1;
            assert_eq!(drawn as f32, width.round(), "{text:?} {size} {bold}");
            assert_eq!(font.caret_x(text, size, bold, text.chars().count()), width);
        }
    }
    assert_eq!(font.measure("m\nmm\nl", 16.0, false), [24.0, 54.0]);
    assert_eq!(font.measure("", 8.0, false), [0.0, 9.0]);
}

#[test]
fn bold_letters_are_drawn_twice_and_italic_ones_lean() {
    let mut look = LetterLook::new(WHITE);
    look.bold = true;
    assert_eq!(draw("ll", &look, (8, 8))[3], "##.##...");
    // Half as far for the page with twice the detail: 3.5 and then 4 wide.
    let rows = draw("él", &look, (10, 8));
    assert_eq!(rows[3], "####.##...");

    look.bold = false;
    look.italic = true;
    let mut textures = Textures::default();
    let font = font(&mut textures);
    let mut canvas = Canvas::new(8, 8).unwrap();
    font.draw(&mut canvas, "l", [2.0, 0.0], 8.0, &look);
    let rows = shown(&canvas, &textures);
    // Over the middle of the line it leans to the right, below to the left.
    assert_eq!(
        (rows[1].as_str(), rows[6].as_str()),
        ("...#....", ".#......")
    );
    assert_eq!(rows[4], "..#.....");
    // What is drawn next does not lean.
    assert_eq!(canvas.transform(), Transform2D::IDENTITY);
}

#[test]
fn a_shadow_lies_behind_all_letters() {
    let mut look = LetterLook::new(WHITE);
    look.shadow = Some(LetterShadow::new(ShadowColor::Darker(0.25)));
    let rows = draw("ll", &look, (6, 9));
    assert_eq!(rows[1], "#.#...");
    assert_eq!(rows[2], "#-#-..");
    assert_eq!(rows[7], ".-.-..");
    let shadow = LetterShadow::new(ShadowColor::Darker(0.25));
    assert_eq!(
        shadow.color_for(Color([200, 100, 0, 90])),
        Color([50, 25, 0, 90])
    );
    let own = LetterShadow::new(ShadowColor::Fixed(Color([9, 8, 7, 128])));
    assert_eq!(
        own.color_for(Color([200, 100, 0, 255])),
        Color([9, 8, 7, 128])
    );
    assert_eq!(own.color_for(Color([200, 100, 0, 0])).0[3], 0);
    // The page with twice the detail: half a unit, so one pixel at size 16.
    let mut textures = Textures::default();
    let font = font(&mut textures);
    let mut canvas = Canvas::new(12, 18).unwrap();
    font.draw(&mut canvas, "é", [0.0, 0.0], 16.0, &look);
    let rows = shown(&canvas, &textures);
    assert_eq!(rows[5], "#######-....");
    assert_eq!(rows[14], ".-------....");
    assert_eq!(right_edge(&rows), 8);
}

/// A shadow has the shape of its letters, also when they lean, and wherever
/// the pixels are.
#[test]
fn the_shadow_of_italic_letters_is_the_letters_moved() {
    let mut textures = Textures::default();
    let mut font = font(&mut textures);
    // The shadow of a page is moved by its own step.
    for (text, step) in [("lm l", 1.0), ("éé", 0.5)] {
        for (scale, whole_pixels, bold) in [
            (3.0, true, false),
            (3.0, false, true),
            (4.0, true, true),
            (2.5, false, false),
        ] {
            if whole_pixels && (step * scale) % 1.0 != 0.0 {
                // Drawn by hand between pixels, it would not be the same letter.
                continue;
            }
            font.whole_pixels = whole_pixels;
            let mut look = LetterLook::new(WHITE);
            (look.italic, look.bold) = (true, bold);
            let mut dark = look;
            let shadow = LetterShadow::new(ShadowColor::Darker(0.25));
            dark.color = shadow.color_for(WHITE);
            let picture = |draw: &dyn Fn(&mut Canvas)| {
                let mut canvas = Canvas::new(80, 48).unwrap();
                canvas.set_transform(Transform2D::scale(scale, scale));
                draw(&mut canvas);
                rasterize(&canvas, &textures).unwrap()
            };
            let by_hand = picture(&|canvas| {
                font.draw(canvas, text, [1.0 + step, 1.0 + step], 8.0, &dark);
                font.draw(canvas, text, [1.0, 1.0], 8.0, &look);
            });
            let mut shaded = look;
            shaded.shadow = Some(shadow);
            let shaded = picture(&|canvas| font.draw(canvas, text, [1.0, 1.0], 8.0, &shaded));
            assert!(by_hand == shaded, "{text} at {scale}, {whole_pixels}");
        }
    }
}

#[test]
fn lines_go_under_and_through_the_text() {
    let mut look = LetterLook::new(WHITE);
    look.underline = true;
    look.strike = true;
    let mut textures = Textures::default();
    let mut font = font(&mut textures);
    font.strike = 0.0;
    let mut canvas = Canvas::new(8, 9).unwrap();
    font.draw(&mut canvas, "l l", [0.0, 0.0], 8.0, &look);
    let rows = shown(&canvas, &textures);
    assert_eq!(rows[0], "########");
    assert_eq!(rows[3], "#.....#.");
    assert_eq!(rows[8], "########");
}

#[test]
fn the_caret_stands_between_letters() {
    let font = font(&mut Textures::default());
    // Edges at 0, 2, 8 and 12.
    let index = |x| font.caret_index("lm ", 8.0, false, x);
    assert_eq!(
        [-5.0, 0.9, 1.1, 4.9, 5.1, 9.9, 10.1, 99.0].map(index),
        [0, 0, 1, 1, 2, 2, 3, 3]
    );
    assert_eq!(font.caret_x("lm ", 16.0, true, 2), 20.0);
}

#[test]
fn letters_start_on_whole_pixels_of_the_target() {
    let mut textures = Textures::default();
    let mut font = font(&mut textures);
    let look = LetterLook::new(WHITE);
    let origins = |font: &PictureFont, canvas: &mut Canvas| {
        font.draw(canvas, "éél", [0.3, 0.3], 8.0, &look);
        let quads = canvas.quads().iter();
        quads.map(|q| q.origin[0]).collect::<Vec<_>>()
    };
    let mut canvas = Canvas::new(60, 60).unwrap();
    assert_eq!(origins(&font, &mut canvas), [0.0, 5.0, 9.0]);
    // Two pixels for each unit: halves are whole pixels.
    let mut canvas = Canvas::new(60, 60).unwrap();
    canvas.set_projection(Some([30.0, 30.0])).unwrap();
    assert_eq!(origins(&font, &mut canvas), [0.5, 5.0, 9.5]);
    let mut canvas = Canvas::new(60, 60).unwrap();
    canvas.set_transform(Transform2D::scale(2.0, 2.0));
    assert_eq!(origins(&font, &mut canvas), [1.0, 10.0, 19.0]);
    // Turned, there are none.
    let mut canvas = Canvas::new(60, 60).unwrap();
    canvas.set_camera(Camera2D {
        center: [30.0, 30.0],
        zoom: 1.0,
        rotation: 0.5,
    });
    origins(&font, &mut canvas);
    let [first, second] = [0, 1].map(|i| canvas.quads()[i].origin);
    let apart = (second[0] - first[0]).hypot(second[1] - first[1]);
    assert!((apart - 4.5).abs() < 1e-4, "{apart}");
    font.whole_pixels = false;
    let mut canvas = Canvas::new(60, 60).unwrap();
    assert_eq!(origins(&font, &mut canvas)[0], 0.3);
}

#[test]
fn missing_letters_come_from_another_font_or_have_a_sign() {
    let mut textures = Textures::default();
    let mut font = font(&mut textures);
    let look = LetterLook::new(WHITE);
    assert!(!font.covers("lä"));
    assert_eq!(font.measure("ä", 8.0, false)[0], 0.0);

    let mut other = PictureFont::new(16.0);
    let page = other.add_page(FontPage::new(
        textures.insert(Image::new(8, 8, vec![255; 256]).unwrap()),
    ));
    let place = Rect::new(0.0, 0.0, 8.0, 8.0);
    other.set('ä', Letter::new(page, place, place, 10.0));
    font.set_fallback(Some(Arc::new(other)));
    assert!(font.covers("lä\nm"));
    // Half as large, as its letters are made for a size twice as large.
    assert_eq!(font.measure("lä", 8.0, false)[0], 7.0);
    let mut canvas = Canvas::new(8, 8).unwrap();
    font.draw(&mut canvas, "lä", [0.0, 0.0], 8.0, &look);
    assert_eq!(shown(&canvas, &textures)[0], "..####..");

    font.set_missing(font.letter('m').copied());
    assert_eq!(font.measure("ß", 8.0, false)[0], 6.0);
    assert!(font.letter('ß').is_none());
}

#[test]
fn the_letters_not_shown_cost_nothing() {
    let mut textures = Textures::default();
    let page = CoverageImage::new(1024, 1024, vec![255; 1024 * 1024]).unwrap();
    let mut font = PictureFont::new(8.0);
    let page = font.add_page(FontPage::new(textures.insert_coverage(page)).with_step(0.5));
    let chars = (0x100..).filter_map(char::from_u32).take(50_000);
    for (i, char) in chars.enumerate() {
        let source = Rect::new((i % 128 * 8) as f32, (i / 128 * 2) as f32, 8.0, 2.0);
        font.set(
            char,
            Letter::new(page, source, Rect::new(0.0, 0.0, 4.0, 1.0), 4.5),
        );
    }
    let mut canvas = Canvas::new(64, 16).unwrap();
    font.draw(
        &mut canvas,
        "一二",
        [0.0, 0.0],
        8.0,
        &LetterLook::new(WHITE),
    );
    assert_eq!(canvas.quads().len(), 2);
    // A copy with one more letter has its own, and the first is as before.
    let mut copy = font.clone();
    copy.set('一', Letter::space(99.0));
    assert_eq!(copy.measure("一二", 8.0, false)[0], 103.5);
    assert_eq!(font.measure("一二", 8.0, false)[0], 9.0);
}

const FNT: &str = r#"info face="Pixel Sans" size=-8 bold=0
common lineHeight=9 base=7 scaleW=16 scaleH=8 pages=2 packed=0
page id=0 file="pixel sans_0.png"
page id=1 file="pixel sans_1.png"
chars count=5
char id=-1   x=0 y=0 width=5 height=7 xoffset=0 yoffset=0 xadvance=6 page=0 chnl=15
char id=32   x=0 y=0 width=0 height=0 xoffset=0 yoffset=0 xadvance=4 page=0 chnl=15
char id=65   x=5 y=1 width=4 height=6 xoffset=1 yoffset=1 xadvance=6 page=1 chnl=15
char id=55296 x=5 y=1 width=4 height=6 xoffset=1 yoffset=1 xadvance=6 page=1 chnl=15
kernings count=0
"#;

#[test]
fn a_bmfont_file_makes_a_font() {
    let (font, pages) = PictureFont::from_fnt(FNT).unwrap();
    assert_eq!(pages, ["pixel sans_0.png", "pixel sans_1.png"]);
    assert_eq!(
        (font.size, font.line_height, font.underline),
        (8.0, 9.0, 8.0)
    );
    assert_eq!(font.pages().len(), 2);
    let source = Rect::new(5.0, 1.0, 4.0, 6.0);
    let place = Rect::new(1.0, 1.0, 4.0, 6.0);
    assert_eq!(font.letter('A'), Some(&Letter::new(1, source, place, 6.0)));
    assert_eq!(font.letter(' '), Some(&Letter::space(4.0)));
    assert_eq!(font.measure("A é", 8.0, false), [16.0, 9.0]);
}

#[test]
fn a_broken_font_file_says_where() {
    let error = |text: &str| PictureFont::from_fnt(text).unwrap_err().to_string();
    assert!(error("BMF\u{3}").contains("text format"));
    assert!(error("<?xml version=\"1.0\"?><font/>").contains("text format"));
    assert!(error("").contains("without letters"));
    let line = |from: &str, to: &str| error(&FNT.replace(from, to));
    assert_eq!(
        line("x=5 y=1", "x=five y=1"),
        "line 8: x is not a number: five"
    );
    assert_eq!(line("xadvance=4", ""), "line 7: char has no xadvance");
    assert_eq!(
        line("page id=1", "page id=2"),
        "line 4: pages must be numbered from 0 on, in order"
    );
    assert!(line("xadvance=6 page=1", "xadvance=6 page=3").contains("page 3"));
}

#[test]
fn the_built_in_letters_say_what_they_lack() {
    let font = PictureFont::built_in();
    assert!(font.covers("Level 12: 3/4+"));
    assert!(!font.covers("Hello!"));
    let drawn = |text: &str| {
        let mut canvas = Canvas::new(40, 8).unwrap();
        canvas.text([0.0, 0.0], text, 1.0, WHITE);
        shown(&canvas, &Textures::default())
    };
    assert_eq!(drawn("Ab!"), drawn("AB?"));
    assert!(drawn("a")[1].contains('#'));
}

#[test]
fn a_mask_of_another_canvas_is_none() {
    let mut textures = Textures::default();
    let texture = textures.insert(Image::new(1, 1, vec![255; 4]).unwrap());
    let place = Rect::new(0.0, 0.0, 8.0, 8.0);
    let mut one = Canvas::new(8, 8).unwrap();
    one.set_mask(Some(Mask {
        texture,
        source: None,
        destination: place,
    }));
    let mut other = Canvas::new(8, 8).unwrap();
    other.restore_mask(one.mask());
    assert_eq!(other.mask(), None);
    one.restore_mask(one.mask());
    assert!(one.mask().is_some());
}
