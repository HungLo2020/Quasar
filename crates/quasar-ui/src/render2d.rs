//! Optional `quasar-render-2d` painter. The caller owns the canvas, textures,
//! target, passes and submission; this adapter only appends ordered quads.
//!
//! It draws the renderer-neutral paint list from [`Ui::paint`]: every quad
//! comes from a [`PaintCommand`], so a game drawing the same list with its
//! own renderer gets the same widget visuals. Text runs use the built-in
//! bitmap font, shaped fonts after [`UiRenderer::enable_text`], or the game's
//! own letters after [`UiRenderer::set_picture_text`].
use crate::paint::PaintCommand;
use crate::paint_scope::PaintScopes;
use crate::theme::Color;
use crate::{
    Blend, PaintMatrix, PictureText, Rect as UiRect, TextLook, TextMeasure, TextStyle, Ui, Vec2,
};
use quasar_render_2d::{
    BlendMode, Canvas, Color as RenderColor, LetterLook, Mask, MaskId, PictureFont, Rect, Sprite,
    TextureId, Transform2D,
};
use std::collections::BTreeMap;

#[cfg(test)]
use crate::paint::format_slider_value;

#[derive(Default)]
pub struct UiRenderer {
    textures: BTreeMap<u64, TextureId>,
    commands: Vec<PaintCommand>,
    clips: Vec<Rect>,
    /// What the canvas had before each push.
    transforms: Vec<Transform2D>,
    masks: Vec<Option<MaskId>>,
    blends: Vec<BlendMode>,
    #[cfg(feature = "icons")]
    pub(crate) icons: crate::icon::IconTextures,
    /// The interface scale the icons were drawn for.
    #[cfg(feature = "icons")]
    pub(crate) icon_scale: f32,
    #[cfg(feature = "pictures-gpu")]
    pub(crate) pictures: crate::picture::LoadedPictures,
    #[cfg(feature = "text-render2d")]
    text: Option<crate::TextRenderer>,
    picture_text: Option<PictureText>,
}

