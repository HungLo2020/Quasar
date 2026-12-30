//! Where every node goes: [`Ui::layout`] and what it measures by.
use crate::math::{Edges, Rect, Vec2};
use crate::widget::*;
use crate::{TextMeasure, Ui, UiNode};
use std::collections::BTreeMap;

impl Ui {
    pub fn layout(
        &mut self,
        viewport: Rect,
        scale: f32,
        safe_area: Edges,
        measure: &dyn TextMeasure,
    ) {
        let scale = self.pixel_grid.map_or(scale, |grid| grid as f32);
        let grid_measure = self.on_grid(measure);
        let measure: &dyn TextMeasure = match &grid_measure {
            Some(grid) => grid,
            None => measure,
        };
        if !viewport.valid()
            || !scale.is_finite()
            || scale <= 0.0
            || !safe_area.scaled(scale).left.is_finite()
        {
            self.layout.clear();
            return;
        }
        self.scale = scale;
        let safe = Edges {
            left: safe_area.left * scale,
            top: safe_area.top * scale,
            right: safe_area.right * scale,
            bottom: safe_area.bottom * scale,
        };
        self.viewport = viewport;
        let mut root_area = viewport.inset(safe);
        let grid = self.pixel_grid.map(|grid| grid as f32);
        let origin = Vec2::new(viewport.x, viewport.y);
        if let Some(grid) = grid {
            root_area = crate::interact::snap_rect(root_area, origin, grid);
        }
        let (entries, content_sizes) = {
            let mut pass = LayoutPass {
                ui: self,
                measure,
                scale,
                entries: Vec::new(),
                content_sizes: BTreeMap::new(),
                grid,
                origin,
            };
            let roots = self.roots.clone();
            for root in roots {
                if let Some(node) = pass.ui.nodes.get(&root) {
                    if !node.visible {
                        continue;
                    }
                } else {
                    continue;
                }
                let rect = pass.place_root(root, root_area);
                pass.layout_node(root, rect, root_area);
            }
            (pass.entries, pass.content_sizes)
        };
        let old_layout = std::mem::replace(&mut self.layout, entries);
        for (id, content) in &content_sizes {
            if let Some(node) = self.nodes.get_mut(id) {
                node.content_size = *content;
            }
        }
        self.content_sizes = content_sizes;
        let areas: Vec<NodeId> = self
            .layout
            .iter()
            .map(|entry| entry.id)
            .filter(|id| {
                matches!(
                    self.nodes.get(id).map(|node| &node.widget),
                    Some(Widget::TextArea { .. })
                )
            })
            .collect();
        for id in areas {
            self.wrap_area(id, measure);
        }
        let focus_order = self
            .layout
            .iter()
            .filter_map(|entry| {
                self.nodes.get(&entry.id).and_then(|node| {
                    (node.visible && node.enabled && self.takes_focus(node)).then_some(entry.id)
                })
            })
            .collect();
        let old_order = std::mem::replace(&mut self.focus_order, focus_order);
        // Keys must not reach a widget that is hidden or disabled.
        if let Some(id) = self.focus.filter(|id| !self.focus_order.contains(id)) {
            self.focus_anchor = Some(self.anchor_for(id, &old_layout, &old_order));
            self.focus = None;
            self.focus_dropped = true;
        }
        // Keyed restore: a rebuilt node with the removed node's key.
        if self.focus.is_none()
            && let Some(key) = self.focus_anchor.as_ref().and_then(|a| a.key.as_deref())
            && let Some(id) = self.focus_order.iter().copied().find(|id| {
                self.keys.get(id).is_some_and(|k| k == key)
                    && self
                        .modal
                        .is_none_or(|modal| self.is_descendant_or_self(*id, modal))
            })
        {
            self.focus = Some(id);
            self.focus_anchor = None;
        }
        if let Some(modal) = self.modal {
            if self
                .focus
                .is_none_or(|focus| !self.is_descendant_or_self(focus, modal))
                && self.focus_anchor.is_none()
            {
                self.focus = self.first_focusable_in(modal);
            }
        } else if !self.focus_initialized {
            self.focus = (self.focus_order.iter().copied()).find(|id| self.is_focus_stop(*id));
            self.focus_initialized = true;
        }
        self.focus_what_was_dropped();
    }
}

