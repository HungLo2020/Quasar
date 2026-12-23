//! Pointer events for custom and opted-in nodes, double-click detection,
//! drag and drop, tooltips, virtual lists, the clipboard and the integer
//! pixel grid. Kept apart from `ui.rs`, which owns layout and the built-in
//! widget behaviour.
use crate::math::{Rect, Vec2};
use crate::pointer::{
    ActiveTooltip, Clipboard, DoubleClick, DragPayload, DragState, DropTarget, PointerButton,
    Tooltip,
};
use crate::sprite::SpriteStyle;
use crate::widget::*;
use crate::{TextStyle, Ui, UiError, UiNode, UiResult};

/// Distance in logical units the pointer must travel with a button held on
/// a drag source before a drag starts.
pub const DRAG_THRESHOLD: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClickRecord {
    pub(crate) id: NodeId,
    pub(crate) button: PointerButton,
    pub(crate) position: Vec2,
    pub(crate) time: f64,
    pub(crate) clicks: u32,
}

/// Rounds a text measure to whole logical pixels for the pixel grid: the
/// wrapped measure is asked at logical sizes and its extents are rounded up,
/// then multiplied by the grid scale, so text positions scale exactly.
pub(crate) struct GridMeasure<'a> {
    pub inner: &'a dyn TextMeasure,
    pub scale: f32,
}

impl TextMeasure for GridMeasure<'_> {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        let m = self.inner.measure(text, size / self.scale);
        Vec2::new(ceil(m.x) * self.scale, ceil(m.y) * self.scale)
    }
    fn measure_style(&self, text: &str, style: TextStyle, size: f32) -> Vec2 {
        let m = self.inner.measure_style(text, style, size / self.scale);
        Vec2::new(ceil(m.x) * self.scale, ceil(m.y) * self.scale)
    }
    fn measure_look(&self, text: &str, style: TextStyle, look: TextLook, size: f32) -> Vec2 {
        let m = self
            .inner
            .measure_look(text, style, look, size / self.scale);
        Vec2::new(ceil(m.x) * self.scale, ceil(m.y) * self.scale)
    }
    fn caret_index(&self, text: &str, style: TextStyle, size: f32, x: f32) -> Option<usize> {
        self.inner
            .caret_index(text, style, size / self.scale, x / self.scale)
    }
    fn caret_x(&self, text: &str, style: TextStyle, size: f32, index: usize) -> Option<f32> {
        self.inner
            .caret_x(text, style, size / self.scale, index)
            .map(|x| x.round() * self.scale)
    }
    fn previous_boundary(&self, text: &str, index: usize) -> usize {
        self.inner.previous_boundary(text, index)
    }
    fn next_boundary(&self, text: &str, index: usize) -> usize {
        self.inner.next_boundary(text, index)
    }
    fn wrap_lines(&self, text: &str, style: TextStyle, size: f32, max_width: f32) -> Vec<String> {
        crate::wrap_greedy(text, max_width, |part| {
            self.measure_style(part, style, size).x
        })
    }
}

fn ceil(value: f32) -> f32 {
    // Tolerate float noise just above a whole number.
    (value - 1e-3).ceil().max(0.0)
}

/// Floors `value` to the grid relative to `origin`.
pub(crate) fn snap(value: f32, origin: f32, grid: f32) -> f32 {
    origin + ((value - origin) / grid + 1e-3).floor() * grid
}

