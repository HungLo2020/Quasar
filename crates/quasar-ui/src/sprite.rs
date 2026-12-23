//! Sprite-based widget backgrounds: nine-slice or tiled atlas sprites, one
//! per widget state.
//!
//! Insets and source rectangles are in the texture's units (normally
//! pixels). Borders are drawn at `insets * Ui::scale()`, so a 3-pixel border
//! in the atlas is 9 physical pixels at UI scale 3, as pixel-art GUIs expect.
use crate::{Color, Edges, Rect};

/// How a nine-slice fills its edges and centre.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SliceMode {
    /// Edges and centre stretch to fit.
    #[default]
    Stretch,
    /// Edges and centre repeat at their source size; the last tile is cut.
    /// Each repeat is a sprite: a centre of a few texels in a large panel
    /// makes thousands.
    Tile,
}

/// One atlas sprite drawn as a nine-slice.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SpriteSlice {
    /// The game's texture id, as for [`crate::Widget::Image`].
    pub image: u64,
    /// The sprite's rectangle in the texture. `None`: all of it, whatever
    /// its size, as one plain sprite without borders ([`Self::whole`]).
    pub source: Option<Rect>,
    /// Border widths in texture units. Zero insets draw one plain sprite.
    pub insets: Edges,
    pub mode: SliceMode,
    /// Multiplied with the texture colour.
    pub tint: Color,
}

impl SpriteSlice {
    /// A stretched nine-slice with a white tint.
    pub const fn new(image: u64, source: Rect, insets: Edges) -> Self {
        Self {
            image,
            source: Some(source),
            insets,
            mode: SliceMode::Stretch,
            tint: Color::WHITE,
        }
    }
    /// The whole texture stretched over the widget, for a texture whose size
    /// only the renderer knows.
    pub const fn whole(image: u64) -> Self {
        Self {
            image,
            source: None,
            insets: Edges::ZERO,
            mode: SliceMode::Stretch,
            tint: Color::WHITE,
        }
    }
    pub const fn tiled(mut self) -> Self {
        self.mode = SliceMode::Tile;
        self
    }
    pub const fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }
}

/// Sprites for each widget state. A missing state uses `normal`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SpriteStyle {
    pub normal: Option<SpriteSlice>,
    pub hovered: Option<SpriteSlice>,
    pub pressed: Option<SpriteSlice>,
    pub disabled: Option<SpriteSlice>,
    pub focused: Option<SpriteSlice>,
}

impl SpriteStyle {
    /// One sprite for every state.
    pub const fn uniform(slice: SpriteSlice) -> Self {
        Self {
            normal: Some(slice),
            hovered: None,
            pressed: None,
            disabled: None,
            focused: None,
        }
    }
    pub const fn with_hovered(mut self, slice: SpriteSlice) -> Self {
        self.hovered = Some(slice);
        self
    }
    pub const fn with_pressed(mut self, slice: SpriteSlice) -> Self {
        self.pressed = Some(slice);
        self
    }
    pub const fn with_disabled(mut self, slice: SpriteSlice) -> Self {
        self.disabled = Some(slice);
        self
    }
    pub const fn with_focused(mut self, slice: SpriteSlice) -> Self {
        self.focused = Some(slice);
        self
    }
    pub const fn is_empty(&self) -> bool {
        self.normal.is_none()
            && self.hovered.is_none()
            && self.pressed.is_none()
            && self.disabled.is_none()
            && self.focused.is_none()
    }

    /// The sprite for a state. Priority: disabled, pressed, hovered,
    /// focused, then normal; each falls back to `normal`.
    pub fn for_state(
        &self,
        enabled: bool,
        pressed: bool,
        hovered: bool,
        focused: bool,
    ) -> Option<SpriteSlice> {
        let pick = if !enabled {
            self.disabled
        } else if pressed {
            self.pressed.or(self.hovered)
        } else if hovered {
            self.hovered
        } else if focused {
            self.focused.or(self.hovered)
        } else {
            None
        };
        pick.or(self.normal)
    }
}

/// Theme-wide sprite backgrounds. Empty styles keep the flat colours.
/// A per-node style from [`crate::Ui::set_sprites`] replaces the theme's for
/// that node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ThemeSprites {
    pub panel: SpriteStyle,
    pub button: SpriteStyle,
    /// Text fields.
    pub text_input: SpriteStyle,
    /// Selects and binding buttons; empty uses `button`.
    pub select: SpriteStyle,
    pub slider_track: SpriteStyle,
    pub slider_handle: SpriteStyle,
    /// Handle size in logical units; zero uses the track height.
    pub slider_handle_size: crate::Vec2,
    /// Checkbox box, unchecked and checked.
    pub checkbox: SpriteStyle,
    pub checkbox_checked: SpriteStyle,
    pub progress_track: SpriteStyle,
    pub progress_fill: SpriteStyle,
    pub list: SpriteStyle,
    pub tooltip: SpriteStyle,
}

