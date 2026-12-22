/// Straight RGBA color. Alpha is used by the optional 2D adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Self = Self::rgba(255, 255, 255, 255);
    pub const BLACK: Self = Self::rgba(0, 0, 0, 255);
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let blend = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) as u8;
        Self::rgba(
            blend(self.r, other.r),
            blend(self.g, other.g),
            blend(self.b, other.b),
            blend(self.a, other.a),
        )
    }
    pub fn with_alpha(self, alpha: u8) -> Self {
        Self { a: alpha, ..self }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TextStyle {
    Body,
    Heading,
    Small,
    Dim,
}

/// How selected text looks in text fields ([`Theme::text_selection`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SelectionStyle {
    /// `None`: [`Theme::selection`], a little transparent.
    pub color: Option<Color>,
    pub blend: crate::Blend,
    /// Over the text instead of under it.
    pub over_text: bool,
}

impl SelectionStyle {
    /// Inverts the text and what is under it, so that both can be told apart
    /// on any background.
    pub const INVERTED: Self = Self {
        color: Some(Color::WHITE),
        blend: crate::Blend::Invert,
        over_text: true,
    };
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Theme {
    pub name: String,
    pub background: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub text: Color,
    pub dim_text: Color,
    pub accent: Color,
    pub focus: Color,
    pub disabled: Color,
    pub button: Color,
    pub button_hover: Color,
    pub button_active: Color,
    pub selection: Color,
    pub track: Color,
    pub fill: Color,
    pub danger: Color,
    pub overlay: Color,
    pub font_size: f32,
    pub heading_size: f32,
    pub small_size: f32,
    pub row_height: f32,
    pub padding: f32,
    pub gap: f32,
    pub border_width: f32,
    pub focus_width: f32,
    pub transition_rate: f32,
    /// Draw the focus outline around unstyled modal panels. Styled panels
    /// (with a [`crate::NodeStyle`]) never get one; their style owns the look.
    pub modal_outline: bool,
    /// Inner padding, in logical units, between a control's focus outline
    /// and its contents (slider label and track).
    pub control_inset: f32,
    /// How wide the scroll bars of panels and lists are that hold more than
    /// fits, in logical units. 0, as in the built-in themes, for none.
    #[cfg_attr(feature = "serde", serde(default))]
    pub scroll_bar: f32,
    /// Sprite backgrounds per widget kind (nine-slice or tiled atlas
    /// sprites, one per state). Empty styles keep the flat colours above.
    #[cfg_attr(feature = "serde", serde(default))]
    pub sprites: crate::ThemeSprites,
    /// Selected text in text fields.
    #[cfg_attr(feature = "serde", serde(default))]
    pub text_selection: SelectionStyle,
    /// The caret's colour (`None`: [`focus`](Self::focus)).
    #[cfg_attr(feature = "serde", serde(default))]
    pub caret: Option<Color>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub caret_blend: crate::Blend,
}

impl Theme {
    pub fn retro() -> Self {
        Self {
            name: "retro".into(),
            background: Color::rgba(10, 14, 24, 235),
            panel: Color::rgba(24, 35, 52, 250),
            panel_alt: Color::rgba(34, 49, 72, 250),
            text: Color::rgb(232, 226, 190),
            dim_text: Color::rgb(154, 174, 196),
            accent: Color::rgb(244, 210, 120),
            focus: Color::rgb(255, 255, 255),
            disabled: Color::rgb(105, 116, 130),
            button: Color::rgb(40, 61, 88),
            button_hover: Color::rgb(57, 86, 122),
            button_active: Color::rgb(82, 122, 160),
            selection: Color::rgb(61, 91, 128),
            track: Color::rgb(12, 20, 31),
            fill: Color::rgb(110, 206, 174),
            danger: Color::rgb(220, 104, 92),
            overlay: Color::rgba(0, 0, 0, 170),
            font_size: 14.0,
            heading_size: 22.0,
            small_size: 10.0,
            row_height: 24.0,
            padding: 6.0,
            gap: 4.0,
            border_width: 1.0,
            focus_width: 2.0,
            transition_rate: 18.0,
            modal_outline: true,
            control_inset: 3.0,
            scroll_bar: 0.0,
            sprites: crate::ThemeSprites::default(),
            text_selection: SelectionStyle::default(),
            caret: None,
            caret_blend: crate::Blend::Alpha,
        }
    }

    pub fn modern() -> Self {
        Self {
            name: "modern".into(),
            background: Color::rgba(18, 21, 28, 230),
            panel: Color::rgba(36, 41, 51, 245),
            panel_alt: Color::rgba(46, 53, 66, 245),
            text: Color::rgb(240, 244, 250),
            dim_text: Color::rgb(174, 184, 198),
            accent: Color::rgb(86, 166, 255),
            focus: Color::rgb(255, 255, 255),
            disabled: Color::rgb(112, 120, 132),
            button: Color::rgb(48, 56, 70),
            button_hover: Color::rgb(61, 76, 98),
            button_active: Color::rgb(76, 112, 160),
            selection: Color::rgb(62, 91, 132),
            track: Color::rgb(24, 29, 38),
            fill: Color::rgb(86, 166, 255),
            danger: Color::rgb(236, 103, 112),
            overlay: Color::rgba(0, 0, 0, 150),
            font_size: 16.0,
            heading_size: 26.0,
            small_size: 11.0,
            row_height: 30.0,
            padding: 8.0,
            gap: 6.0,
            border_width: 1.0,
            focus_width: 2.0,
            transition_rate: 14.0,
            modal_outline: true,
            control_inset: 4.0,
            scroll_bar: 0.0,
            sprites: crate::ThemeSprites::default(),
            text_selection: SelectionStyle::default(),
            caret: None,
            caret_blend: crate::Blend::Alpha,
        }
    }