impl UiRenderer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_texture(&mut self, image: u64, texture: TextureId) {
        self.textures.insert(image, texture);
    }
    pub fn remove_texture(&mut self, image: u64) {
        self.textures.remove(&image);
    }

    /// Enables shaped-font rendering for all text widgets. Without this call
    /// the renderer keeps the built-in bitmap font, so existing games are
    /// unchanged.
    #[cfg(feature = "text-render2d")]
    pub fn enable_text(&mut self, renderer: crate::TextRenderer) {
        self.text = Some(renderer);
    }

    #[cfg(feature = "text-render2d")]
    pub fn text(&self) -> Option<&crate::TextRenderer> {
        self.text.as_ref()
    }

    #[cfg(feature = "text-render2d")]
    pub fn text_mut(&mut self) -> Option<&mut crate::TextRenderer> {
        self.text.as_mut()
    }

    /// Draws all text with the letters of picture fonts, or no longer
    /// (`None`). Give [`crate::Ui::update`] the same [`PictureText`] to
    /// measure with. It goes before the fonts of [`Self::enable_text`], which
    /// then only draw what [`PictureText::with_shaped`] leaves to them.
    pub fn set_picture_text(&mut self, text: Option<PictureText>) {
        self.picture_text = text;
    }

    pub fn picture_text(&self) -> Option<&PictureText> {
        self.picture_text.as_ref()
    }

    /// For letters and pages that come later.
    pub fn picture_text_mut(&mut self) -> Option<&mut PictureText> {
        self.picture_text.as_mut()
    }

    /// Warms text layouts and uploads changed atlas pages before `draw`.
    /// Call once per frame after `Ui::update` and before drawing the canvas.
    #[cfg(feature = "text-render2d")]
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_text(
        &mut self,
        state: &mut quasar_render_2d::RenderState2D,
        gal: &quasar_render_2d::Gpu,
        textures: &mut quasar_render_2d::Textures,
        ui: &Ui,
    ) -> quasar_render_2d::GraphicsResult<()> {
        let Some(text) = &mut self.text else {
            return Ok(());
        };
        let Some(pictures) = &self.picture_text else {
            return text.prepare(state, gal, textures, ui);
        };
        let mut commands = Vec::new();
        ui.paint(pictures, &mut commands);
        for command in &commands {
            if let PaintCommand::Text {
                text: run,
                size,
                style,
                look,
                ..
            } = command
            {
                for part in pictures.shaped_parts(run, *style) {
                    text.warm(part, *style, *look, *size);
                }
            }
        }
        text.upload(state, gal, textures)
    }

    /// Draws the UI. Custom nodes, virtual-list rows and drag previews are
    /// slots the game fills; use [`Self::draw_with`] to draw them.
    pub fn draw(&mut self, canvas: &mut Canvas, ui: &Ui) {
        self.draw_with(canvas, ui, |_, _| {});
    }

    /// Draws the UI and calls `slot` for each [`PaintCommand::Custom`],
    /// [`PaintCommand::ListRow`] and [`PaintCommand::DragPreview`], with the
    /// canvas clipped to the slot's node.
    pub fn draw_with(
        &mut self,
        canvas: &mut Canvas,
        ui: &Ui,
        mut slot: impl FnMut(&mut Canvas, &PaintCommand),
    ) {
        let mut commands = std::mem::take(&mut self.commands);
        self.start();
        let bars = ui.scroll_bars();
        let mut scopes = PaintScopes::default();
        for (index, entry) in ui.layout_entries().iter().enumerate() {
            commands.clear();
            for (_, bar) in bars.iter().filter(|(last, _)| last + 1 == index) {
                scopes.paint_bar(ui, bar, &mut commands);
            }
            self.replay(canvas, &commands, &mut slot);
            let Some(node) = ui.node(entry.id).filter(|node| node.visible) else {
                continue;
            };
            commands.clear();
            let place = scopes.enter(ui, node, entry, &mut |command| commands.push(command));
            if !place.shows() {
                self.replay(canvas, &commands, &mut slot);
                continue;
            }
            let entry = &place.entry(entry);
            let blend = node.blend();
            commands.push(PaintCommand::PushClip(place.clip()));
            commands.extend(blend.map(PaintCommand::PushBlend));
            ui.paint_style_background(node, entry, &mut commands);
            self.replay(canvas, &commands, &mut slot);
            commands.clear();
            #[cfg(feature = "text-render2d")]
            let shaped = self.picture_text.is_none()
                && !matches!(node.widget, crate::Widget::RichText { .. })
                && node.icon.is_none()
                && node.rows.is_none()
                && !ui.node_uses_sprites(node)
                && self.text.as_mut().is_some_and(|text| {
                    let paint = crate::widget::Paint::new(
                        ui.theme(),
                        node.colors.as_ref(),
                        node.style.as_ref(),
                    );
                    text.draw_widget_with(canvas, ui, node, entry, &place, &paint)
                });
            #[cfg(not(feature = "text-render2d"))]
            let shaped = false;
            if !shaped {
                self.measured(ui, |measure| {
                    ui.paint_widget(node, entry, measure, &mut commands);
                });
                place.place_clips(&mut commands);
            }
            ui.paint_style_border(node, entry, &mut commands);
            commands.extend(blend.map(|_| PaintCommand::PopBlend));
            commands.push(PaintCommand::PopClip);
            self.replay(canvas, &commands, &mut slot);
        }
        commands.clear();
        let nodes = ui.layout_entries().len();
        for (_, bar) in bars.iter().filter(|(last, _)| last + 1 == nodes) {
            scopes.paint_bar(ui, bar, &mut commands);
        }
        scopes.close_all(&mut |command| commands.push(command));
        self.replay(canvas, &commands, &mut slot);
        canvas.set_clip(None);
        commands.clear();
        self.measured(ui, |measure| ui.paint_overlays(measure, &mut commands));
        self.replay(canvas, &commands, &mut slot);
        canvas.set_clip(None);
        commands.clear();
        self.commands = commands;
    }

    /// Draws a paint list made by [`Ui::paint`] (or edited by the game).
    pub fn draw_commands(
        &mut self,
        canvas: &mut Canvas,
        commands: &[PaintCommand],
        mut slot: impl FnMut(&mut Canvas, &PaintCommand),
    ) {
        self.start();
        self.replay(canvas, commands, &mut slot);
        canvas.set_clip(None);
    }

    fn start(&mut self) {
        self.clips.clear();
        self.transforms.clear();
        self.masks.clear();
        self.blends.clear();
    }

    /// Calls `paint` with what [`Self::measure`] says, on the UI's pixel grid
    /// as in [`Ui::paint`].
    fn measured(&self, ui: &Ui, paint: impl FnOnce(&dyn TextMeasure)) {
        let measure = self.measure();
        match ui.on_grid(measure) {
            Some(grid) => paint(&grid),
            None => paint(measure),
        }
    }

    /// The measure text runs are placed with: picture fonts if there are any,
    /// shaped text when enabled and ready, the bitmap font otherwise.
    fn measure(&self) -> &dyn TextMeasure {
        if let Some(text) = &self.picture_text {
            return text;
        }
        #[cfg(feature = "text-render2d")]
        if let Some(text) = self.text.as_ref().filter(|text| text.ready()) {
            return text.measure_ref();
        }
        &BitmapTextMeasure
    }

    fn replay(
        &mut self,
        canvas: &mut Canvas,
        commands: &[PaintCommand],
        slot: &mut impl FnMut(&mut Canvas, &PaintCommand),
    ) {
        for command in commands {
            match command {
                PaintCommand::Rect { rect, color } => canvas.rect(to_rect(*rect), to_color(*color)),
                PaintCommand::Gradient { rect, gradient } => {
                    canvas.gradient_rect(to_rect(*rect), gradient.corners().map(to_color));
                }
                PaintCommand::Border { rect, width, color } => {
                    focus_border(canvas, to_rect(*rect), *color, *width)
                }
                PaintCommand::Sprite {
                    image,
                    rect,
                    source,
                    tint,
                } => {
                    if let Some(texture) = self.textures.get(image) {
                        let mut sprite = Sprite::new(*texture, to_rect(*rect));
                        sprite.source = source.map(to_rect);
                        sprite.tint = to_color(*tint);
                        canvas.sprite(sprite);
                    }
                }
                PaintCommand::NineSlice { rect, slice, scale } => {
                    if let Some(texture) = self.textures.get(&slice.image) {
                        for piece in crate::nine_slice(*rect, slice, *scale) {
                            let mut sprite = Sprite::new(*texture, to_rect(piece.destination));
                            sprite.source = Some(to_rect(piece.source));
                            sprite.tint = to_color(slice.tint);
                            canvas.sprite(sprite);
                        }
                    }
                }
                PaintCommand::Text {
                    text,
                    position,
                    size,
                    style,
                    color,
                    look,
                } => {
                    let at = [position.x, position.y];
                    self.draw_text(canvas, text, (*style, *look, *size), at, *color);
                }
                PaintCommand::PushClip(rect) => {
                    let rect = to_rect(*rect);
                    self.clips.push(rect);
                    canvas.set_clip(Some(rect));
                }
                PaintCommand::PopClip => {
                    self.clips.pop();
                    canvas.set_clip(self.clips.last().copied());
                }
                PaintCommand::PushTransform(matrix) => {
                    let around = canvas.transform();
                    self.transforms.push(around);
                    canvas.set_transform(to_transform(matrix).then(around));
                }
                PaintCommand::PopTransform => {
                    if let Some(before) = self.transforms.pop() {
                        canvas.set_transform(before);
                    }
                }
                PaintCommand::PushMask {
                    image,
                    rect,
                    source,
                } => {
                    self.masks.push(canvas.mask());
                    // A picture that isn't there yet hides nothing.
                    if let Some(texture) = self.textures.get(image) {
                        canvas.set_mask(Some(Mask {
                            texture: *texture,
                            destination: to_rect(*rect),
                            source: source.map(to_rect),
                        }));
                    }
                }
                PaintCommand::PopMask => {
                    if let Some(before) = self.masks.pop() {
                        canvas.restore_mask(before);
                    }
                }
                PaintCommand::PushBlend(blend) => {
                    self.blends.push(canvas.blend());
                    canvas.set_blend(to_blend(*blend));
                }
                PaintCommand::PopBlend => {
                    if let Some(before) = self.blends.pop() {
                        canvas.set_blend(before);
                    }
                }
                PaintCommand::TextField { .. } => {}
                PaintCommand::Custom { .. }
                | PaintCommand::ListRow { .. }
                | PaintCommand::DragPreview { .. } => slot(canvas, command),
            }
        }
    }
}