struct LayoutPass<'a> {
    ui: &'a Ui,
    measure: &'a dyn TextMeasure,
    scale: f32,
    entries: Vec<LayoutEntry>,
    content_sizes: BTreeMap<NodeId, Vec2>,
    /// Pixel-grid scale, when the integer layout mode is on.
    grid: Option<f32>,
    origin: Vec2,
}

impl LayoutPass<'_> {
    /// A root is at the top left of the screen, unless its item has an anchor,
    /// margin or offset.
    fn place_root(&self, id: NodeId, area: Rect) -> Rect {
        let node = &self.ui.nodes[&id];
        let margin = node.item.margin.scaled(self.scale);
        let inner = Rect::new(
            area.x + margin.left,
            area.y + margin.top,
            (area.width - margin.left - margin.right).max(0.0),
            (area.height - margin.top - margin.bottom).max(0.0),
        );
        let intrinsic = self.intrinsic(id, inner.width, inner.height);
        let width = resolve(node.item.width, inner.width, intrinsic.x, self.scale);
        let height = resolve(node.item.height, inner.height, intrinsic.y, self.scale);
        let anchor = node.item.anchor.unwrap_or(Anchor::TopLeft);
        anchored_rect(anchor, inner, width, height).translated(node.item.offset * self.scale)
    }

    fn layout_node(&mut self, id: NodeId, rect: Rect, clip: Rect) {
        let Some(node) = self.ui.nodes.get(&id) else {
            return;
        };
        if !node.visible {
            return;
        }
        let own_clip = clip.intersection(rect);
        // On a pixel grid everything below works with the rectangle as drawn,
        // children included: a panel's content keeps its place in the panel
        // wherever the panel's own position is rounded to.
        let (rect, clip, own_clip) = match self.grid {
            Some(grid) => {
                let snap = |rect| crate::interact::snap_rect(rect, self.origin, grid);
                (snap(rect), snap(clip), snap(own_clip))
            }
            None => (rect, clip, own_clip),
        };
        let paint_clip = if node.paint_overflow { clip } else { own_clip };
        self.entries.push(LayoutEntry {
            id,
            rect,
            clip: own_clip,
            paint_clip,
            parent_clip: clip,
            layer: node.layer,
        });
        if matches!(node.widget, Widget::VirtualList { .. }) {
            let all = self.ui.virtual_height(node);
            self.content_sizes.insert(id, Vec2::new(rect.width, all));
            let bar = self.ui.row_bar_width(node, rect);
            for (slot, row) in self.ui.placed_rows(node, rect) {
                let indent = slot.indent * self.scale;
                let width = (row.width - indent - bar).max(0.0);
                let row = Rect::new(row.x + indent, row.y, width, row.height);
                self.layout_node(slot.node, row, own_clip);
            }
        }
        let content_clip = if crate::paint_scope::clips_children(&node.widget) {
            own_clip
        } else {
            clip
        };
        let Widget::Panel {
            layout,
            padding,
            scrollable,
            ..
        } = &node.widget
        else {
            return;
        };
        let padding = padding.scaled(self.scale);
        let inner = rect.inset(padding);
        let offset = if *scrollable {
            Vec2::new(-node.scroll.x, -node.scroll.y)
        } else {
            Vec2::ZERO
        };
        // Children are placed scrolled; measure their extent in the same
        // coordinates, then add the scroll back so the content size (and so
        // the scroll range) does not depend on the current scroll.
        let mut content = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        match layout {
            PanelLayout::Stack { direction, gap } => {
                self.layout_stack(
                    &node.children,
                    inner,
                    content_clip,
                    *direction,
                    *gap * self.scale,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::Grid { columns, gap } => {
                self.layout_grid(
                    &node.children,
                    inner,
                    content_clip,
                    *columns,
                    *gap * self.scale,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::AutoGrid { min_width, gap } => {
                let gap = *gap * self.scale;
                self.layout_grid(
                    &node.children,
                    inner,
                    content_clip,
                    fitting_columns(inner.width, *min_width * self.scale, gap),
                    gap,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::Absolute => {
                for child in &node.children {
                    self.layout_absolute(*child, inner, content_clip, offset, &mut content);
                }
            }
        }
        let content = Vec2::new(
            (content.x - offset.x + padding.left + padding.right).max(rect.width),
            (content.y - offset.y + padding.top + padding.bottom).max(rect.height),
        );
        self.content_sizes.insert(id, content);
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_stack(
        &mut self,
        children: &[NodeId],
        area: Rect,
        clip: Rect,
        direction: StackDirection,
        gap: f32,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let visible: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|id| self.ui.nodes.get(id).is_some_and(|node| node.visible))
            .collect();
        if visible.is_empty() {
            return;
        }
        let vertical = direction == StackDirection::Vertical;
        let available_main = if vertical { area.height } else { area.width };
        let available_cross = if vertical { area.width } else { area.height };
        let mut sizes = Vec::with_capacity(visible.len());
        let mut main_total = 0.0;
        let mut fill_count = 0;
        for id in &visible {
            let node = &self.ui.nodes[id];
            let margin = node.item.margin.scaled(self.scale);
            let cross_available = available_cross
                - (if vertical {
                    margin.left + margin.right
                } else {
                    margin.top + margin.bottom
                });
            let intrinsic = if vertical {
                self.intrinsic(*id, cross_available, available_main)
            } else {
                self.intrinsic(*id, available_main, cross_available)
            };
            let length = if vertical {
                node.item.height
            } else {
                node.item.width
            };
            let resolved = match length {
                Length::Fill => {
                    fill_count += 1;
                    0.0
                }
                _ => resolve(
                    length,
                    available_main,
                    if vertical { intrinsic.y } else { intrinsic.x },
                    self.scale,
                ),
            };
            main_total += resolved
                + if vertical {
                    margin.top + margin.bottom
                } else {
                    margin.left + margin.right
                };
            sizes.push((*id, intrinsic, resolved, margin));
        }
        let remaining =
            (available_main - main_total - gap * (visible.len().saturating_sub(1)) as f32).max(0.0);
        let fill_size = if fill_count > 0 {
            remaining / fill_count as f32
        } else {
            0.0
        };
        let mut cursor =
            if vertical { area.y } else { area.x } + if vertical { offset.y } else { offset.x };
        for (id, intrinsic, resolved, margin) in sizes {
            let node = &self.ui.nodes[&id];
            let (main_length, cross_length) = if vertical {
                (node.item.height, node.item.width)
            } else {
                (node.item.width, node.item.height)
            };
            let main = match main_length {
                Length::Fill => fill_size,
                _ => resolved,
            };
            let cross_offset = if vertical { margin.left } else { margin.top };
            let cross_room = if vertical {
                available_cross - margin.left - margin.right
            } else {
                available_cross - margin.top - margin.bottom
            };
            let intrinsic = if vertical { intrinsic.x } else { intrinsic.y };
            let cross_size = match cross_length {
                // Something without a size of its own, such as a spacer.
                Length::Auto if intrinsic == 0.0 => cross_room.max(0.0),
                length => resolve(length, cross_room, intrinsic, self.scale),
            };
            let start = if vertical {
                area.x + cross_offset
            } else {
                area.y + cross_offset
            };
            let align = node.item.align;
            let cross_position = match align {
                Align::Start | Align::Stretch => start,
                Align::Center => start + (available_cross - cross_offset - cross_size) * 0.5,
                Align::End if vertical => area.x + area.width - cross_size - margin.right,
                Align::End => area.y + area.height - cross_size - margin.bottom,
            };
            let rect = if vertical {
                Rect::new(
                    cross_position + node.item.offset.x * self.scale,
                    cursor + margin.top,
                    cross_size,
                    main,
                )
            } else {
                Rect::new(
                    cursor + margin.left,
                    cross_position + node.item.offset.y * self.scale,
                    main,
                    cross_size,
                )
            };
            let rect = rect.translated(if vertical {
                Vec2::new(offset.x, 0.0)
            } else {
                Vec2::new(0.0, offset.y)
            });
            self.layout_node(id, rect, clip);
            cursor += main
                + if vertical {
                    margin.top + margin.bottom
                } else {
                    margin.left + margin.right
                };
            if vertical {
                content.y = content.y.max(cursor - area.y);
            } else {
                content.x = content.x.max(cursor - area.x);
            }
            cursor += gap;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_grid(
        &mut self,
        children: &[NodeId],
        area: Rect,
        clip: Rect,
        columns: u32,
        gap: f32,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let columns = columns.max(1) as usize;
        let cell = grid_cell(area.width, columns, gap);
        let mut y = area.y + offset.y;
        let rows = self.grid_rows(children, columns, |id, node| {
            let intrinsic = self.intrinsic(id, cell, area.height);
            resolve(node.item.height, area.height, intrinsic.y, self.scale)
        });
        for (row, row_height) in rows.into_iter().enumerate() {
            for column in 0..columns {
                let Some(id) = children.get(row * columns + column).copied() else {
                    break;
                };
                let node = &self.ui.nodes[&id];
                if !node.visible {
                    continue;
                }
                let margin = node.item.margin.scaled(self.scale);
                let intrinsic = self.intrinsic(id, cell, row_height);
                let width = resolve(node.item.width, cell, intrinsic.x, self.scale);
                let height = resolve(node.item.height, row_height, intrinsic.y, self.scale);
                let rect = Rect::new(
                    area.x + offset.x + column as f32 * (cell + gap) + margin.left,
                    y + margin.top,
                    width.max(0.0),
                    height.max(0.0),
                );
                self.layout_node(id, rect, clip);
            }
            y += row_height;
            content.y = content.y.max(y - area.y);
            y += gap;
        }
    }

    /// The height of each row of a grid whose visible children are `height`
    /// high. A hidden child leaves its cell empty.
    fn grid_rows(
        &self,
        children: &[NodeId],
        columns: usize,
        height: impl Fn(NodeId, &UiNode) -> f32,
    ) -> Vec<f32> {
        let least = self.ui.theme.row_height * self.scale;
        let height = |id: &NodeId| {
            let node = self.ui.nodes.get(id).filter(|node| node.visible)?;
            let margin = node.item.margin.scaled(self.scale);
            Some(height(*id, node) + margin.top + margin.bottom)
        };
        children
            .chunks(columns)
            .map(|row| row.iter().filter_map(height).fold(least, f32::max))
            .collect()
    }

    fn layout_absolute(
        &mut self,
        id: NodeId,
        area: Rect,
        clip: Rect,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let Some(node) = self.ui.nodes.get(&id) else {
            return;
        };
        if !node.visible {
            return;
        }
        let margin = node.item.margin.scaled(self.scale);
        if let Some(anchor) = node.item.anchor {
            let inner = Rect::new(
                area.x + margin.left,
                area.y + margin.top,
                (area.width - margin.left - margin.right).max(0.0),
                (area.height - margin.top - margin.bottom).max(0.0),
            );
            let intrinsic = self.intrinsic(id, inner.width, inner.height);
            let width = resolve(node.item.width, inner.width, intrinsic.x, self.scale);
            let height = resolve(node.item.height, inner.height, intrinsic.y, self.scale);
            let rect = anchored_rect(anchor, inner, width, height)
                .translated(offset + node.item.offset * self.scale);
            content.x = content.x.max(rect.right() - area.x);
            content.y = content.y.max(rect.bottom() - area.y);
            self.layout_node(id, rect, clip);
            return;
        }
        let intrinsic = self.intrinsic(id, area.width, area.height);
        let width = resolve(node.item.width, area.width, intrinsic.x, self.scale);
        let height = resolve(node.item.height, area.height, intrinsic.y, self.scale);
        let x = match node.item.align {
            Align::Center => area.x + (area.width - width).max(0.0) * 0.5,
            Align::End => area.x + area.width - width - margin.right,
            Align::Start | Align::Stretch => area.x + margin.left,
        };
        let y = match node.item.align {
            Align::Center => area.y + (area.height - height).max(0.0) * 0.5,
            Align::End => area.y + area.height - height - margin.bottom,
            Align::Start | Align::Stretch => area.y + margin.top,
        };
        let rect = Rect::new(
            x + offset.x + node.item.offset.x * self.scale,
            y + offset.y + node.item.offset.y * self.scale,
            width,
            height,
        );
        content.x = content.x.max(rect.right() - area.x);
        content.y = content.y.max(rect.bottom() - area.y);
        self.layout_node(id, rect, clip);
    }

    /// A node's natural size for its parent's auto layout: its content
    /// size, with fixed lengths taking precedence, so an empty panel,
    /// spacer, image holder or button with a fixed `LayoutItem` size
    /// measures as that size.
    fn intrinsic(&self, id: NodeId, available_width: f32, available_height: f32) -> Vec2 {
        let Some(node) = self.ui.nodes.get(&id) else {
            return Vec2::ZERO;
        };
        let (width, height) = (node.item.width, node.item.height);
        match (width, height) {
            (Length::Fixed(w), Length::Fixed(h)) => Vec2::new(w * self.scale, h * self.scale),
            _ => {
                let mut size = self.content_intrinsic(id, available_width, available_height);
                if let Length::Fixed(w) = width {
                    size.x = w * self.scale;
                }
                if let Length::Fixed(h) = height {
                    size.y = h * self.scale;
                }
                size
            }
        }
    }

    fn content_intrinsic(&self, id: NodeId, available_width: f32, available_height: f32) -> Vec2 {
        let Some(node) = self.ui.nodes.get(&id) else {
            return Vec2::ZERO;
        };
        if let Some(size) = node.needs {
            return size * self.scale;
        }
        let font = self.ui.text_size(node, crate::TextStyle::Body) * self.scale;
        match &node.widget {
            Widget::Panel {
                layout, padding, ..
            } => {
                // Children measure against the panel's own box when it has a
                // definite size, so a wrapped label in a fixed-width card wraps
                // at the card's width instead of the screen's.
                let own_width = definite(node.item.width, available_width, self.scale);
                let own_height = definite(node.item.height, available_height, self.scale);
                let padding = padding.scaled(self.scale);
                let padding = Vec2::new(padding.left + padding.right, padding.top + padding.bottom);
                let inner = Vec2::new(
                    (own_width - padding.x).max(0.0),
                    (own_height - padding.y).max(0.0),
                );
                self.children_size(&node.children, layout, inner) + padding
            }
            Widget::Label {
                text,
                style,
                wrap,
                max_width,
            } => {
                let size = self.ui.text_size(node, *style) * self.scale;
                let text = self.ui.resolve_text(text);
                let icon = self.ui.icon_room(node, text);
                let text_size = match wrap {
                    LabelWrap::None => self.measure.measure_style(text, *style, size),
                    LabelWrap::Word => {
                        let limit = label_wrap_limit(
                            node.item.width,
                            *max_width,
                            available_width,
                            self.scale,
                        ) - icon.x;
                        self.measure.measure_wrapped(text, *style, size, limit)
                    }
                    LabelWrap::Shorten { lines } => {
                        let limit = label_wrap_limit(
                            node.item.width,
                            *max_width,
                            available_width,
                            self.scale,
                        ) - icon.x;
                        let shown =
                            crate::shorten_lines(self.measure, text, *style, size, limit, *lines);
                        shown.iter().fold(Vec2::ZERO, |sum, line| {
                            let line = self.measure.measure_style(line, *style, size);
                            Vec2::new(sum.x.max(line.x), sum.y + line.y)
                        })
                    }
                };
                Vec2::new(text_size.x + icon.x, text_size.y.max(icon.y))
            }
            Widget::RichText {
                wrap, max_width, ..
            } => {
                let limit = match wrap {
                    LabelWrap::None => f32::INFINITY,
                    LabelWrap::Word | LabelWrap::Shorten { .. } => {
                        label_wrap_limit(node.item.width, *max_width, available_width, self.scale)
                    }
                };
                self.ui
                    .rich_layout(node, self.measure, limit, self.scale)
                    .size
            }
            Widget::Button { text, .. } => {
                let text = self.ui.resolve_text(text);
                let text_size = self
                    .measure
                    .measure_style(text, crate::TextStyle::Body, font);
                let icon = self.ui.icon_room(node, text);
                // A button with only an icon is square.
                let sides = if text.is_empty() && node.icon.is_some() {
                    font
                } else {
                    font * 2.0
                };
                Vec2::new(
                    text_size.x + icon.x + sides,
                    (text_size.y.max(icon.y) + font).max(self.ui.theme.row_height * self.scale),
                )
            }
            Widget::Slider { label, .. } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text_size.x.max(220.0 * self.scale),
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Checkbox { label, .. } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text_size.x + font * 1.8,
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Select {
                label,
                options,
                selected,
                ..
            } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                let option = options
                    .get(*selected)
                    .map(|text| {
                        self.measure
                            .measure_style(self.ui.resolve_text(text), crate::TextStyle::Body, font)
                            .x
                    })
                    .unwrap_or(0.0);
                Vec2::new(
                    text_size.x.max(180.0 * self.scale) + option,
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Tabs { tabs, .. } => {
                let width = tabs
                    .iter()
                    .map(|text| {
                        self.measure
                            .measure_style(self.ui.resolve_text(text), crate::TextStyle::Body, font)
                            .x
                            + font
                    })
                    .sum::<f32>();
                Vec2::new(width, self.ui.theme.row_height * self.scale)
            }
            Widget::TextInput {
                text, placeholder, ..
            } => {
                let value = if text.is_empty() {
                    self.ui.resolve_text(placeholder)
                } else {
                    text.as_str()
                };
                Vec2::new(
                    self.measure
                        .measure_style(value, crate::TextStyle::Body, font)
                        .x
                        .max(200.0 * self.scale),
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::TextArea { rows, .. } => Vec2::new(
                200.0 * self.scale,
                self.ui.area_height(node, *rows, self.measure),
            ),
            Widget::NumberInput { label, .. } => {
                let label = self.ui.resolve_text(label);
                let row = self.ui.theme.row_height * self.scale;
                let mut width = 96.0 * self.scale + row * 2.0;
                if !label.is_empty() {
                    let text = self
                        .measure
                        .measure_style(label, crate::TextStyle::Body, font);
                    // The box takes at most 60% of a labelled row.
                    width = (text.x + self.ui.theme.padding * 3.0 * self.scale + width)
                        .max(width / 0.6);
                }
                Vec2::new(width, row)
            }
            Widget::Section { title, .. } => {
                let text = self.measure.measure_style(
                    self.ui.resolve_text(title),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text.x + font * 2.0,
                    (text.y + self.ui.theme.padding * self.scale)
                        .max(self.ui.theme.row_height * self.scale),
                )
            }
            Widget::Progress { label, .. } => Vec2::new(
                self.measure
                    .measure_style(self.ui.resolve_text(label), crate::TextStyle::Small, font)
                    .x
                    .max(200.0 * self.scale),
                self.ui.theme.row_height * self.scale,
            ),
            Widget::Image { size, .. } => *size * self.scale,
            Widget::List { items, .. } => Vec2::new(
                widest(items.iter().map(|text| self.ui.resolve_text(text)))
                    .into_iter()
                    .map(|text| {
                        self.measure
                            .measure_style(text, crate::TextStyle::Body, font)
                            .x
                    })
                    .fold(180.0 * self.scale, f32::max),
                self.ui.theme.row_height * self.scale * items.len().max(1) as f32,
            ),
            Widget::Binding { label, value, .. } => {
                let width = self
                    .measure
                    .measure_style(self.ui.resolve_text(label), crate::TextStyle::Body, font)
                    .x
                    + self
                        .measure
                        .measure_style(value, crate::TextStyle::Body, font)
                        .x;
                Vec2::new(width + font * 2.0, self.ui.theme.row_height * self.scale)
            }
            Widget::Spacer | Widget::Splitter { .. } => Vec2::ZERO,
            Widget::Custom { size, .. } => *size * self.scale,
            Widget::VirtualList {
                rows, row_height, ..
            } => Vec2::new(
                180.0 * self.scale,
                row_height * self.scale * (*rows).clamp(1, 8) as f32,
            ),
        }
    }

    /// The room that a panel's children need when it is as large as they are,
    /// `inner` being the most they can have.
    fn children_size(&self, children: &[NodeId], layout: &PanelLayout, inner: Vec2) -> Vec2 {
        let visible = |id: &NodeId| self.ui.nodes.get(id).filter(|node| node.visible);
        // With its margins.
        let outer = |id: &NodeId, node: &UiNode, room: Vec2| {
            let margin = node.item.margin.scaled(self.scale);
            let margin = Vec2::new(margin.left + margin.right, margin.top + margin.bottom);
            self.intrinsic(*id, room.x - margin.x, room.y - margin.y) + margin
        };
        let mut size = Vec2::ZERO;
        match layout {
            PanelLayout::Stack { direction, gap } => {
                let mut gaps = 0.0;
                for id in children {
                    let Some(node) = visible(id) else {
                        continue;
                    };
                    let child = outer(id, node, inner);
                    match direction {
                        StackDirection::Vertical => {
                            size = Vec2::new(size.x.max(child.x), size.y + gaps + child.y);
                        }
                        StackDirection::Horizontal => {
                            size = Vec2::new(size.x + gaps + child.x, size.y.max(child.y));
                        }
                    }
                    gaps = gap * self.scale;
                }
            }
            PanelLayout::Grid { gap, .. } | PanelLayout::AutoGrid { gap, .. } => {
                let gap = gap * self.scale;
                let columns = match layout {
                    PanelLayout::AutoGrid { min_width, .. } => {
                        fitting_columns(inner.x, min_width * self.scale, gap)
                    }
                    PanelLayout::Grid { columns, .. } => *columns,
                    _ => 1,
                }
                .max(1) as usize;
                let cell = grid_cell(inner.x, columns, gap);
                let room = Vec2::new(cell, inner.y);
                let widest = children
                    .iter()
                    .filter_map(|id| Some(outer(id, visible(id)?, room).x))
                    .reduce(f32::max);
                let rows = self.grid_rows(children, columns, |id, _| {
                    self.intrinsic(id, cell, inner.y).y
                });
                size.x = widest.map_or(0.0, |widest| {
                    widest * columns as f32 + gap * (columns as f32 - 1.0)
                });
                size.y = rows.iter().sum::<f32>() + gap * rows.len().saturating_sub(1) as f32;
            }
            PanelLayout::Absolute => {
                for id in children {
                    if let Some(node) = visible(id) {
                        let child = outer(id, node, inner);
                        size = Vec2::new(size.x.max(child.x), size.y.max(child.y));
                    }
                }
            }
        }
        size
    }
}

/// The width of a grid's columns.
fn grid_cell(width: f32, columns: usize, gap: f32) -> f32 {
    ((width - gap * (columns - 1) as f32) / columns as f32).max(0.0)
}

/// Physical wrap width for a word-wrapped label: the narrowest of the
/// available width, a fixed or percent item width and `max_width`.
pub(crate) fn label_wrap_limit(
    width: Length,
    max_width: Option<f32>,
    available: f32,
    scale: f32,
) -> f32 {
    let mut limit = if available.is_finite() && available > 0.0 {
        available
    } else {
        f32::INFINITY
    };
    match width {
        Length::Fixed(value) => limit = limit.min(value * scale),
        Length::Percent(value) if available.is_finite() => {
            limit = limit.min(available * value.clamp(0.0, 1.0));
        }
        _ => {}
    }
    if let Some(max) = max_width.filter(|max| max.is_finite() && *max > 0.0) {
        limit = limit.min(max * scale);
    }
    limit
}

/// How many columns of at least `min_width` fit in `width`.
fn fitting_columns(width: f32, min_width: f32, gap: f32) -> u32 {
    if !width.is_finite() || min_width + gap <= 0.0 {
        return 1;
    }
    // A little slack, so rounding never drops a column that fits exactly.
    (((width + gap + 0.01) / (min_width + gap)).floor() as u32).max(1)
}

/// The rows of a list worth measuring for its width: all of a short one, and
/// the longest of a long one, which would take longer to measure than to show.
fn widest<'a>(rows: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    const MEASURED: usize = 48;
    let mut rows: Vec<&str> = rows.collect();
    if rows.len() > MEASURED {
        rows.select_nth_unstable_by_key(MEASURED, |r| std::cmp::Reverse(r.len()));
        rows.truncate(MEASURED);
    }
    rows
}

/// The size a fixed or percent length resolves to before content is known;
/// auto and fill lengths keep the available size.
fn definite(length: Length, available: f32, scale: f32) -> f32 {
    match length {
        Length::Fixed(value) => value * scale,
        Length::Percent(value) if available.is_finite() => available * value.clamp(0.0, 1.0),
        _ => available,
    }
}

fn anchored_rect(anchor: Anchor, area: Rect, width: f32, height: f32) -> Rect {
    let (fx, fy) = anchor.factors();
    let (x, width) = match fx {
        Some(f) => (area.x + (area.width - width) * f, width),
        None => (area.x, area.width),
    };
    let (y, height) = match fy {
        Some(f) => (area.y + (area.height - height) * f, height),
        None => (area.y, area.height),
    };
    Rect::new(x, y, width.max(0.0), height.max(0.0))
}

fn resolve(length: Length, available: f32, intrinsic: f32, scale: f32) -> f32 {
    match length {
        Length::Auto => intrinsic,
        Length::Fixed(value) => value * scale,
        Length::Percent(value) => available * value.clamp(0.0, 1.0),
        Length::Fill => available,
    }
}
