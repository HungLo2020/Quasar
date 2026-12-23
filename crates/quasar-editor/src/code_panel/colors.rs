//! The colors of the code area for each theme.
use quasar_syntax::Token;
use quasar_text_view::ViewColors;

/// Colours of the code area for an editor theme.
#[derive(Clone, Copy, Debug)]
pub struct CodeColors {
    pub background: [u8; 4],
    pub gutter: [u8; 4],
    pub line_number: [u8; 4],
    pub current_line: [u8; 4],
    pub selection: [u8; 4],
    pub cursor: [u8; 4],
    pub find: [u8; 4],
    pub bracket: [u8; 4],
    pub popup: [u8; 4],
    pub popup_selected: [u8; 4],
    pub status: [u8; 4],
    pub text: [u8; 4],
    pub dim: [u8; 4],
    pub error: [u8; 4],
    pub warning: [u8; 4],
    pub info: [u8; 4],
}

impl CodeColors {
    /// The colours of the code view itself.
    pub fn view(&self) -> ViewColors {
        ViewColors {
            background: self.background,
            text: self.text,
            gutter: self.gutter,
            line_number: self.line_number,
            current_number: self.text,
            current_line: self.current_line,
            selection: self.selection,
            cursor: self.cursor,
            scroll_handle: [128, 134, 150, 110],
        }
    }

    pub fn for_theme(name: &str) -> Self {
        if name == "light" {
            Self {
                background: [250, 250, 250, 255],
                gutter: [240, 240, 242, 255],
                line_number: [150, 154, 162, 255],
                current_line: [236, 238, 244, 255],
                selection: [184, 212, 250, 255],
                cursor: [30, 60, 140, 255],
                find: [250, 220, 130, 255],
                bracket: [200, 205, 215, 255],
                popup: [255, 255, 255, 255],
                popup_selected: [210, 225, 250, 255],
                status: [232, 234, 238, 255],
                text: [40, 44, 52, 255],
                dim: [120, 124, 132, 255],
                error: [210, 40, 40, 255],
                warning: [200, 140, 0, 255],
                info: [40, 120, 200, 255],
            }
        } else {
            let deep = name == "midnight";
            Self {
                background: if deep {
                    [14, 17, 26, 255]
                } else {
                    [30, 32, 38, 255]
                },
                gutter: if deep {
                    [18, 21, 32, 255]
                } else {
                    [34, 36, 43, 255]
                },
                line_number: [96, 102, 116, 255],
                current_line: if deep {
                    [24, 28, 42, 255]
                } else {
                    [40, 43, 51, 255]
                },
                selection: [52, 78, 120, 255],
                cursor: [230, 236, 248, 255],
                find: [110, 90, 30, 255],
                bracket: [72, 78, 92, 255],
                popup: [44, 47, 56, 255],
                popup_selected: [56, 84, 130, 255],
                status: if deep {
                    [20, 24, 36, 255]
                } else {
                    [38, 41, 49, 255]
                },
                text: [214, 219, 228, 255],
                dim: [130, 136, 150, 255],
                error: [240, 90, 90, 255],
                warning: [230, 180, 70, 255],
                info: [100, 170, 240, 255],
            }
        }
    }

    /// The colour of a token.
    pub fn token(&self, t: Token, light: bool) -> [u8; 4] {
        if light {
            return match t {
                Token::Keyword => [160, 30, 140, 255],
                Token::Type => [20, 110, 150, 255],
                Token::Function => [40, 80, 200, 255],
                Token::Macro => [140, 60, 200, 255],
                Token::String => [60, 130, 40, 255],
                Token::Escape => [200, 100, 20, 255],
                Token::Number | Token::Constant => [180, 90, 10, 255],
                Token::Comment => [130, 136, 146, 255],
                Token::DocComment => [90, 130, 100, 255],
                Token::Attribute => [140, 110, 20, 255],
                Token::Lifetime => [170, 60, 60, 255],
                Token::Property => [170, 40, 60, 255],
                Token::Heading => [40, 80, 200, 255],
                Token::Emphasis => [160, 30, 140, 255],
                Token::Tag => [170, 40, 60, 255],
                Token::Inserted => [40, 120, 50, 255],
                Token::Deleted => [180, 40, 40, 255],
                Token::Operator | Token::Punctuation => [80, 86, 96, 255],
                Token::Plain => self.text,
            };
        }
        match t {
            Token::Keyword => [198, 120, 221, 255],
            Token::Type => [229, 192, 123, 255],
            Token::Function => [97, 175, 239, 255],
            Token::Macro => [86, 182, 194, 255],
            Token::String => [152, 195, 121, 255],
            Token::Escape => [209, 154, 102, 255],
            Token::Number | Token::Constant => [209, 154, 102, 255],
            Token::Comment => [110, 118, 134, 255],
            Token::DocComment => [130, 160, 130, 255],
            Token::Attribute => [220, 200, 120, 255],
            Token::Lifetime => [224, 108, 117, 255],
            Token::Property => [224, 108, 117, 255],
            Token::Heading => [97, 175, 239, 255],
            Token::Emphasis => [198, 120, 221, 255],
            Token::Tag => [224, 108, 117, 255],
            Token::Inserted => [152, 195, 121, 255],
            Token::Deleted => [224, 108, 117, 255],
            Token::Operator => [171, 178, 191, 255],
            Token::Punctuation => [150, 156, 170, 255],
            Token::Plain => self.text,
        }
    }
}
