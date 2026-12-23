//! Named icons on buttons, labels and menu items.
//!
//! The tree only knows an icon's name and size. [`Ui::icons`] lists the
//! pictures it needs in physical pixels; feature `icons` draws them with
//! `quasar-icons` ([`crate::UiRenderer::prepare_icons`]).
use crate::math::{Rect, Vec2};
use crate::paint::PaintCommand;
use crate::theme::Color;
use crate::widget::{NodeId, Widget};
use crate::{Ui, UiError, UiNode, UiResult};
use std::collections::BTreeSet;

/// Space between an icon and the text after it, in logical units.
const GAP: f32 = 6.0;
/// Icon image ids have this in their top bits, away from the small numbers
/// games use.
const IMAGE_BASE: u64 = 0x1C0A_0000_0000_0000;

/// An icon before a button's or label's text ([`Ui::set_icon`]).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Icon {
    /// The name in the program's icon set, for example `save`.
    pub name: String,
    /// Width and height in logical units.
    pub size: f32,
    /// Multiplied with the picture. `None` is the colour of the node's text;
    /// white leaves a coloured picture as it is.
    pub tint: Option<Color>,
}

impl Icon {
    /// 16 by 16 in the text's colour.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            size: 16.0,
            tint: None,
        }
    }
    #[must_use]
    pub fn sized(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    #[must_use]
    pub fn tinted(mut self, tint: Color) -> Self {
        self.tint = Some(tint);
        self
    }

    fn pixels(&self, scale: f32) -> u32 {
        pixels(self.size, scale)
    }
}

fn pixels(size: f32, scale: f32) -> u32 {
    (size * scale).round().clamp(1.0, 1024.0) as u32
}

/// One picture the interface needs: `name`, drawn `pixels` by `pixels`, as
/// the image `image`.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct IconImage {
    pub name: String,
    pub pixels: u32,
    /// The id in [`PaintCommand::Sprite`]. The same name and size always
    /// have the same id.
    pub image: u64,
}

impl IconImage {
    /// The image of `name` at a size in physical pixels, for icons a game
    /// draws itself.
    pub fn new(name: impl Into<String>, pixels: u32) -> Self {
        let name = name.into();
        // FNV-1a.
        let hash = name
            .bytes()
            .chain(pixels.to_le_bytes())
            .fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
            });
        Self {
            name,
            pixels,
            image: IMAGE_BASE | (hash ^ (hash >> 48)) & 0x0000_FFFF_FFFF_FFFF,
        }
    }
}