impl UiRenderer {
    /// Draws a run from the top left of its first line, in the fonts there are.
    fn draw_text(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        run: (TextStyle, TextLook, f32),
        at: [f32; 2],
        color: Color,
    ) {
        if let Some(pictures) = &self.picture_text {
            #[cfg(feature = "text-render2d")]
            let shaped = &mut self.text;
            #[cfg(feature = "text-render2d")]
            let letters = {
                let (style, look, size) = run;
                let look = TextLook {
                    underline: false,
                    strike: false,
                    ..look
                };
                (style, look, size)
            };
            pictures.draw(
                canvas,
                text,
                run,
                at,
                color,
                #[cfg(feature = "text-render2d")]
                |canvas, part, at, color| {
                    if let Some(shaped) = shaped.as_mut().filter(|text| text.ready()) {
                        shaped.draw_run(
                            canvas,
                            part,
                            letters,
                            at,
                            crate::text::RunTop::Base,
                            color,
                        );
                    }
                },
                #[cfg(all(feature = "text", not(feature = "text-render2d")))]
                |_, _, _, _| {},
            );
            return;
        }
        #[cfg(feature = "text-render2d")]
        if let Some(shaped) = self.text.as_mut().filter(|text| text.ready()) {
            shaped.draw_run(canvas, text, run, at, crate::text::RunTop::Line, color);
            return;
        }
        let (_, look, size) = run;
        let look = LetterLook {
            bold: look.bold,
            italic: look.italic,
            underline: look.underline,
            strike: look.strike,
            ..LetterLook::new(to_color(color))
        };
        PictureFont::built_in().draw(canvas, text, at, size, &look);
    }
}

