//! Draws a dock: tab bars, splitters and what a dragged tab shows.
use super::{DockArea, DockStyle, Drag, Part, TAB_SCROLL_BUTTON};
use crate::dock::{DockAxis, DockStack};
use crate::{
    Anchor, Border, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout, Rect,
    TextStyle, Ui, UiText, Vec2, Widget,
};

impl DockArea {
    /// Arranges the dock in `rect` and adds its tab bars to `parent` (a
    /// [`PanelLayout::Absolute`] panel whose top-left corner is at
    /// `origin`). Returns each visible panel and where it draws.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        origin: Vec2,
        rect: Rect,
        text_width: &dyn Fn(&str) -> f32,
    ) -> Vec<(String, Rect)> {
        let style = self
            .style
            .unwrap_or_else(|| DockStyle::from_theme(ui.theme()));
        self.arrange(rect, text_width);
        self.parts.clear();
        self.close_rects.clear();
        let mut out = Vec::new();
        for stack in self.frame.stacks.clone() {
            // The area behind the panel (shows for empty stacks too).
            let back = panel(ui, parent, place_in(stack.content, origin), false);
            let _ = ui.set_style(back, Some(NodeStyle::filled(style.tab_active)));
            if stack.tabs.is_empty() {
                let text = UiText::keyed("dock.empty", "Drag a panel's tab here");
                let hint = ui.add_child(
                    back,
                    Widget::label(text, TextStyle::Small),
                    LayoutItem::anchored(Anchor::Center),
                );
                if let Ok(hint) = hint {
                    let _ = ui.set_text_color(hint, Some(style.dim_text));
                }
            }
            self.build_bar(ui, parent, origin, &stack, &style);
            if let Some(active) = &stack.active {
                out.push((active.clone(), stack.content));
            }
        }
        out
    }

    fn build_bar(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        origin: Vec2,
        stack: &DockStack,
        style: &DockStyle,
    ) {
        let bar_rect = stack.tab_bar;
        let bar_origin = Vec2::new(bar_rect.x, bar_rect.y);
        let bar = panel(ui, parent, place_in(bar_rect, origin), true);
        let _ = ui.set_style(bar, Some(NodeStyle::filled(style.bar)));
        let dragged = match &self.drag {
            Some(Drag::Tab {
                panel,
                moving: true,
                ..
            }) => Some(panel.as_str()),
            _ => None,
        };
        for tab in &stack.tabs {
            let hovered =
                matches!(&self.hover, Some(Part::Tab(p) | Part::Close(p)) if *p == tab.panel);
            let node = panel(ui, bar, place_in(tab.rect, bar_origin), false);
            let _ = ui.set_pointer_events(node, true);
            let fill = if tab.active {
                Some(style.tab_active)
            } else if hovered {
                Some(style.tab_hover)
            } else {
                None
            };
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: fill,
                    border: None,
                    ..NodeStyle::default()
                }),
            );
            self.parts.push((node, Part::Tab(tab.panel.clone())));
            if tab.active {
                let strip = panel(
                    ui,
                    node,
                    LayoutItem {
                        width: Length::Fixed(tab.rect.width),
                        height: Length::Fixed(2.0),
                        ..LayoutItem::auto()
                    },
                    false,
                );
                let _ = ui.set_style(strip, Some(NodeStyle::filled(style.accent)));
            }
            if let Ok(label) = ui.add_child(
                node,
                Widget::label(
                    UiText::literal(self.title(&tab.panel).to_owned()),
                    TextStyle::Body,
                ),
                LayoutItem::anchored(Anchor::Left)
                    .with_offset(Vec2::new(self.metrics.tab_padding, 0.0)),
            ) {
                let color = if dragged == Some(tab.panel.as_str()) {
                    style.dim_text.with_alpha(120)
                } else if tab.active || hovered {
                    style.text
                } else {
                    style.dim_text
                };
                let _ = ui.set_text_color(label, Some(color));
            }
            if self.closable(&tab.panel) {
                let s = style.close_size;
                let r = Rect::new(
                    tab.rect.x + tab.rect.width - s - 6.0,
                    tab.rect.y + (tab.rect.height - s) / 2.0,
                    s,
                    s,
                );
                if r.x >= stack.tab_strip.x - 0.5 && r.right() <= stack.tab_strip.right() + 0.5 {
                    self.close_rects.push((tab.panel.clone(), r));
                }
                if tab.active || hovered {
                    let close = panel(
                        ui,
                        node,
                        place_in(r, Vec2::new(tab.rect.x, tab.rect.y)),
                        false,
                    );
                    let _ = ui.set_pointer_events(close, true);
                    let hot = matches!(&self.hover, Some(Part::Close(p)) if *p == tab.panel);
                    let _ = ui.set_style(
                        close,
                        Some(NodeStyle {
                            background: hot.then_some(style.close_hover),
                            border: None,
                            radius: 3.0,
                            ..NodeStyle::default()
                        }),
                    );
                    if let Ok(x) = ui.add_child(
                        close,
                        Widget::label(UiText::literal("×"), TextStyle::Body),
                        LayoutItem::anchored(Anchor::Center),
                    ) {
                        let _ = ui
                            .set_text_color(x, Some(if hot { style.text } else { style.dim_text }));
                    }
                    self.parts.push((close, Part::Close(tab.panel.clone())));
                }
            }
        }
        if stack.overflows()
            && let Some(key) = stack.tabs.first().map(|t| t.panel.clone())
        {
            self.build_scroll_buttons(ui, bar, bar_origin, stack, &key, style);
        }
        if self.maximized.is_some()
            && let Ok(hint) = ui.add_child(
                bar,
                Widget::label(
                    UiText::keyed(
                        "dock.maximized",
                        "maximized · double-click a tab to restore",
                    ),
                    TextStyle::Small,
                ),
                LayoutItem::anchored(Anchor::Right).with_offset(Vec2::new(-8.0, 0.0)),
            )
        {
            let _ = ui.set_text_color(hint, Some(style.dim_text));
        }
    }

    /// The arrows at the right end of an overflowing tab bar.
    fn build_scroll_buttons(
        &mut self,
        ui: &mut Ui,
        bar: NodeId,
        bar_origin: Vec2,
        stack: &DockStack,
        key: &str,
        style: &DockStyle,
    ) {
        let total: f32 = stack.tabs.iter().map(|t| t.rect.width).sum();
        let scroll = self.tab_scroll.get(key).copied().unwrap_or(0.0);
        let max = (total - stack.tab_strip.width).max(0.0);
        // A divider-like backing so tabs don't show through.
        let back_rect = Rect::new(
            stack.tab_strip.right(),
            stack.tab_bar.y,
            stack.tab_bar.right() - stack.tab_strip.right(),
            stack.tab_bar.height,
        );
        let back = panel(ui, bar, place_in(back_rect, bar_origin), false);
        let _ = ui.set_style(back, Some(NodeStyle::filled(style.bar)));
        for (i, (dir, glyph, enabled)) in [(-1i8, "‹", scroll > 0.5), (1, "›", scroll < max - 0.5)]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(
                back_rect.x + i as f32 * TAB_SCROLL_BUTTON,
                back_rect.y,
                TAB_SCROLL_BUTTON,
                back_rect.height,
            );
            let node = panel(
                ui,
                back,
                place_in(r, Vec2::new(back_rect.x, back_rect.y)),
                false,
            );
            let _ = ui.set_pointer_events(node, true);
            let hot = enabled && self.hover == Some(Part::Scroll(key.to_owned(), dir));
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: hot.then_some(style.tab_hover),
                    border: None,
                    radius: 3.0,
                    ..NodeStyle::default()
                }),
            );
            if let Ok(label) = ui.add_child(
                node,
                Widget::label(UiText::literal(glyph), TextStyle::Body),
                LayoutItem::anchored(Anchor::Center),
            ) {
                let color = if !enabled {
                    style.dim_text.with_alpha(90)
                } else if hot {
                    style.text
                } else {
                    style.dim_text
                };
                let _ = ui.set_text_color(label, Some(color));
            }
            self.parts.push((node, Part::Scroll(key.to_owned(), dir)));
        }
    }

    /// Adds the splitters and, during a tab drag, the drop preview and the
    /// dragged tab to `parent`. Call after adding the panels, so these
    /// sit on top of them.
    pub fn finish(&mut self, ui: &mut Ui, parent: NodeId, origin: Vec2) {
        let style = self
            .style
            .unwrap_or_else(|| DockStyle::from_theme(ui.theme()));
        let g = style.splitter_grab;
        for (i, s) in self.frame.splitters.clone().iter().enumerate() {
            let grab = match s.axis {
                DockAxis::Horizontal => s.rect.inset(Edges::new(-g, 0.0, -g, 0.0)),
                DockAxis::Vertical => s.rect.inset(Edges::new(0.0, -g, 0.0, -g)),
            };
            let node = panel(ui, parent, place_in(grab, origin), false);
            let _ = ui.set_pointer_events(node, true);
            let _ = ui.set_style(node, Some(NodeStyle::transparent()));
            self.parts.push((node, Part::Splitter(i)));
            let hot = matches!(self.drag, Some(Drag::Splitter(d)) if d == i)
                || (self.drag.is_none() && self.hover == Some(Part::Splitter(i)));
            if hot {
                let line = panel(ui, node, place_in(s.rect, Vec2::new(grab.x, grab.y)), false);
                let color = if self.drag.is_some() {
                    style.accent
                } else {
                    style.splitter_hover
                };
                let _ = ui.set_style(line, Some(NodeStyle::filled(color)));
            }
        }
        let Some(Drag::Tab {
            panel: dragged,
            at,
            moving: true,
            drop,
            ..
        }) = self.drag.clone()
        else {
            return;
        };
        if let Some(preview) = drop
            .as_ref()
            .and_then(|d| self.frame.drop_preview(d, self.rect))
        {
            let node = panel(ui, parent, place_in(preview, origin), false);
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: Some(style.preview),
                    border: Some(Border {
                        width: 2.0,
                        color: style.accent,
                    }),
                    radius: 3.0,
                    ..NodeStyle::default()
                }),
            );
        }
        // The tab under the pointer.
        let title = self.title(&dragged).to_owned();
        let width = self
            .frame
            .stacks
            .iter()
            .flat_map(|s| &s.tabs)
            .find(|t| t.panel == dragged)
            .map_or(120.0, |t| t.rect.width);
        let ghost_rect = Rect::new(at.x + 10.0, at.y + 8.0, width, self.metrics.tab_height);
        let ghost = panel(ui, parent, place_in(ghost_rect, origin), false);
        let _ = ui.set_style(
            ghost,
            Some(NodeStyle {
                background: Some(style.tab_active.with_alpha(235)),
                border: Some(Border {
                    width: 1.0,
                    color: style.accent,
                }),
                radius: 3.0,
                ..NodeStyle::default()
            }),
        );
        if let Ok(label) = ui.add_child(
            ghost,
            Widget::label(UiText::literal(title), TextStyle::Body),
            LayoutItem::anchored(Anchor::Left)
                .with_offset(Vec2::new(self.metrics.tab_padding, 0.0)),
        ) {
            let _ = ui.set_text_color(label, Some(style.text));
        }
    }
}

fn place_in(r: Rect, within: Vec2) -> LayoutItem {
    LayoutItem {
        width: Length::Fixed(r.width.max(0.0)),
        height: Length::Fixed(r.height.max(0.0)),
        offset: Vec2::new(r.x - within.x, r.y - within.y),
        ..LayoutItem::auto()
    }
}

fn panel(ui: &mut Ui, parent: NodeId, item: LayoutItem, clip: bool) -> NodeId {
    ui.add_child(
        parent,
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip,
            scrollable: false,
        },
        item,
    )
    .unwrap_or_else(|_| ui.add_root(Widget::Spacer, LayoutItem::auto(), Layer::Normal, false))
}