pub(crate) fn snap_rect(rect: Rect, origin: Vec2, grid: f32) -> Rect {
    let x = snap(rect.x, origin.x, grid);
    let y = snap(rect.y, origin.y, grid);
    let right = snap(rect.right(), origin.x, grid);
    let bottom = snap(rect.bottom(), origin.y, grid);
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

impl Ui {
    /// `measure` on the pixel grid, if there is one.
    pub(crate) fn on_grid<'a>(&self, measure: &'a dyn TextMeasure) -> Option<GridMeasure<'a>> {
        self.pixel_grid.map(|grid| GridMeasure {
            inner: measure,
            scale: grid as f32,
        })
    }

    /// Installs the clipboard text fields use for copy, cut and paste.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.clipboard = clipboard;
    }

    /// Sets the clipboard and hands back the one before, for moving it to
    /// another `Ui`.
    pub fn replace_clipboard(&mut self, clipboard: Box<dyn Clipboard>) -> Box<dyn Clipboard> {
        std::mem::replace(&mut self.clipboard, clipboard)
    }

    /// Where the pointer was in the last update, if it was there.
    pub fn pointer(&self) -> Option<Vec2> {
        self.last_pointer
    }

    /// The area of the last layout.
    pub fn viewport(&self) -> Rect {
        self.viewport
    }

    pub fn clipboard_mut(&mut self) -> &mut dyn Clipboard {
        self.clipboard.as_mut()
    }

    /// Double-click timing and travel limits.
    pub fn set_double_click(&mut self, double_click: DoubleClick) {
        self.double_click = double_click;
    }

    pub fn double_click(&self) -> DoubleClick {
        self.double_click
    }

    /// Opts a node into pointer events ([`UiEvent::PointerPressed`],
    /// [`UiEvent::PointerReleased`], [`UiEvent::Dragged`],
    /// [`UiEvent::Scrolled`], hover enter/leave and double-clicks for every
    /// button). [`Widget::Custom`] nodes always report them. A press on the
    /// node does not reach a button or field behind it.
    pub fn set_pointer_events(&mut self, id: NodeId, enabled: bool) -> UiResult<()> {
        self.node_mut(id)?.pointer_events = enabled;
        Ok(())
    }

    /// Lets a node paint past its own rectangle: its paint is clipped by its
    /// parent's clip (CSS `overflow: visible` for one node) so focus rings,
    /// shadows, glows and badges can overlap neighbours. Hit testing and the
    /// clip of its children still use its own rectangle.
    pub fn set_paint_overflow(&mut self, id: NodeId, overflow: bool) -> UiResult<()> {
        self.node_mut(id)?.paint_overflow = overflow;
        Ok(())
    }

    /// Lets the hover pass through a node (Godot's `mouse_filter = PASS`):
    /// while it is hovered, the topmost interactive node under it reports
    /// `hovered` too, and so on down while those pass through as well.
    /// Presses, clicks and focus still go to the topmost node only.
    pub fn set_hover_pass_through(&mut self, id: NodeId, pass: bool) -> UiResult<()> {
        self.node_mut(id)?.hover_pass_through = pass;
        Ok(())
    }

    /// Sets a node's sprite background, replacing the theme's sprite and
    /// flat colours for that node. `None` returns to the theme.
    pub fn set_sprites(&mut self, id: NodeId, sprites: Option<SpriteStyle>) -> UiResult<()> {
        self.node_mut(id)?.sprites = sprites;
        Ok(())
    }

    /// Attaches or removes a hover tooltip.
    pub fn set_tooltip(&mut self, id: NodeId, tooltip: Option<Tooltip>) -> UiResult<()> {
        self.node_mut(id)?.tooltip = tooltip;
        if self.tooltip_node == Some(id) {
            self.tooltip_node = None;
            self.active_tooltip = None;
        }
        Ok(())
    }

    /// Makes a node a drag source carrying `payload` (`None` stops it).
    pub fn set_drag_source(&mut self, id: NodeId, payload: Option<DragPayload>) -> UiResult<()> {
        self.node_mut(id)?.drag_source = payload;
        Ok(())
    }

    /// Makes a node a drop target (`None` stops it).
    pub fn set_drop_target(&mut self, id: NodeId, target: Option<DropTarget>) -> UiResult<()> {
        self.node_mut(id)?.drop_target = target;
        Ok(())
    }

    /// The tooltip shown this frame, placed and kept inside the viewport.
    pub fn active_tooltip(&self) -> Option<&ActiveTooltip> {
        self.active_tooltip.as_ref()
    }

    /// The drag in progress.
    pub fn drag(&self) -> Option<&DragState> {
        self.drag.as_ref()
    }

    /// Ends a drag without a drop, as Escape does.
    pub fn cancel_drag(&mut self) -> Option<UiEvent> {
        self.drag_candidate = None;
        self.drag.take().map(|drag| UiEvent::DragCancelled {
            source: drag.source,
            payload: drag.payload,
        })
    }

    /// Opt-in integer pixel layout. With `Some(scale)` every length,
    /// padding, gap and text extent is resolved in whole logical pixels and
    /// multiplied by `scale`, which replaces the scale passed to
    /// [`Ui::update`] and [`Ui::layout`]. Layout rectangles are floored to
    /// the grid (centring and fill remainders round toward the top-left), and
    /// a panel's children are laid out from its floored rectangle. So every
    /// scale and window size produces the same positions within a panel and
    /// pixel-exact screenshots. Text measures are asked at logical font sizes and their
    /// extents rounded up to whole pixels. `None` returns to float layout.
    pub fn set_pixel_grid(&mut self, scale: Option<u32>) {
        self.pixel_grid = scale.filter(|scale| *scale > 0);
    }

    pub fn pixel_grid(&self) -> Option<u32> {
        self.pixel_grid
    }

    /// Rows of a [`Widget::VirtualList`] inside its visible area, as of the
    /// last layout. Build or draw content for these rows only.
    pub fn visible_rows(&self, id: NodeId) -> Option<std::ops::Range<usize>> {
        let node = self.nodes.get(&id)?;
        let Widget::VirtualList {
            rows, row_height, ..
        } = &node.widget
        else {
            return None;
        };
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let row = (row_height * self.scale).max(1e-3);
        let first = ((node.scroll.y / row).floor().max(0.0) as usize).min(*rows);
        let last =
            (((node.scroll.y + entry.rect.height) / row).ceil().max(0.0) as usize).min(*rows);
        Some(first..last.max(first))
    }

    /// Scrolls a [`Widget::VirtualList`] the least amount that shows `row`.
    pub fn scroll_to_row(&mut self, id: NodeId, row: usize) -> UiResult<()> {
        let height = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.rect.height);
        let scale = self.scale;
        let node = self.node_mut(id)?;
        let (rows, row_height) = match &node.widget {
            Widget::VirtualList {
                rows, row_height, ..
            } => (*rows, *row_height),
            _ => return Err(UiError::InvalidValue),
        };
        if rows == 0 {
            return Ok(());
        }
        let row = row.min(rows - 1);
        let row_px = row_height * scale;
        let top = row as f32 * row_px;
        let total = rows as f32 * row_px;
        // Before the first layout the height is unknown: put the row on top.
        let height = height.unwrap_or(row_px);
        if top < node.scroll.y {
            node.scroll.y = top;
        } else if top + row_px > node.scroll.y + height {
            node.scroll.y = top + row_px - height;
        }
        node.scroll.y = node.scroll.y.clamp(0.0, (total - height).max(0.0));
        Ok(())
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> UiResult<&mut UiNode> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)
    }

    pub(crate) fn reports_pointer(&self, id: NodeId) -> bool {
        self.nodes
            .get(&id)
            .is_some_and(|node| node.pointer_events || matches!(node.widget, Widget::Custom { .. }))
    }

    fn modal_allows(&self, id: NodeId) -> bool {
        self.modal
            .is_none_or(|modal| self.is_descendant_or_self(id, modal))
    }

    /// Topmost node under the pointer that takes part in pointer handling:
    /// focusable widgets, custom nodes, pointer-event nodes, tooltip owners
    /// and drag sources.
    pub(crate) fn pointer_target_at(&self, pointer: Vec2) -> Option<NodeId> {
        self.layout
            .iter()
            .rev()
            .find(|entry| {
                entry.clip.contains(pointer)
                    && entry.rect.contains(pointer)
                    && self.nodes.get(&entry.id).is_some_and(|node| {
                        node.visible
                            && node.enabled
                            && (node.widget.focusable()
                                || node.pointer_events
                                || node.tooltip.is_some()
                                || node.drag_source.is_some()
                                || matches!(node.widget, Widget::Custom { .. }))
                            && self.modal_allows(node.id)
                    })
            })
            .map(|entry| entry.id)
    }

    fn drop_target_at(&self, pointer: Vec2, payload: DragPayload) -> Option<NodeId> {
        self.layout
            .iter()
            .rev()
            .find(|entry| {
                entry.clip.contains(pointer)
                    && entry.rect.contains(pointer)
                    && self.nodes.get(&entry.id).is_some_and(|node| {
                        node.visible
                            && node.enabled
                            && node
                                .drop_target
                                .as_ref()
                                .is_some_and(|target| target.accepts(payload))
                            && self.modal_allows(node.id)
                    })
            })
            .map(|entry| entry.id)
    }

    fn entry_rect(&self, id: NodeId) -> Option<Rect> {
        self.layout
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.rect)
    }

    fn local(&self, id: NodeId, pointer: Vec2) -> Vec2 {
        self.entry_rect(id)
            .map_or(pointer, |rect| pointer - Vec2::new(rect.x, rect.y))
    }

    /// Hover enter/leave, wheel, press, drag and release events for
    /// pointer-event nodes, plus double-click counting for every target.
    pub(crate) fn pointer_interactions(&mut self, input: &UiInput, frame: &mut UiFrame) {
        let modifiers = input.active_modifiers();
        let pointer = input.pointer.filter(|pointer| pointer.finite());
        let target = pointer.and_then(|pointer| self.pointer_target_at(pointer));
        if target != self.pointer_hover {
            if let Some(old) = self.pointer_hover
                && self.reports_pointer(old)
            {
                frame.events.push(UiEvent::HoverLeave { id: old });
            }
            if let Some(new) = target
                && self.reports_pointer(new)
            {
                frame.events.push(UiEvent::HoverEnter { id: new });
            }
            self.pointer_hover = target;
        }
        if let (Some(pointer), Some(id)) = (pointer, target)
            && self.reports_pointer(id)
        {
            frame.consumed_pointer = true;
            if input.scroll.finite() && input.scroll != Vec2::ZERO {
                frame.consumed = true;
                frame.events.push(UiEvent::Scrolled {
                    id,
                    delta: input.scroll,
                    position: self.local(id, pointer),
                    modifiers,
                });
            }
        }
        for button in PointerButton::ALL {
            let state = input.button(button);
            let slot = button.index();
            if state.pressed
                && let (Some(pointer), Some(id)) = (pointer, target)
            {
                let clicks = self.count_click(id, button, pointer);
                let list = self.nodes.get(&id).is_some_and(|node| {
                    matches!(
                        node.widget,
                        Widget::List { .. } | Widget::VirtualList { .. }
                    )
                });
                if self.reports_pointer(id) {
                    frame.events.push(UiEvent::PointerPressed {
                        id,
                        button,
                        position: self.local(id, pointer),
                        modifiers,
                        clicks,
                    });
                    self.button_capture[slot] = Some((id, pointer));
                    frame.consumed = true;
                    frame.consumed_pointer = true;
                }
                if clicks == 2 && (list || self.reports_pointer(id)) {
                    frame.events.push(UiEvent::DoubleClicked {
                        id,
                        button,
                        position: self.local(id, pointer),
                        modifiers,
                    });
                    // The first click chose the row.
                    if button == PointerButton::Primary
                        && let Some(Widget::VirtualList {
                            action: Some(action),
                            selected: Some(row),
                            ..
                        }) = self.nodes.get(&id).map(|node| &node.widget)
                        && self.virtual_row_at(id, pointer) == Some(*row)
                    {
                        frame.events.push(UiEvent::Pressed(*action));
                    }
                }
                if self.drag.is_none()
                    && self
                        .nodes
                        .get(&id)
                        .is_some_and(|node| node.drag_source.is_some())
                {
                    self.drag_candidate = Some((id, button, pointer));
                }
            }
            if state.down
                && let (Some(pointer), Some((id, last))) = (pointer, self.button_capture[slot])
                && pointer != last
            {
                frame.events.push(UiEvent::Dragged {
                    id,
                    button,
                    position: self.local(id, pointer),
                    delta: pointer - last,
                    modifiers,
                });
                self.button_capture[slot] = Some((id, pointer));
                frame.consumed = true;
                frame.consumed_pointer = true;
            }
            if (state.released || !state.down)
                && let Some((id, last)) = self.button_capture[slot].take()
            {
                let position = pointer.unwrap_or(last);
                frame.events.push(UiEvent::PointerReleased {
                    id,
                    button,
                    position: self.local(id, position),
                    modifiers,
                    inside: pointer.is_some() && target == Some(id),
                });
                frame.consumed = true;
                frame.consumed_pointer = true;
            }
        }
    }

    fn count_click(&mut self, id: NodeId, button: PointerButton, pointer: Vec2) -> u32 {
        let limit = self.double_click.distance * self.scale;
        let clicks = match self.last_click {
            Some(last)
                if last.id == id
                    && last.button == button
                    && self.time - last.time <= f64::from(self.double_click.interval)
                    && (pointer.x - last.position.x).hypot(pointer.y - last.position.y)
                        <= limit =>
            {
                last.clicks + 1
            }
            _ => 1,
        };
        self.last_click = Some(ClickRecord {
            id,
            button,
            position: pointer,
            time: self.time,
            clicks,
        });
        clicks
    }

    /// Starts, updates and ends drags.
    pub(crate) fn drag_and_drop(&mut self, input: &UiInput, frame: &mut UiFrame) {
        let pointer = input.pointer.filter(|pointer| pointer.finite());
        if let Some((source, button, start)) = self.drag_candidate {
            let state = input.button(button);
            let payload = self.nodes.get(&source).and_then(|node| node.drag_source);
            match (payload, pointer) {
                (Some(payload), Some(pointer)) if state.down => {
                    let moved = (pointer.x - start.x).hypot(pointer.y - start.y);
                    if moved >= DRAG_THRESHOLD * self.scale {
                        self.drag_candidate = None;
                        // The press becomes a drag: built-in widgets must not
                        // also activate on release.
                        self.pointer_capture = None;
                        self.slider_drag = None;
                        self.text_drag = None;
                        self.drag = Some(DragState {
                            source,
                            payload,
                            button,
                            path: Vec::new(),
                            over: None,
                            pointer,
                        });
                        frame.events.push(UiEvent::DragStarted {
                            source,
                            payload,
                            button,
                        });
                    }
                }
                _ => self.drag_candidate = None,
            }
        }
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        frame.consumed = true;
        frame.consumed_pointer = true;
        if input.cancel || !self.nodes.contains_key(&drag.source) {
            frame.events.push(UiEvent::DragCancelled {
                source: drag.source,
                payload: drag.payload,
            });
            return;
        }
        if let Some(pointer) = pointer {
            drag.pointer = pointer;
        }
        let over = pointer.and_then(|pointer| self.drop_target_at(pointer, drag.payload));
        if over != drag.over {
            if let Some(old) = drag.over {
                frame.events.push(UiEvent::DragLeft {
                    target: old,
                    payload: drag.payload,
                });
            }
            if let Some(new) = over {
                frame.events.push(UiEvent::DragEntered {
                    target: new,
                    payload: drag.payload,
                });
                if !drag.path.contains(&new) {
                    drag.path.push(new);
                }
            }
            drag.over = over;
        }
        let state = input.button(drag.button);
        if state.released || !state.down {
            frame.events.push(UiEvent::Dropped {
                source: drag.source,
                target: drag.over,
                payload: drag.payload,
                button: drag.button,
                path: std::mem::take(&mut drag.path),
            });
            return;
        }
        self.drag = Some(drag);
    }

    /// Shows a node's tooltip after its delay, placed inside the viewport.
    pub(crate) fn update_tooltip(&mut self, input: &UiInput, measure: &dyn TextMeasure, dt: f32) {
        let pointer = input.pointer.filter(|pointer| pointer.finite());
        let busy = self.drag.is_some()
            || PointerButton::ALL
                .iter()
                .any(|button| input.button(*button).down);
        let hovered = if busy {
            None
        } else {
            pointer.and_then(|pointer| {
                self.pointer_target_at(pointer).filter(|id| {
                    self.nodes
                        .get(id)
                        .is_some_and(|node| node.tooltip.is_some())
                })
            })
        };
        let focused = self
            .focus
            .filter(|_| !busy && !self.pointer_active)
            .and_then(|id| Some((id, self.nodes.get(&id)?.tooltip.as_ref()?.on_focus?)));
        let shown = focused.map(|(id, _)| id).or(hovered);
        if shown != self.tooltip_node {
            self.tooltip_node = shown;
            self.tooltip_time = 0.0;
            self.active_tooltip = None;
        } else {
            self.tooltip_time += dt;
        }
        let Some(id) = shown else {
            self.active_tooltip = None;
            return;
        };
        let Some(tooltip) = self.nodes.get(&id).and_then(|node| node.tooltip.clone()) else {
            return;
        };
        if self.tooltip_time < tooltip.delay {
            return;
        }
        let Some(anchor) = self.entry_rect(id) else {
            return;
        };
        let scale = self.scale;
        let wrap = tooltip
            .max_width
            .filter(|width| width.is_finite() && *width > 0.0)
            .map_or(f32::INFINITY, |width| width * scale);
        let own = tooltip.size.filter(|size| size.finite());
        let size = own.map_or_else(
            || {
                let size = self.theme.size(TextStyle::Body) * scale;
                let layout = layout_rich(
                    &tooltip.content,
                    |text| self.resolve_text(text).to_owned(),
                    |run, look| measure.measure_look(run, TextStyle::Body, look, size).x,
                    &RichRoom::new(measure, TextStyle::Body, size, scale, wrap),
                );
                let padding = self.theme.padding * scale * 2.0;
                Vec2::new(layout.size.x + padding, layout.size.y + padding)
            },
            |own| Vec2::new(own.x.max(0.0) * scale, own.y.max(0.0) * scale),
        );
        let viewport = self.viewport;
        let (placement, at) = match (focused, pointer) {
            (None, Some(pointer)) => (tooltip.placement, pointer),
            // Beside a pointer that isn't there: that is its middle.
            (focused, _) => {
                let middle = Vec2::new(
                    anchor.x + anchor.width * 0.5,
                    anchor.y + anchor.height * 0.5,
                );
                (focused.map_or(tooltip.placement, |f| f.1), middle)
            }
        };
        let mut rect = placement.place(at, anchor, size, viewport, scale);
        if let Some(grid) = self.pixel_grid {
            let origin = Vec2::new(viewport.x, viewport.y);
            rect.x = snap(rect.x, origin.x, grid as f32);
            rect.y = snap(rect.y, origin.y, grid as f32);
        }
        self.active_tooltip = Some(ActiveTooltip {
            node: id,
            rect,
            content: tooltip.content,
            is_own: own.is_some(),
            wrap,
        });
    }

    /// Moves a focused virtual list's selection by `delta` rows (clamped) or
    /// to an end, emitting `Changed` and scrolling it into view.
    pub(crate) fn move_virtual_selection(
        &mut self,
        id: NodeId,
        target: VirtualMove,
        frame: &mut UiFrame,
    ) {
        let page = self
            .visible_rows(id)
            .map_or(1, |range| range.len().saturating_sub(1).max(1));
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let Widget::VirtualList { rows, selected, .. } = &mut node.widget else {
            return;
        };
        if *rows == 0 {
            return;
        }
        let current = selected.unwrap_or(0) as i64;
        let next = match target {
            VirtualMove::By(delta) if selected.is_none() => {
                if delta < 0 {
                    *rows as i64 - 1
                } else {
                    0
                }
            }
            VirtualMove::By(delta) => current + delta,
            VirtualMove::Page(pages) => current + pages * page as i64,
            VirtualMove::First => 0,
            VirtualMove::Last => *rows as i64 - 1,
        }
        .clamp(0, *rows as i64 - 1) as usize;
        if *selected != Some(next) {
            *selected = Some(next);
            frame.events.push(UiEvent::Changed {
                id,
                value: UiValue::UInt(next as u32),
            });
        }
        let _ = self.scroll_to_row(id, next);
    }

    /// Row under the pointer in a virtual list.
    pub(crate) fn virtual_row_at(&self, id: NodeId, pointer: Vec2) -> Option<usize> {
        let node = self.nodes.get(&id)?;
        let Widget::VirtualList {
            rows, row_height, ..
        } = &node.widget
        else {
            return None;
        };
        let rect = self.entry_rect(id)?;
        let row = row_height * self.scale;
        if row <= 0.0 || !rect.contains(pointer) {
            return None;
        }
        let index = ((pointer.y - rect.y + node.scroll.y) / row).floor();
        (index >= 0.0 && (index as usize) < *rows).then_some(index as usize)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum VirtualMove {
    By(i64),
    Page(i64),
    First,
    Last,
}