/// One piece of a nine-slice: where it goes and which texture area it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlicePiece {
    pub destination: Rect,
    pub source: Rect,
}

/// Cuts `slice` into the sprites that cover `destination`, with borders
/// drawn at `insets * scale`. Borders shrink proportionally when the
/// destination is smaller than both borders together. Tiled edges and centre
/// repeat at their source size times `scale`, cutting the last tile (with a
/// matching cut of its source). Gives nothing for a slice without a
/// `source`: draw that as one sprite of the whole texture.
pub fn nine_slice(destination: Rect, slice: &SpriteSlice, scale: f32) -> Vec<SlicePiece> {
    let mut pieces = Vec::with_capacity(9);
    let Some(src) = slice.source else {
        return pieces;
    };
    if !destination.valid() || destination.width <= 0.0 || destination.height <= 0.0 {
        return pieces;
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let insets = slice.insets;
    // Source column/row boundaries.
    let sx = [
        src.x,
        src.x + insets.left,
        src.right() - insets.right,
        src.right(),
    ];
    let sy = [
        src.y,
        src.y + insets.top,
        src.bottom() - insets.bottom,
        src.bottom(),
    ];
    let fit = |start: f32, end: f32, total: f32| {
        let (a, b) = (start * scale, end * scale);
        if a + b > total && a + b > 0.0 {
            let k = total / (a + b);
            (a * k, b * k)
        } else {
            (a, b)
        }
    };
    let (left, right) = fit(insets.left, insets.right, destination.width);
    let (top, bottom) = fit(insets.top, insets.bottom, destination.height);
    let dx = [
        destination.x,
        destination.x + left,
        destination.right() - right,
        destination.right(),
    ];
    let dy = [
        destination.y,
        destination.y + top,
        destination.bottom() - bottom,
        destination.bottom(),
    ];
    for row in 0..3 {
        for column in 0..3 {
            let d = Rect::new(
                dx[column],
                dy[row],
                dx[column + 1] - dx[column],
                dy[row + 1] - dy[row],
            );
            let s = Rect::new(
                sx[column],
                sy[row],
                sx[column + 1] - sx[column],
                sy[row + 1] - sy[row],
            );
            if d.width <= 0.0 || d.height <= 0.0 || s.width <= 0.0 || s.height <= 0.0 {
                continue;
            }
            // One texel looks the same stretched as repeated.
            let tile_x = slice.mode == SliceMode::Tile && column == 1 && s.width > 1.0;
            let tile_y = slice.mode == SliceMode::Tile && row == 1 && s.height > 1.0;
            tile(&mut pieces, d, s, scale, tile_x, tile_y);
        }
    }
    pieces
}

fn tile(pieces: &mut Vec<SlicePiece>, d: Rect, s: Rect, scale: f32, tile_x: bool, tile_y: bool) {
    let step_x = if tile_x { s.width * scale } else { d.width };
    let step_y = if tile_y { s.height * scale } else { d.height };
    let mut y = d.y;
    while y < d.bottom() - 1e-3 {
        let h = step_y.min(d.bottom() - y);
        let source_h = if tile_y { h / scale } else { s.height };
        let mut x = d.x;
        while x < d.right() - 1e-3 {
            let w = step_x.min(d.right() - x);
            let source_w = if tile_x { w / scale } else { s.width };
            pieces.push(SlicePiece {
                destination: Rect::new(x, y, w, h),
                source: Rect::new(s.x, s.y, source_w, source_h),
            });
            x += step_x;
        }
        y += step_y;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button() -> SpriteSlice {
        // A 20x10 sprite at (100, 50) with 2-texel borders.
        SpriteSlice::new(9, Rect::new(100.0, 50.0, 20.0, 10.0), Edges::all(2.0))
    }

    #[test]
    fn stretch_mode_makes_nine_pieces_with_scaled_borders() {
        let pieces = nine_slice(Rect::new(0.0, 0.0, 120.0, 60.0), &button(), 3.0);
        assert_eq!(pieces.len(), 9);
        // Corners keep their source size times the scale.
        assert_eq!(pieces[0].destination, Rect::new(0.0, 0.0, 6.0, 6.0));
        assert_eq!(pieces[0].source, Rect::new(100.0, 50.0, 2.0, 2.0));
        assert_eq!(pieces[8].destination, Rect::new(114.0, 54.0, 6.0, 6.0));
        assert_eq!(pieces[8].source, Rect::new(118.0, 58.0, 2.0, 2.0));
        // The centre stretches.
        assert_eq!(pieces[4].destination, Rect::new(6.0, 6.0, 108.0, 48.0));
        assert_eq!(pieces[4].source, Rect::new(102.0, 52.0, 16.0, 6.0));
        let area: f32 = pieces
            .iter()
            .map(|p| p.destination.width * p.destination.height)
            .sum();
        assert_eq!(area, 120.0 * 60.0);
    }

    #[test]
    fn tile_mode_repeats_edges_and_centre_and_cuts_the_last_tile() {
        let pieces = nine_slice(Rect::new(0.0, 0.0, 40.0, 10.0), &button().tiled(), 1.0);
        // Middle column: 36 units of 16-unit tiles = 16 + 16 + 4.
        let top: Vec<&SlicePiece> = pieces
            .iter()
            .filter(|p| p.destination.y == 0.0 && p.destination.x >= 2.0 && p.destination.x < 38.0)
            .collect();
        assert_eq!(top.len(), 3);
        assert_eq!(top[2].destination, Rect::new(34.0, 0.0, 4.0, 2.0));
        assert_eq!(top[2].source, Rect::new(102.0, 50.0, 4.0, 2.0));
        let area: f32 = pieces
            .iter()
            .map(|p| p.destination.width * p.destination.height)
            .sum();
        assert!((area - 400.0).abs() < 1e-3);
        assert!(
            pieces
                .iter()
                .all(|p| p.source.width <= 16.0 && p.source.height <= 6.0 + 1e-3)
        );
    }

    #[test]
    fn a_centre_of_one_texel_is_stretched_not_repeated() {
        let frame = SpriteSlice::new(1, Rect::new(0.0, 0.0, 5.0, 9.0), Edges::all(2.0));
        let pieces = nine_slice(Rect::new(0.0, 0.0, 800.0, 604.0), &frame.tiled(), 1.0);
        // The middle is one texel wide and five high.
        let row = |y: f32| pieces.iter().filter(move |p| p.destination.y == y);
        assert_eq!(row(0.0).count(), 3);
        assert_eq!(pieces.len(), 3 * (600 / 5 + 2));
        let area = |r: Rect| r.width * r.height;
        let covered: f32 = pieces.iter().map(|p| area(p.destination)).sum();
        assert_eq!(covered, 800.0 * 604.0);
    }

    #[test]
    fn small_destinations_shrink_borders_and_plain_sprites_have_one_piece() {
        let pieces = nine_slice(Rect::new(0.0, 0.0, 2.0, 2.0), &button(), 1.0);
        assert_eq!(pieces.len(), 4, "only the corners remain");
        assert_eq!(pieces[0].destination, Rect::new(0.0, 0.0, 1.0, 1.0));
        let plain = SpriteSlice::new(1, Rect::new(0.0, 0.0, 8.0, 8.0), Edges::ZERO);
        let pieces = nine_slice(Rect::new(5.0, 5.0, 30.0, 20.0), &plain, 2.0);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].destination, Rect::new(5.0, 5.0, 30.0, 20.0));
        assert!(nine_slice(Rect::new(0.0, 0.0, 0.0, 5.0), &plain, 1.0).is_empty());
    }

    #[test]
    fn state_sprites_fall_back_to_normal() {
        let a = SpriteSlice::new(1, Rect::new(0.0, 0.0, 1.0, 1.0), Edges::ZERO);
        let b = SpriteSlice::new(2, Rect::new(0.0, 0.0, 1.0, 1.0), Edges::ZERO);
        let c = SpriteSlice::new(3, Rect::new(0.0, 0.0, 1.0, 1.0), Edges::ZERO);
        let style = SpriteStyle::uniform(a).with_hovered(b).with_disabled(c);
        assert_eq!(style.for_state(true, false, false, false), Some(a));
        assert_eq!(style.for_state(true, false, true, false), Some(b));
        assert_eq!(
            style.for_state(true, true, false, false),
            Some(b),
            "pressed uses hovered"
        );
        assert_eq!(
            style.for_state(true, false, false, true),
            Some(b),
            "focused uses hovered"
        );
        assert_eq!(style.for_state(false, true, true, true), Some(c));
        assert_eq!(
            SpriteStyle::default().for_state(true, false, false, false),
            None
        );
    }
}