    /// The light counterpart of [`Theme::modern`].
    pub fn light() -> Self {
        Self {
            name: "light".into(),
            background: Color::rgb(243, 244, 247),
            panel: Color::rgb(252, 252, 253),
            panel_alt: Color::rgb(234, 236, 241),
            text: Color::rgb(27, 31, 38),
            dim_text: Color::rgb(88, 96, 110),
            accent: Color::rgb(20, 96, 190),
            focus: Color::rgb(20, 96, 190),
            disabled: Color::rgb(150, 156, 166),
            button: Color::rgb(222, 226, 233),
            button_hover: Color::rgb(208, 215, 226),
            button_active: Color::rgb(178, 200, 230),
            selection: Color::rgb(190, 214, 246),
            track: Color::rgb(255, 255, 255),
            fill: Color::rgb(20, 96, 190),
            danger: Color::rgb(186, 40, 52),
            overlay: Color::rgba(0, 0, 0, 90),
            ..Self::modern()
        }
    }

    /// A theme for a desktop program: dark or light as the desktop is, with
    /// its accent colour if it has one. `quasar-desktop`'s `Appearance` says
    /// both.
    pub fn for_desktop(dark: bool, accent: Option<Color>) -> Self {
        let theme = if dark { Self::modern() } else { Self::light() };
        // A window has nothing behind it to show through.
        let solid = Self {
            background: theme.background.with_alpha(255),
            panel: theme.panel.with_alpha(255),
            panel_alt: theme.panel_alt.with_alpha(255),
            focus: theme.accent,
            ..theme
        };
        match accent {
            Some(accent) => solid.with_accent(accent),
            None => solid,
        }
    }

    /// This theme with another accent colour. The accent is moved toward the
    /// text colour as far as it takes to read it on a panel (a contrast of
    /// 4.5), and selections stay pale enough for text.
    #[must_use]
    pub fn with_accent(mut self, accent: Color) -> Self {
        let mut readable = accent.with_alpha(255);
        for _ in 0..20 {
            let worst = Self::contrast_ratio(readable, self.panel)
                .min(Self::contrast_ratio(readable, self.panel_alt));
            if worst >= 4.5 {
                break;
            }
            readable = readable.lerp(self.text, 0.1);
        }
        let pale = |amount: f32, text: Color| {
            let mut color = self.panel.with_alpha(255).lerp(accent, amount);
            for _ in 0..20 {
                if Self::contrast_ratio(text, color) >= 4.5 {
                    break;
                }
                color = color.lerp(self.panel, 0.1);
            }
            color.with_alpha(255)
        };
        self.selection = pale(0.4, self.text);
        self.button_active = pale(0.5, self.text);
        self.accent = readable;
        self.fill = readable;
        self.focus = readable;
        self
    }

    /// The colour and blend of selected text.
    pub(crate) fn selection_look(&self) -> (Color, crate::Blend) {
        let look = &self.text_selection;
        let color = look.color.unwrap_or(self.selection.with_alpha(190));
        (color, look.blend)
    }

    /// The colour and blend of a caret.
    pub(crate) fn caret_look(&self) -> (Color, crate::Blend) {
        (self.caret.unwrap_or(self.focus), self.caret_blend)
    }

    pub fn color(&self, style: TextStyle) -> Color {
        match style {
            TextStyle::Body | TextStyle::Heading => self.text,
            TextStyle::Small => self.dim_text,
            TextStyle::Dim => self.dim_text.with_alpha(190),
        }
    }

    pub fn size(&self, style: TextStyle) -> f32 {
        match style {
            TextStyle::Body => self.font_size,
            TextStyle::Heading => self.heading_size,
            TextStyle::Small => self.small_size,
            TextStyle::Dim => self.small_size,
        }
    }

    /// WCAG 2.x relative-luminance contrast ratio. Alpha is ignored.
    pub fn contrast_ratio(foreground: Color, background: Color) -> f32 {
        fn channel(value: u8) -> f32 {
            let value = f32::from(value) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        let luminance = |color: Color| {
            0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
        };
        let first = luminance(foreground);
        let second = luminance(background);
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_accent_stays_readable_in_both_schemes() {
        let accents = [
            (255, 255, 0),
            (255, 255, 255),
            (0, 0, 0),
            (61, 174, 233),
            (0, 0, 255),
            (230, 97, 0),
        ];
        for dark in [false, true] {
            let plain = [None];
            let chosen = accents.map(|(r, g, b)| Some(Color::rgb(r, g, b)));
            for accent in plain.into_iter().chain(chosen) {
                let theme = Theme::for_desktop(dark, accent);
                let on = |text, back| {
                    let ratio = Theme::contrast_ratio(text, back);
                    assert!(
                        ratio >= 4.5,
                        "{accent:?} dark {dark}: {text:?} on {back:?} {ratio}"
                    );
                };
                for back in [theme.background, theme.panel, theme.panel_alt] {
                    on(theme.text, back);
                    on(theme.dim_text, back);
                }
                for back in [
                    theme.selection,
                    theme.button,
                    theme.button_hover,
                    theme.button_active,
                    theme.track,
                ] {
                    on(theme.text, back);
                }
                on(theme.accent, theme.panel);
                on(theme.accent, theme.panel_alt);
            }
        }
    }
}