impl Ui {
    /// Shows an icon before the text of a button or label, or in the middle
    /// of one without text. Give such a button a name for screen readers
    /// with [`Ui::set_access_name`].
    pub fn set_icon(&mut self, id: NodeId, icon: Option<Icon>) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        if !matches!(node.widget, Widget::Button { .. } | Widget::Label { .. })
            || icon
                .as_ref()
                .is_some_and(|icon| !icon.size.is_finite() || icon.size <= 0.0)
        {
            return Err(UiError::InvalidValue);
        }
        node.icon = icon;
        Ok(())
    }

    pub fn icon(&self, id: NodeId) -> Option<&Icon> {
        self.nodes.get(&id)?.icon.as_ref()
    }

    /// The pictures of the icons that show, each once, in order. A game with
    /// its own renderer draws and registers these each frame, before it draws.
    pub fn icons(&self) -> Vec<IconImage> {
        let mut icons = BTreeSet::new();
        let row = self.theme.row_height * self.scale;
        for painted in self.painted_nodes() {
            let node = painted.node;
            let own = node.icon.iter().map(|icon| (icon.name.as_str(), icon.size));
            icons.extend(own.map(|(name, size)| (name, pixels(size, self.scale))));
            if let (Some(looks), Widget::List { scroll, .. }) = (&node.rows, &node.widget) {
                let visible = crate::ui::list_visible_rows(painted.entry.rect.height, row);
                let rows = looks.rows.iter().skip(*scroll).take(visible);
                let shown = rows.flat_map(|row| row.icons());
                icons.extend(shown.map(|(name, size)| (name, pixels(size, self.scale))));
            }
        }
        let image = |(name, pixels)| IconImage::new(name, pixels);
        icons.into_iter().map(image).collect()
    }

    /// Room the icon takes beside `text`, in physical units.
    pub(crate) fn icon_room(&self, node: &UiNode, text: &str) -> Vec2 {
        let Some(icon) = &node.icon else {
            return Vec2::ZERO;
        };
        let pixels = icon.pixels(self.scale) as f32;
        let gap = if text.is_empty() {
            0.0
        } else {
            GAP * self.scale
        };
        Vec2::new(pixels + gap, pixels)
    }

    /// Paints the icon at `x`, centred vertically in `rect`, on whole pixels
    /// so that it stays sharp.
    pub(crate) fn paint_icon(
        &self,
        out: &mut Vec<PaintCommand>,
        icon: &Icon,
        rect: Rect,
        x: f32,
        color: Color,
    ) {
        let image = IconImage::new(icon.name.as_str(), icon.pixels(self.scale));
        let size = image.pixels as f32;
        out.push(PaintCommand::Sprite {
            image: image.image,
            rect: Rect::new(
                x.round(),
                (rect.y + (rect.height - size) * 0.5).round(),
                size,
                size,
            ),
            source: None,
            tint: icon.tint.unwrap_or(color),
        });
    }

    /// Paints a label's icon and returns the rectangle left for its text.
    pub(crate) fn paint_label_icon(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        text: &str,
        color: Color,
    ) -> Rect {
        let Some(icon) = &node.icon else {
            return rect;
        };
        self.paint_icon(out, icon, rect, rect.x, color);
        let room = self.icon_room(node, text).x;
        Rect::new(
            rect.x + room,
            rect.y,
            (rect.width - room).max(0.0),
            rect.height,
        )
    }

    /// Paints a button's icon and returns the rectangle its text is centred
    /// in, so that both together are centred in `rect`.
    pub(crate) fn paint_button_icon(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        text: &str,
        text_width: f32,
        color: Color,
    ) -> Rect {
        let Some(icon) = &node.icon else {
            return rect;
        };
        let room = self.icon_room(node, text).x;
        let left = rect.x + (rect.width - room - text_width).max(0.0) * 0.5;
        self.paint_icon(out, icon, rect, left, color);
        Rect::new(left + room, rect.y, text_width, rect.height)
    }
}

/// The GPU pictures of the icons in use.
#[cfg(feature = "icons")]
#[derive(Default)]
pub(crate) struct IconTextures {
    ready: std::collections::BTreeMap<u64, quasar_render_2d::DynamicTexture>,
}

#[cfg(feature = "icons")]
impl crate::UiRenderer {
    /// Draws and uploads the icons `ui` needs and has not used before, and
    /// frees those of an earlier interface scale. Call it each frame after
    /// [`Ui::update`]; a frame with nothing new does no GPU work. A name the
    /// set does not have draws nothing.
    pub fn prepare_icons(
        &mut self,
        state: &mut quasar_render_2d::RenderState2D,
        gal: &quasar_render_2d::Gpu,
        textures: &mut quasar_render_2d::Textures,
        ui: &Ui,
        icons: &mut quasar_icons::IconSet,
    ) -> quasar_render_2d::GraphicsResult<()> {
        let needed = ui.icons();
        if self.icon_scale != ui.scale() {
            self.icon_scale = ui.scale();
            self.release_icons(state, gal, textures)?;
            icons.forget_drawn();
        }
        for icon in needed {
            if self.icons.ready.contains_key(&icon.image) {
                continue;
            }
            let Some(drawn) = icons.render(&icon.name, icon.pixels) else {
                continue;
            };
            let texture = state.create_dynamic_texture(gal, textures, drawn.size, drawn.size)?;
            state.update_dynamic_texture(texture, &drawn.rgba)?;
            self.set_texture(icon.image, texture.id());
            self.icons.ready.insert(icon.image, texture);
        }
        Ok(())
    }

    /// Frees the icon textures, for example to switch to another icon set.
    /// The next [`Self::prepare_icons`] makes them again.
    pub fn release_icons(
        &mut self,
        state: &mut quasar_render_2d::RenderState2D,
        gal: &quasar_render_2d::Gpu,
        textures: &mut quasar_render_2d::Textures,
    ) -> quasar_render_2d::GraphicsResult<()> {
        for (image, texture) in std::mem::take(&mut self.icons.ready) {
            self.remove_texture(image);
            state.destroy_dynamic_texture(gal, textures, texture)?;
        }
        Ok(())
    }
}