/// Measures the letters Quasar brings ([`PictureFont::built_in`]), which
/// [`UiRenderer`] draws text in unless it is given fonts.
pub struct BitmapTextMeasure;

impl TextMeasure for BitmapTextMeasure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        let [width, height] = PictureFont::built_in().measure(text, size, false);
        Vec2::new(width, height)
    }

    fn measure_look(&self, text: &str, _: TextStyle, look: TextLook, size: f32) -> Vec2 {
        let [width, height] = PictureFont::built_in().measure(text, size, look.bold);
        Vec2::new(width, height)
    }
}

impl From<Color> for RenderColor {
    fn from(color: Color) -> Self {
        RenderColor([color.r, color.g, color.b, color.a])
    }
}

impl From<RenderColor> for Color {
    fn from(color: RenderColor) -> Self {
        let [r, g, b, a] = color.0;
        Color::rgba(r, g, b, a)
    }
}

impl From<UiRect> for Rect {
    fn from(rect: UiRect) -> Self {
        Rect::new(rect.x, rect.y, rect.width, rect.height)
    }
}

impl From<Rect> for UiRect {
    fn from(rect: Rect) -> Self {
        UiRect::new(rect.x, rect.y, rect.width, rect.height)
    }
}

fn to_color(color: Color) -> RenderColor {
    color.into()
}

