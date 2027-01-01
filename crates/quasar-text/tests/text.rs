use quasar_text::{
    AtlasConfig, FontData, FontStack, GlyphCache, TextAlign, TextEngine, TextStyle, TextWrap,
};

const DEJAVU: &[u8] = include_bytes!("fonts/DejaVuSans.ttf");
const DEJAVU_BOLD: &[u8] = include_bytes!("fonts/DejaVuSans-Bold.ttf");
const DEVANAGARI: &[u8] = include_bytes!("fonts/NotoSansDevanagari-Regular.ttf");
const NIMBUS: &[u8] = include_bytes!("fonts/NimbusSans-Regular.otf");

fn engine() -> TextEngine {
    let mut stack = FontStack::new();
    stack
        .add_font(FontData::new("DejaVuSans.ttf", DEJAVU).with_license("Bitstream Vera"))
        .add_font(FontData::new("DejaVuSans-Bold.ttf", DEJAVU_BOLD).with_license("Bitstream Vera"))
        .add_font(
            FontData::new("NotoSansDevanagari-Regular.ttf", DEVANAGARI).with_license("OFL-1.1"),
        );
    stack.with_default_family("DejaVu Sans");
    stack.build("en-US").unwrap()
}

#[test]
fn loads_ttf_and_otf_and_uses_fallback_for_devanagari() {
    let mut engine = engine();
    let layout = engine
        .layout(
            "Hello नमस्ते مرحبا Ελληνικά",
            &TextStyle::new(20.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert!(layout.width() > 0.0);
    assert!(!layout.glyphs().is_empty());
    let fonts: std::collections::BTreeSet<_> =
        layout.glyphs().iter().map(|glyph| glyph.font).collect();
    assert!(fonts.len() >= 2, "fallback face should be used: {fonts:?}");
    assert!(layout.glyphs().iter().any(|glyph| glyph.rtl));

    let mut otf = FontStack::new();
    otf.add_font(FontData::new("NimbusSans-Regular.otf", NIMBUS));
    let mut otf = otf.build("en-US").unwrap();
    let layout = otf
        .layout(
            "OpenType",
            &TextStyle::new(18.0).with_family("Nimbus Sans"),
            None,
        )
        .unwrap();
    assert!(!layout.glyphs().is_empty());
}

#[test]
fn weight_and_family_select_the_bold_face() {
    let mut engine = engine();
    let regular = engine
        .layout(
            "Weight",
            &TextStyle::new(18.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    let bold = engine
        .layout(
            "Weight",
            &TextStyle::new(18.0)
                .with_family("DejaVu Sans")
                .with_weight(700),
            None,
        )
        .unwrap();
    assert!(
        regular
            .glyphs()
            .iter()
            .all(|glyph| glyph.font_weight == 400)
    );
    assert!(bold.glyphs().iter().all(|glyph| glyph.font_weight == 700));
    assert_ne!(regular.glyphs()[0].font, bold.glyphs()[0].font);
    assert!(bold.width() > regular.width());
}

#[test]
fn wrapping_alignment_and_multiline_metrics_are_consistent() {
    let mut engine = engine();
    let style = TextStyle::new(16.0)
        .with_family("DejaVu Sans")
        .with_wrap(TextWrap::Word)
        .with_align(TextAlign::Center);
    let layout = engine
        .layout(
            "The quick brown fox jumps over the lazy dog\nSecond paragraph",
            &style,
            Some(160.0),
        )
        .unwrap();
    assert!(layout.lines().len() >= 3);
    assert!(layout.lines().iter().all(|line| line.width <= 160.5));
    assert!(layout.height() >= style.line_height * layout.lines().len() as f32);
    assert!(layout.glyphs().iter().any(|glyph| glyph.line_top > 0.0));
    assert!(
        layout
            .lines()
            .iter()
            .filter(|line| line.width < 160.0)
            .any(|line| line.char_range.start > 0 && line.width > 0.0)
    );
}

#[test]
fn caret_hit_selection_and_graphemes_use_the_same_layout() {
    let mut engine = engine();
    let text = "abc مرحبا def";
    let layout = engine
        .layout(text, &TextStyle::new(18.0).with_family("DejaVu Sans"), None)
        .unwrap();
    let start = layout.caret(0);
    let end = layout.caret(layout.char_count());
    assert_eq!(start.x, 0.0);
    assert!(end.x > start.x);
    assert_eq!(layout.hit(start.x, start.top + 2.0), 0);
    let middle = layout.char_count() / 2;
    let caret = layout.caret(middle);
    let hit = layout.hit(caret.x + 0.1, caret.top + 2.0);
    assert!(
        hit.abs_diff(middle) <= 1,
        "caret {middle} hit {hit} at {}",
        caret.x
    );
    let rects = layout.selection_rects(0, layout.char_count());
    assert!(!rects.is_empty());
    assert!(
        rects
            .iter()
            .all(|rect| rect.width > 0.0 && rect.height > 0.0)
    );

    let composed = engine
        .layout(
            "a\u{0301}b",
            &TextStyle::new(18.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert_eq!(composed.char_count(), 3);
    assert_eq!(composed.next_boundary(0), 2);
    assert_eq!(composed.previous_boundary(2), 0);
}

#[test]
fn raster_and_atlas_reuse_unchanged_glyphs() {
    let mut engine = engine();
    let layout = engine
        .layout(
            "Cache me",
            &TextStyle::new(20.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    let mut cache = GlyphCache::new(AtlasConfig {
        size: 256,
        padding: 1,
        max_pages: 2,
    })
    .unwrap();
    let first = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
    assert!(!first.quads.is_empty());
    let version = cache.atlas().pages()[0].version;
    let rasterized = first.stats.rasterized;
    assert!(rasterized > 0);
    assert!(
        cache
            .atlas()
            .page_rgba(0)
            .unwrap()
            .iter()
            .any(|byte| *byte != 0)
    );

    let second = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
    assert_eq!(second.quads, first.quads);
    assert_eq!(cache.atlas().pages()[0].version, version);
    assert_eq!(second.stats.rasterized, rasterized);
    assert!(second.stats.cache_hits > first.stats.cache_hits);
}

#[test]
fn glyph_atlas_page_growth_preserves_previous_pixels_and_versions() {
    use quasar_text::{GlyphAtlas, GlyphRasterizer, TextError};

    let mut engine = engine();
    let layout = engine.layout("A", &TextStyle::new(20.0), None).unwrap();
    let template = GlyphRasterizer::new()
        .rasterize(&mut engine, &layout.glyphs()[0])
        .unwrap();
    let glyph = |id: u16, color: bool, alpha: u8| {
        let mut bitmap = template.clone();
        bitmap.key.glyph_id = id;
        bitmap.width = 40;
        bitmap.height = 30;
        bitmap.color = color;
        bitmap.data = if color {
            [10, 20, 30, alpha].repeat(40 * 30)
        } else {
            vec![alpha; 40 * 30]
        };
        bitmap
    };
    let pixel = |atlas: &GlyphAtlas, entry: quasar_text::AtlasEntry, dx: u32, dy: u32| {
        let page = &atlas.pages()[entry.page as usize];
        let offset = (((entry.y + dy) * page.width + entry.x + dx) * 4) as usize;
        <[u8; 4]>::try_from(&page.rgba[offset..offset + 4]).unwrap()
    };
    let mut atlas = GlyphAtlas::new(AtlasConfig {
        size: 64,
        padding: 1,
        max_pages: 2,
    })
    .unwrap();

    let first = atlas.insert(glyph(1, false, 80)).unwrap();
    let second = atlas.insert(glyph(2, true, 120)).unwrap();
    assert_eq!((first.page, second.page), (0, 0));
    assert_eq!(pixel(&atlas, first, 39, 29), [255, 255, 255, 80]);
    assert_eq!(pixel(&atlas, second, 39, 29), [10, 20, 30, 120]);
    let first_page = atlas.pages()[0].rgba.clone();
    let first_version = atlas.pages()[0].version;

    let third = atlas.insert(glyph(3, false, 160)).unwrap();
    let fourth = atlas.insert(glyph(4, true, 200)).unwrap();
    assert_eq!((third.page, fourth.page), (1, 1));
    assert_eq!(atlas.pages()[0].rgba, first_page);
    assert_eq!(atlas.pages()[0].version, first_version);
    assert_eq!(pixel(&atlas, third, 39, 29), [255, 255, 255, 160]);
    assert_eq!(pixel(&atlas, fourth, 39, 29), [10, 20, 30, 200]);
    let second_page = atlas.pages()[1].rgba.clone();
    let second_version = atlas.pages()[1].version;
    assert!(second_version > first_version);

    assert_eq!(
        atlas.insert(glyph(5, false, 220)),
        Err(TextError::AtlasFull)
    );
    assert!(atlas.is_full());
    assert_eq!(atlas.insert(glyph(1, false, 80)).unwrap(), first);
    assert_eq!(atlas.pages()[0].rgba, first_page);
    assert_eq!(atlas.pages()[1].rgba, second_page);
    assert_eq!(atlas.pages()[0].version, first_version);
    assert_eq!(atlas.pages()[1].version, second_version);
    assert_eq!(atlas.entries(), 4);

    atlas.clear();
    assert!(!atlas.is_full());
    assert_eq!(atlas.insert(glyph(1, false, 80)).unwrap(), first);
    assert!(atlas.pages()[0].version > second_version);
}

#[test]
fn a_broken_glyph_is_refused_and_changes_nothing() {
    use quasar_text::{GlyphAtlas, GlyphRasterizer, RasterGlyph, TextError};

    let mut engine = engine();
    let layout = engine.layout("A", &TextStyle::new(20.0), None).unwrap();
    let real = GlyphRasterizer::new()
        .rasterize(&mut engine, &layout.glyphs()[0])
        .unwrap();
    let glyph = |id: u16, (width, height): (u32, u32), color: bool, bytes: usize| {
        let mut glyph = RasterGlyph {
            width,
            height,
            color,
            data: vec![200; bytes],
            ..real.clone()
        };
        glyph.key.glyph_id = id;
        glyph
    };
    let config = AtlasConfig {
        size: 64,
        padding: 1,
        max_pages: 1,
    };
    let mut atlas = GlyphAtlas::new(config).unwrap();
    let broken = [
        glyph(1, (real.width, real.height), false, real.width as usize + 1),
        glyph(2, (4, 4), false, 17),
        glyph(3, (4, 4), true, 16),
        glyph(4, (4, 4), true, 63),
        glyph(5, (u32::MAX, 1), false, 0),
        glyph(6, (u32::MAX, u32::MAX), true, 0),
    ];
    let refuse = |atlas: &mut GlyphAtlas| {
        for glyph in &broken {
            let error = atlas.insert(glyph.clone()).unwrap_err();
            assert!(matches!(error, TextError::InvalidGlyph(_)), "{error}");
        }
        // Nothing is wrong with this one, it is only too wide.
        let wide = glyph(7, (u32::MAX, 0), false, 0);
        assert_eq!(atlas.insert(wide), Err(TextError::AtlasFull));
    };
    refuse(&mut atlas);
    assert_eq!((atlas.pages().len(), atlas.entries()), (0, 0));

    let entry = atlas.insert(real.clone()).unwrap();
    let (pixels, version) = (atlas.pages()[0].rgba.clone(), atlas.pages()[0].version);
    refuse(&mut atlas);
    assert_eq!(atlas.pages()[0].rgba, pixels);
    assert_eq!(atlas.pages()[0].version, version);
    assert_eq!((atlas.entries(), atlas.rasterized()), (1, 1));
    assert!(!atlas.is_full());
    // The key alone finds what is there.
    let mut again = real.clone();
    again.data.clear();
    assert_eq!(atlas.insert(again).unwrap(), entry);
    let empty = atlas.insert(glyph(8, (0, 5), false, 0)).unwrap();
    assert_eq!((empty.width, empty.height), (0, 5));
    // The refused ones took no room.
    let mut fresh = GlyphAtlas::new(config).unwrap();
    fresh.insert(real.clone()).unwrap();
    fresh.insert(glyph(8, (0, 5), false, 0)).unwrap();
    let next = glyph(1, (9, 9), true, 9 * 9 * 4);
    assert_eq!(atlas.insert(next.clone()), fresh.insert(next));

    // Validation is still an input error when the atlas has no room.
    // Any rejected input must leave its occupied page and counters unchanged.
    let mut full = GlyphAtlas::new(config).unwrap();
    let fills_page = glyph(9, (62, 62), true, 62 * 62 * 4);
    let filled = full.insert(fills_page.clone()).unwrap();
    let waiting = glyph(10, (1, 1), false, 1);
    assert_eq!(full.insert(waiting.clone()), Err(TextError::AtlasFull));
    assert!(full.is_full());
    let full_pixels = full.pages()[0].rgba.clone();
    let full_version = full.pages()[0].version;
    let full_bytes = full.bytes();
    let full_hits = full.cache_hits();
    refuse(&mut full);
    let mut bad_waiting = waiting.clone();
    bad_waiting.data.clear();
    assert!(matches!(
        full.insert(bad_waiting),
        Err(TextError::InvalidGlyph(_))
    ));
    assert!(full.is_full());
    assert_eq!(full.pages().len(), 1);
    assert_eq!(full.pages()[0].rgba, full_pixels);
    assert_eq!(full.pages()[0].version, full_version);
    assert_eq!(
        (
            full.entries(),
            full.rasterized(),
            full.bytes(),
            full.cache_hits()
        ),
        (1, 1, full_bytes, full_hits)
    );
    assert_eq!(full.insert(fills_page).unwrap(), filled);

    // The formerly blocked valid input can be used after a normal clear.
    full.clear();
    assert!(!full.is_full());
    let mut fresh = GlyphAtlas::new(config).unwrap();
    assert_eq!(full.insert(waiting.clone()), fresh.insert(waiting));
    assert_eq!(full.pages()[0].rgba, fresh.pages()[0].rgba);
    assert!(full.pages()[0].version > full_version);
}

#[test]
fn dpi_scale_changes_raster_size_and_layout() {
    let mut engine = engine();
    let small = engine
        .layout(
            "Scale",
            &TextStyle::new(16.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    let large = engine
        .layout(
            "Scale",
            &TextStyle::new(32.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert!(large.width() > small.width() * 1.8);
    assert!(large.height() > small.height() * 1.8);
    let mut cache = GlyphCache::new(AtlasConfig::default()).unwrap();
    let small_frame = cache.frame(&mut engine, &small, [0.0; 2], [255; 4]);
    let large_frame = cache.frame(&mut engine, &large, [0.0; 2], [255; 4]);
    let small_height = small_frame
        .quads
        .iter()
        .map(|quad| quad.destination[3])
        .fold(0.0f32, f32::max);
    let large_height = large_frame
        .quads
        .iter()
        .map(|quad| quad.destination[3])
        .fold(0.0f32, f32::max);
    assert!(large_height > small_height);
}

#[test]
fn empty_and_invalid_layouts_are_explicit() {
    let mut engine = engine();
    let empty = engine
        .layout("", &TextStyle::new(16.0).with_family("DejaVu Sans"), None)
        .unwrap();
    assert_eq!(empty.width(), 0.0);
    assert_eq!(empty.char_count(), 0);
    assert_eq!(empty.caret(0).x, 0.0);
    assert!(
        engine
            .layout("x", &TextStyle::new(0.0).with_family("DejaVu Sans"), None)
            .is_err()
    );
    assert!(
        engine
            .layout(
                "x",
                &TextStyle::new(16.0).with_family("DejaVu Sans"),
                Some(f32::NAN)
            )
            .is_err()
    );
}

#[test]
fn alignment_reflow_and_missing_glyphs_are_bounded() {
    let mut engine = engine();
    let centered = engine
        .layout(
            "short\nlonger line",
            &TextStyle::new(16.0)
                .with_family("DejaVu Sans")
                .with_align(TextAlign::Center),
            Some(240.0),
        )
        .unwrap();
    let first = centered
        .glyphs()
        .iter()
        .find(|glyph| glyph.line_top == 0.0)
        .unwrap();
    assert!(first.x > 0.0, "centered line should not start at x=0");

    let wide = engine
        .layout(
            "one two three four five six",
            &TextStyle::new(16.0)
                .with_family("DejaVu Sans")
                .with_wrap(TextWrap::Word),
            Some(320.0),
        )
        .unwrap();
    let narrow = engine
        .layout(
            "one two three four five six",
            &TextStyle::new(16.0)
                .with_family("DejaVu Sans")
                .with_wrap(TextWrap::Word),
            Some(90.0),
        )
        .unwrap();
    assert!(narrow.lines().len() > wide.lines().len());
    assert!(narrow.height() > wide.height());

    let missing = engine
        .layout(
            "A\u{10FFFF}B",
            &TextStyle::new(16.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert!(missing.width().is_finite());
    assert!(missing.height().is_finite());
    assert!(!missing.glyphs().is_empty());
}

#[test]
fn right_to_left_caret_and_selection_follow_visual_order() {
    let mut engine = engine();
    let layout = engine
        .layout(
            "مرحبا",
            &TextStyle::new(20.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert!(layout.glyphs().iter().all(|glyph| glyph.rtl));
    let start = layout.caret(0);
    let end = layout.caret(layout.char_count());
    assert!(
        start.x > end.x,
        "RTL caret start {} should be right of end {}",
        start.x,
        end.x
    );
    assert_eq!(layout.hit(start.x - 1.0, start.top + 2.0), 0);
    let rects = layout.selection_rects(0, layout.char_count());
    assert!(!rects.is_empty());
    assert!(rects.iter().all(|rect| rect.width > 0.0));
}

#[test]
fn advanced_shaping_forms_ligature_clusters_and_kerning() {
    let mut engine = engine();
    let layout = engine
        .layout(
            "office AVA",
            &TextStyle::new(24.0).with_family("DejaVu Sans"),
            None,
        )
        .unwrap();
    assert!(
        layout
            .glyphs()
            .iter()
            .any(|glyph| glyph.char_range.end - glyph.char_range.start > 1),
        "expected a multi-character shaped cluster/ligature"
    );
    let av = engine
        .layout("AV", &TextStyle::new(24.0).with_family("DejaVu Sans"), None)
        .unwrap();
    let a = engine
        .layout("A", &TextStyle::new(24.0).with_family("DejaVu Sans"), None)
        .unwrap();
    let v = engine
        .layout("V", &TextStyle::new(24.0).with_family("DejaVu Sans"), None)
        .unwrap();
    assert!(
        av.width() < a.width() + v.width(),
        "kerning should reduce the AV advance"
    );
}

/// Found by the test below: these end a paragraph for bidi, but not a line.
#[test]
fn separators_between_directions_are_spaces() {
    let mut engine = engine();
    let style = TextStyle::new(16.0).with_family("DejaVu Sans");
    for separator in ["\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2029}"] {
        let text = format!("مرحبا{separator}hello\nnext");
        let layout = engine.layout(&text, &style, None).unwrap();
        assert_eq!(layout.lines().len(), 2, "{separator:?}");
        assert_eq!(layout.char_count(), text.chars().count());
        // Glyphs still say where they are in the text.
        let bytes = layout.glyphs().iter().map(|g| g.byte_range.end).max();
        assert_eq!(bytes, Some(text.len()));
    }
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn arbitrary_unicode_layouts_stay_finite_and_bounded(
        text in ".{0,160}",
        width in 40.0f32..600.0,
        size in 8.0f32..48.0,
    ) {
        let mut engine = engine();
        let style = TextStyle::new(size)
            .with_family("DejaVu Sans")
            .with_wrap(TextWrap::WordOrGlyph);
        let layout = engine.layout(&text, &style, Some(width)).unwrap();
        prop_assert!(layout.width().is_finite() && layout.width() >= 0.0);
        prop_assert!(layout.height().is_finite() && layout.height() > 0.0);
        for glyph in layout.glyphs() {
            prop_assert!(glyph.x.is_finite() && glyph.baseline.is_finite());
            prop_assert!(glyph.width.is_finite() && glyph.width >= 0.0);
        }
        let caret = layout.caret(layout.char_count());
        prop_assert!(caret.x.is_finite() && caret.top.is_finite());
    }
}

#[test]
fn a_density_draws_finer_glyphs_in_the_same_place() {
    let mut engine = engine();
    let style = TextStyle::new(16.0).with_family("DejaVu Sans");
    let layout = engine.layout("Sharp", &style, None).unwrap();
    let mut cache = GlyphCache::new(AtlasConfig::default()).unwrap();
    let plain = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
    cache.set_density(2.0);
    let fine = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
    assert_eq!(plain.quads.len(), fine.quads.len());
    for (a, b) in plain.quads.iter().zip(&fine.quads) {
        // The edges of a picture are the next whole pixels of its density.
        let edges = |[x, y, w, h]: [f32; 4]| [x, y, x + w, y + h];
        for (a, b) in edges(a.destination).iter().zip(edges(b.destination)) {
            assert!((a - b).abs() <= 1.0, "{a} and {b}");
        }
        // Two atlas pixels for each unit.
        assert_eq!(b.source[2], b.destination[2] * 2.0);
        assert_eq!(b.source[3], b.destination[3] * 2.0);
    }
    // What is no density is ignored.
    cache.set_density(0.0);
    assert_eq!(cache.density(), 2.0);
}

#[test]
fn glyphs_are_drawn_on_whole_pixels() {
    let mut engine = engine();
    let style = TextStyle::new(13.0).with_family("DejaVu Sans");
    let layout = engine
        .layout("Illinois will fill\nminimum hills", &style, None)
        .unwrap();
    let mut cache = GlyphCache::new(AtlasConfig::default()).unwrap();
    for density in [1.0, 1.5] {
        cache.set_density(density);
        let own: Vec<_> = (layout.glyphs().iter())
            .filter_map(|glyph| cache.quad(&mut engine, glyph, [255; 4]))
            .collect();
        let frame = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
        assert_eq!(frame.quads, own);
        // Text anywhere uses the pictures that are there already.
        let made = frame.stats.rasterized;
        let moved = cache.frame(&mut engine, &layout, [7.3, 4.8], [255; 4]);
        assert_eq!(moved.stats.rasterized, made);
        for quad in moved.quads {
            for at in quad.destination.map(|v| v * density) {
                assert!((at - at.round()).abs() < 0.001, "{at} at {density}");
            }
        }
    }
}

#[test]
fn ranges_carets_and_selections_count_from_the_start_of_the_text() {
    let mut engine = engine();
    let style = TextStyle::new(16.0).with_family("DejaVu Sans");
    for newline in ["\n", "\r\n", "\r", "\n\r"] {
        let text = format!("abc{newline}{newline}é{newline}abcdef{newline}");
        let layout = engine.layout(&text, &style, None).unwrap();
        let glyph_text = |g: &quasar_text::Glyph| text[g.byte_range.clone()].to_owned();
        let read: String = layout.glyphs().iter().map(glyph_text).collect();
        assert_eq!(read, "abcéabcdef", "{newline:?}");
        let starts: Vec<_> = (layout.lines().iter())
            .map(|line| line.char_range.start)
            .collect();
        let step = newline.len();
        let expected = [0, 3 + step, 3 + step * 2, 4 + step * 3, 10 + step * 4];
        assert_eq!(starts, expected);
        for (line, start) in starts.iter().enumerate() {
            let caret = layout.caret(*start);
            assert_eq!((caret.x, caret.line), (0.0, line), "{newline:?}");
            assert_eq!(caret.top, layout.lines()[line].top);
            assert_eq!(layout.hit(-1.0, caret.top + 1.0), *start);
        }
        let first = layout.selection_rects(0, 3);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].y, 0.0);
        let last = layout.selection_rects(starts[3] + 1, starts[3] + 5);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].y, layout.lines()[3].top);
        assert!(last[0].x > 0.0);
    }
}

#[test]
fn the_line_of_a_caret_counts_wrapped_lines() {
    let mut engine = engine();
    let style = TextStyle::new(16.0)
        .with_family("DejaVu Sans")
        .with_wrap(TextWrap::Word);
    let layout = engine
        .layout("one two three four", &style, Some(60.0))
        .unwrap();
    assert!(layout.lines().len() >= 3);
    let caret = layout.caret(layout.char_count());
    assert_eq!(caret.line, layout.lines().len() - 1);
    assert_eq!(caret.top, layout.lines()[caret.line].top);
}

#[test]
fn cached_layouts_are_told_apart_and_bounded() {
    let mut engine = engine();
    engine.set_layout_cache_capacity(16);
    let style = TextStyle::new(16.0).with_family("DejaVu Sans");
    let bold = style.clone().with_weight(700);
    let plain = engine.layout("a b", &style, None).unwrap();
    engine.layout("a b", &bold, None).unwrap();
    engine.layout("a b", &style, Some(50.0)).unwrap();
    engine.layout("a c", &style, None).unwrap();
    assert_eq!(engine.layout_stats().cache_hits, 0);
    let again = engine.layout("a b", &style, None).unwrap();
    assert!(std::sync::Arc::ptr_eq(&plain, &again));
    for i in 0..40 {
        engine.layout(&i.to_string(), &style, None).unwrap();
        assert!(engine.layout_stats().cache_entries <= 16);
    }
    let anew = engine.layout("a b", &style, None).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&plain, &anew));
}