fn to_rect(rect: UiRect) -> Rect {
    rect.into()
}

fn to_transform(matrix: &PaintMatrix) -> Transform2D {
    let pair = |v: Vec2| [v.x, v.y];
    Transform2D {
        x: pair(matrix.x),
        y: pair(matrix.y),
        translation: pair(matrix.offset),
    }
}

fn to_blend(blend: Blend) -> BlendMode {
    match blend {
        Blend::Alpha => BlendMode::Alpha,
        Blend::Add => BlendMode::Additive,
        Blend::Invert => BlendMode::InvertAlpha,
        Blend::Multiply => BlendMode::MultiplyAlpha,
    }
}

#[cfg(feature = "text-render2d")]
pub(crate) fn blended_rect(canvas: &mut Canvas, rect: Rect, (color, blend): (Color, Blend)) {
    let before = canvas.blend();
    if blend != Blend::Alpha {
        canvas.set_blend(to_blend(blend));
    }
    canvas.rect(rect, to_color(color));
    canvas.set_blend(before);
}

/// Fills `rect` with rounded corners of `radius` pixels (square at 0).
#[cfg(feature = "text-render2d")]
pub(crate) fn fill_rounded(canvas: &mut Canvas, rect: UiRect, color: Color, radius: f32) {
    if color.a == 0 {
        return;
    }
    if radius <= 0.0 {
        canvas.rect(to_rect(rect), to_color(color));
        return;
    }
    for span in crate::rounded_rect_spans(rect, radius) {
        canvas.rect(to_rect(span), to_color(color));
    }
}

/// Four bars that don't overlap, so that every blend mode gives one look.
pub(crate) fn focus_border(canvas: &mut Canvas, rect: Rect, color: Color, width: f32) {
    let color = to_color(color);
    canvas.rect(Rect::new(rect.x, rect.y, rect.width, width), color);
    let bottom = rect.y + rect.height - width;
    canvas.rect(Rect::new(rect.x, bottom, rect.width, width), color);
    let (top, side) = (rect.y + width, (rect.height - width * 2.0).max(0.0));
    canvas.rect(Rect::new(rect.x, top, width, side), color);
    let right = rect.x + rect.width - width;
    canvas.rect(Rect::new(right, top, width, side), color);
}

#[cfg(test)]
mod tests {
    use super::format_slider_value;
    use crate::{
        Edges, Layer, LayoutItem, Length, NodeStyle, PanelLayout, Rect, Theme, Ui, UiInput,
        UiRenderer, UiText, Widget,
    };
    use quasar_render_2d::Canvas;

    fn panel() -> Widget {
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        }
    }

    fn settle(ui: &mut Ui) {
        for _ in 0..30 {
            ui.update(
                &UiInput::default(),
                Rect::new(0.0, 0.0, 400.0, 300.0),
                1.0,
                Edges::ZERO,
                &super::BitmapTextMeasure,
                1.0 / 30.0,
            );
        }
    }

    fn focus_quads(canvas: &Canvas, theme: &Theme) -> usize {
        let focus = super::to_color(theme.focus);
        canvas.quads().iter().filter(|q| q.color == focus).count()
    }

    fn draw(ui: &Ui) -> Canvas {
        let mut canvas = Canvas::new(400, 300).unwrap();
        UiRenderer::new().draw(&mut canvas, ui);
        canvas
    }

    fn quad_indices(canvas: &Canvas, color: crate::Color) -> Vec<usize> {
        let color = super::to_color(color);
        canvas
            .quads()
            .iter()
            .enumerate()
            .filter(|(_, q)| q.color == color)
            .map(|(i, _)| i)
            .collect()
    }

    fn one_widget(widget: Widget) -> (Ui, crate::NodeId) {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(panel(), LayoutItem::fill(), Layer::Normal, false);
        ui.set_style(root, Some(NodeStyle::transparent())).unwrap();
        let node = ui
            .add_child(
                root,
                widget,
                LayoutItem::size(Length::fixed(160.0), Length::fixed(40.0)),
            )
            .unwrap();
        (ui, node)
    }

    #[test]
    fn style_borders_paint_over_the_button_and_style_backgrounds_replace_its_fill() {
        let (mut ui, button) = one_widget(Widget::Button {
            text: UiText::literal("Buy"),
            action: Some(crate::ActionId::new(1)),
        });
        let gold = crate::Color::rgb(250, 200, 40);
        let card = crate::Color::rgb(30, 30, 60);
        ui.set_style(button, Some(NodeStyle::filled(card).with_border(2.0, gold)))
            .unwrap();
        settle(&mut ui);
        let canvas = draw(&ui);
        let border = quad_indices(&canvas, gold);
        let background = quad_indices(&canvas, card);
        assert!(!border.is_empty() && !background.is_empty());
        assert!(
            border.iter().min() > background.iter().max(),
            "the border is drawn after the background"
        );
        assert!(
            quad_indices(&canvas, ui.theme().button).is_empty(),
            "a styled background replaces the theme fill at rest"
        );
        // Explicit colours win, and still sit beneath the border.
        let fill = crate::Color::rgb(90, 20, 20);
        ui.set_colors(
            button,
            Some(crate::WidgetColors::button(fill, fill, fill).with_text(gold)),
        )
        .unwrap();
        let canvas = draw(&ui);
        let fills = quad_indices(&canvas, fill);
        assert!(!fills.is_empty());
        assert!(quad_indices(&canvas, gold).iter().min() > fills.iter().max());
    }

    #[test]
    fn gradients_are_one_quad_with_a_colour_per_corner() {
        let (mut ui, node) = one_widget(panel());
        let (left, right) = (crate::Color::rgb(200, 0, 0), crate::Color::TRANSPARENT);
        let gradient = crate::Gradient::horizontal(left, right);
        ui.set_style(node, Some(NodeStyle::shaded(gradient)))
            .unwrap();
        settle(&mut ui);
        let canvas = draw(&ui);
        let shaded: Vec<_> = canvas.quads().iter().filter_map(|q| q.corners).collect();
        let (left, right) = (super::to_color(left), super::to_color(right));
        assert_eq!(shaded, [[left, right, left, right]]);
        // The same quads from the paint list.
        let mut again = Canvas::new(400, 300).unwrap();
        let list = ui.paint_list(&super::BitmapTextMeasure);
        UiRenderer::new().draw_commands(&mut again, &list, |_, _| {});
        let corners = again.quads().iter().filter_map(|q| q.corners);
        assert_eq!(corners.count(), 1);
    }

    #[test]
    fn labels_and_checkboxes_take_per_node_colours() {
        let (mut ui, label) = one_widget(Widget::label(
            UiText::literal("Legendary blade"),
            crate::TextStyle::Body,
        ));
        let orange = crate::Color::rgb(255, 128, 0);
        ui.set_text_color(label, Some(orange)).unwrap();
        settle(&mut ui);
        let canvas = draw(&ui);
        assert!(
            !quad_indices(&canvas, orange).is_empty(),
            "label glyphs use the colour"
        );
        assert!(quad_indices(&canvas, ui.theme().text).is_empty());
        ui.set_text_color(label, None).unwrap();
        assert_eq!(ui.colors(label), None);
        assert!(quad_indices(&draw(&ui), orange).is_empty());

        let (mut ui, check) = one_widget(Widget::Checkbox {
            label: UiText::literal("Vsync"),
            checked: true,
            action: None,
        });
        let (track, mark) = (
            crate::Color::rgb(200, 200, 210),
            crate::Color::rgb(10, 140, 60),
        );
        ui.set_colors(
            check,
            Some(
                crate::WidgetColors::default()
                    .with_track(track)
                    .with_fill(mark),
            ),
        )
        .unwrap();
        settle(&mut ui);
        let canvas = draw(&ui);
        assert_eq!(quad_indices(&canvas, track).len(), 1);
        assert_eq!(quad_indices(&canvas, mark).len(), 1);
    }

    #[test]
    fn styled_modal_panels_draw_no_focus_outline() {
        let mut ui = Ui::new(Theme::modern());
        let dimmer = ui.add_root(panel(), LayoutItem::fill(), Layer::Overlay, true);
        ui.set_style(
            dimmer,
            Some(NodeStyle {
                background: Some(crate::Color::rgba(0, 0, 0, 160)),
                border: None,
                ..NodeStyle::default()
            }),
        )
        .unwrap();
        ui.set_modal(Some(dimmer));
        settle(&mut ui);
        assert_eq!(focus_quads(&draw(&ui), ui.theme()), 0);
    }

    #[test]
    fn unstyled_modal_outline_follows_the_theme() {
        for outline in [true, false] {
            let mut theme = Theme::modern();
            theme.modal_outline = outline;
            let mut ui = Ui::new(theme);
            let modal = ui.add_root(
                panel(),
                LayoutItem::size(Length::fixed(100.0), Length::fixed(80.0)),
                Layer::Overlay,
                true,
            );
            ui.set_modal(Some(modal));
            settle(&mut ui);
            assert_eq!(focus_quads(&draw(&ui), ui.theme()) > 0, outline);
        }
    }

    #[test]
    fn focused_slider_contents_sit_inside_the_focus_outline() {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(panel(), LayoutItem::fill(), Layer::Normal, false);
        ui.set_style(root, Some(NodeStyle::transparent())).unwrap();
        let slider = ui
            .add_child(
                root,
                Widget::Slider {
                    label: UiText::literal("Volume"),
                    value: 0.5,
                    min: 0.0,
                    max: 1.0,
                    step: 0.1,
                    action: None,
                },
                LayoutItem::size(Length::fixed(240.0), Length::Auto),
            )
            .unwrap();
        ui.focus(Some(slider));
        settle(&mut ui);
        let rect = ui
            .layout_entries()
            .iter()
            .find(|e| e.id == slider)
            .unwrap()
            .rect;
        let canvas = draw(&ui);
        let theme = ui.theme();
        let focus = super::to_color(theme.focus);
        let outline = theme.focus_width;
        let mut contents = 0;
        for quad in canvas.quads() {
            let (x0, x1) = (quad.origin[0], quad.origin[0] + quad.x[0]);
            let (y0, y1) = (quad.origin[1], quad.origin[1] + quad.y[1]);
            let touches = |a: f32, b: f32| (a - b).abs() < 1e-3;
            let is_outline = quad.color == focus
                && (touches(y0, rect.y)
                    || touches(y1, rect.bottom())
                    || touches(x0, rect.x)
                    || touches(x1, rect.right()));
            if is_outline {
                continue;
            }
            contents += 1;
            assert!(
                y0 >= rect.y + outline - 1e-3 && y1 <= rect.bottom() - outline + 1e-3,
                "slider content touches the focus outline: {quad:?} in {rect:?}"
            );
        }
        assert!(contents > 3, "label, track, fill and knob drawn");
    }

    #[test]
    fn slider_precision_follows_the_step() {
        assert_eq!(format_slider_value(0.0026, 0.0001), "0.0026");
        assert_eq!(format_slider_value(8.0, 1.0), "8");
        assert_eq!(format_slider_value(0.6, 0.05), "0.60");
        assert_eq!(format_slider_value(1.0, 0.25), "1.00");
        assert_eq!(format_slider_value(0.5, 0.0), "0.50");
    }
}
