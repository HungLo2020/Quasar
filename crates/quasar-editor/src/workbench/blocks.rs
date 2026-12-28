//! Blocks with wires between them in a plugin's panel ([`PanelItem::Blocks`]).
use super::timeline::{place, with};
use super::*;
use crate::plugin::{Blocks, PanelBlock};

/// The custom widget that the wires are painted in, behind the blocks.
pub(crate) const WIRES_KIND: u64 = 0x5749_5245; // "WIRE"

/// How high the name of a block and a line in it are, as the blocks have
/// their places without the view.
const TITLE: f32 = 21.0;
const LINE: f32 = 17.0;
/// How near the pointer has to be to a port, in units.
const NEAR: f32 = 11.0;
/// The room around all blocks.
const MARGIN: f32 = 14.0;
const PORT: f32 = 7.0;
/// How wide what stands beside the blocks is, at most.
const BESIDE: f32 = 300.0;
const ZOOMS: [f32; 2] = [0.4, 2.0];

/// Blocks on screen.
pub(super) struct Board {
    item: Blocks,
    /// The place in the upper left corner, and how large everything is.
    view: [f32; 2],
    zoom: f32,
    area: NodeId,
    /// The box that blocks are selected with, if there is one.
    band: Option<NodeId>,
}

/// One end of a wire: a block and its port.
type End = (String, String);

/// What the pointer does with the blocks since it was pressed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum BlockDrag {
    /// The view goes along, from where the pointer was last.
    Look {
        button: PointerButton,
        last: [f32; 2],
    },
    /// The selected blocks go along. `alone` is the one to select if it was
    /// a click.
    Shift {
        start: [f32; 2],
        by: [f32; 2],
        alone: Option<String>,
    },
    /// A wire with one loose end, at `to` in the area.
    Wire { wire: Loose, to: [f32; 2] },
    /// A box around blocks, in units of the area.
    Band {
        start: [f32; 2],
        to: [f32; 2],
        add: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Loose {
    /// From an output. It was taken `off` an input.
    From { from: End, off: Option<End> },
    /// To an input, from nothing yet.
    To(End),
}

/// What is under the pointer.
#[derive(Clone, Debug, PartialEq)]
enum Under {
    Input(End),
    Output(End),
    Block(String),
    Nothing,
}

/// A line that the host paints: points of the window and a color.
pub(crate) type Wire = (Vec<[f32; 2]>, crate::view::Rgba);

/// A curve that leaves `a` to the right and comes to `b` from the left.
fn curve(a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
    let far = ((b[0] - a[0]).abs() * 0.5).clamp(12.0, 90.0);
    let far = far.min(((b[0] - a[0]).hypot(b[1] - a[1])) * 0.5 + 4.0);
    let steps = 20;
    let point = |i: i32| {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let xs = [a[0], a[0] + far, b[0] - far, b[0]];
        let ys = [a[1], a[1], b[1], b[1]];
        let sum = |v: [f32; 4]| (0..4).map(|k| v[k] * weights[k]).sum::<f32>();
        [sum(xs), sum(ys)]
    };
    (0..=steps).map(point).collect()
}

/// The view of an area `size` units large that shows all blocks, as long as
/// they can be read.
fn all_of(blocks: &[PanelBlock], size: [f32; 2]) -> ([f32; 2], f32) {
    let mut ends = [[f32::MAX; 2], [f32::MIN; 2]];
    for block in blocks {
        for i in 0..2 {
            ends[0][i] = ends[0][i].min(block.at[i] - MARGIN);
            ends[1][i] = ends[1][i].max(block.at[i] + block.size[i] + MARGIN);
        }
    }
    if blocks.is_empty() {
        return ([0.0; 2], 1.0);
    }
    let fit = |i: usize| size[i] / (ends[1][i] - ends[0][i]);
    let zoom = fit(0).min(fit(1)).clamp(0.6, 1.0);
    // In the middle where there is room.
    let view = [0, 1].map(|i| {
        let spare = size[i] / zoom - (ends[1][i] - ends[0][i]);
        ends[0][i] - (spare / 2.0).max(0.0)
    });
    (view, zoom)
}

impl Board {
    /// A place among the blocks in the area.
    fn shown(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let ([vx, vy], zoom) = (self.view, self.zoom);
        [(x - vx) * zoom, (y - vy) * zoom]
    }

    /// The reverse of [`Self::shown`].
    fn meant(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let ([vx, vy], zoom) = (self.view, self.zoom);
        [x / zoom + vx, y / zoom + vy]
    }

    fn block(&self, name: &str) -> Option<&PanelBlock> {
        self.item.blocks.iter().find(|b| b.name == name)
    }

    fn port(block: &PanelBlock, index: usize, output: bool) -> [f32; 2] {
        let x = if output { block.size[0] } else { 0.0 };
        let y = TITLE + LINE * (index as f32 + 0.5);
        [block.at[0] + x, block.at[1] + y]
    }

    /// Where the port of an end is in the area.
    fn end(&self, (block, port): &End, output: bool) -> Option<[f32; 2]> {
        let block = self.block(block)?;
        let ports = if output {
            &block.outputs
        } else {
            &block.inputs
        };
        let index = ports.iter().position(|p| p.name == *port)?;
        Some(self.shown(Self::port(block, index, output)))
    }

    fn color(&self, (block, port): &End, output: bool) -> crate::view::Rgba {
        let block = self.block(block);
        let ports = block.map(|b| if output { &b.outputs } else { &b.inputs });
        let port = ports.and_then(|all| all.iter().find(|p| p.name == *port));
        port.map_or([170, 175, 185, 255], |p| p.color)
    }

    fn under(&self, p: [f32; 2]) -> Under {
        let mut nearest = (NEAR, Under::Nothing);
        for block in &self.item.blocks {
            for (ports, output) in [(&block.inputs, false), (&block.outputs, true)] {
                for (i, port) in ports.iter().enumerate() {
                    let at = self.shown(Self::port(block, i, output));
                    let far = (at[0] - p[0]).hypot(at[1] - p[1]);
                    if far < nearest.0 {
                        let end = (block.name.clone(), port.name.clone());
                        let under = if output {
                            Under::Output(end)
                        } else {
                            Under::Input(end)
                        };
                        nearest = (far, under);
                    }
                }
            }
        }
        if nearest.1 != Under::Nothing {
            return nearest.1;
        }
        let at = self.meant(p);
        let inside =
            |b: &&PanelBlock| (0..2).all(|i| (b.at[i]..=b.at[i] + b.size[i]).contains(&at[i]));
        // The last one lies on top.
        let block = self.item.blocks.iter().rfind(inside);
        block.map_or(Under::Nothing, |b| Under::Block(b.name.clone()))
    }

    /// The blocks that a box touches.
    fn within(&self, a: [f32; 2], b: [f32; 2]) -> Vec<&str> {
        let (a, b) = (self.meant(a), self.meant(b));
        let touches = |block: &&PanelBlock| {
            (0..2).all(|i| {
                let (low, high) = (a[i].min(b[i]), a[i].max(b[i]));
                block.at[i] <= high && block.at[i] + block.size[i] >= low
            })
        };
        let all = self.item.blocks.iter().filter(touches);
        all.map(|b| b.name.as_str()).collect()
    }
}

/// `noise`, or `cells.distance` of a block with more than one output.
fn output_name((block, port): &End) -> String {
    match port.is_empty() {
        true => block.clone(),
        false => format!("{block}.{port}"),
    }
}

fn color([r, g, b, a]: crate::view::Rgba) -> Color {
    Color::rgba(r, g, b, a)
}

/// Builds the blocks and, right of them, what `beside` adds.
pub(super) fn build(
    ui: &mut Ui,
    parent: NodeId,
    item: &Blocks,
    parts: &mut Parts,
    row: f32,
    beside: &mut dyn FnMut(&mut Ui, NodeId, &mut Parts),
) {
    let whole = add(ui, parent, hstack(6.0, Edges::ZERO), LayoutItem::fill());
    let left = add(ui, whole, layers(), LayoutItem::fill());
    let theme = ui.theme().clone();
    let _ = ui.set_style(left, Some(NodeStyle::filled(theme.background)));
    let wires = Widget::Custom {
        kind: WIRES_KIND,
        size: Vec2::new(64.0, 64.0),
        focusable: false,
    };
    let area = add(ui, left, wires, LayoutItem::fill());
    parts.named.push(("blocks".into(), area));
    let width = BESIDE.min(parts.width * 0.45);
    let size = [parts.width - width - 6.0, parts.height - row - 6.0];
    let (view, zoom) = item.view.unwrap_or_else(|| all_of(&item.blocks, size));
    let board = Board {
        item: item.clone(),
        view,
        zoom,
        area,
        band: None,
    };
    for block in &item.blocks {
        build_block(ui, left, &board, block, parts, &theme);
    }
    parts.board = Some(board);
    let side = LayoutItem::size(Length::Fixed(width), Length::Fill);
    let side = add(ui, whole, vstack(0.0, Edges::ZERO), side);
    let scroll = panels::scroll_panel(ui, side, "scroll:beside blocks");
    beside(ui, scroll, parts);
}

fn build_block(
    ui: &mut Ui,
    left: NodeId,
    board: &Board,
    block: &PanelBlock,
    parts: &mut Parts,
    theme: &Theme,
) {
    let zoom = board.zoom;
    let filled = |ui: &mut Ui, at: NodeId, item: LayoutItem, color: Color, radius: f32| {
        let node = add(ui, at, layers(), item);
        let _ = ui.set_style(node, Some(NodeStyle::filled(color).with_radius(radius)));
        node
    };
    let text = |ui: &mut Ui, at: NodeId, text: &str, item: LayoutItem, size: f32| {
        let widget = Widget::Label {
            text: UiText::literal(text),
            style: TextStyle::Small,
            wrap: quasar_ui::LabelWrap::Shorten { lines: 1 },
            max_width: None,
        };
        let node = add(ui, at, widget, item);
        // Whole sizes, so that zooming needs few pictures of letters.
        let _ = ui.set_text_size(node, Some((size * zoom).round().max(5.0)));
        node
    };
    let [x, y] = board.shown(block.at);
    let [w, h] = block.size.map(|v| v * zoom);
    let border = if block.on { 2.0 } else { 1.0 };
    let edge = match (block.on, block.wrong) {
        (true, _) => theme.accent,
        (_, true) => theme.danger,
        _ => theme.dim_text.with_alpha(90),
    };
    let around = place(x - border, y - border, w + 2.0 * border, h + 2.0 * border);
    let around = filled(ui, left, around, edge, 5.0);
    parts.named.push((format!("block:{}", block.name), around));
    let body = place(border, border, w, h);
    let body = filled(ui, around, body, theme.panel, 4.0);
    let head = if block.wrong {
        theme.danger.lerp(Color::BLACK, 0.3)
    } else {
        color(block.color)
    };
    let title = filled(
        ui,
        body,
        place(0.0, 0.0, w, (TITLE - 3.0) * zoom),
        head,
        4.0,
    );
    let at = place(
        6.0 * zoom,
        2.0 * zoom,
        w - 10.0 * zoom,
        (TITLE - 5.0) * zoom,
    );
    let name = text(ui, title, &block.title, at, 11.0);
    let _ = ui.set_text_color(name, Some(Color::WHITE));
    let several = block.outputs.len() > 1;
    let half = if block.outputs.is_empty() {
        w
    } else {
        w * 0.64
    };
    for (ports, output) in [(&block.inputs, false), (&block.outputs, true)] {
        for (i, port) in ports.iter().enumerate() {
            let top = (TITLE + LINE * i as f32) * zoom;
            let item = |x: f32, w: f32| place(x, top + zoom, w.max(1.0), (LINE - 2.0) * zoom);
            if output {
                if several {
                    text(
                        ui,
                        body,
                        &port.label,
                        item(half + 2.0 * zoom, w - half - 10.0 * zoom),
                        10.0,
                    );
                }
            } else {
                let wide = half - 8.0 * zoom;
                // The note goes behind the name, as far as there is room.
                let label = match port.note.is_empty() {
                    true => port.label.clone(),
                    false => format!("{}  {}", port.label, port.note),
                };
                text(ui, body, &label, item(8.0 * zoom, wide), 10.0);
            }
            let [px, py] = board.shown(Board::port(block, i, output));
            let size = PORT * zoom.max(0.7);
            let dot = place(px - size / 2.0, py - size / 2.0, size, size);
            let dot = filled(ui, left, dot, color(port.color), size / 2.0);
            let side = if output { "output" } else { "input" };
            let name = format!("{side}:{}.{}", block.name, port.name);
            parts
                .named
                .push((name.trim_end_matches('.').to_owned(), dot));
        }
    }
}

impl Workbench {
    /// The wires between the blocks of the panel, in window coordinates, for
    /// the main window or the floating one `float`.
    pub(crate) fn wires(&self, float: Option<u32>) -> Vec<Wire> {
        let (parts, ui) = match float {
            None => (&self.parts, &self.ui),
            Some(id) => match self.floats.iter().find(|f| f.id == id) {
                Some(f) => (&f.parts, &f.ui),
                None => return Vec::new(),
            },
        };
        let Some(board) = &parts.board else {
            return Vec::new();
        };
        let entries = ui.layout_entries();
        let Some(area) = entries.iter().find(|e| e.id == board.area) else {
            return Vec::new();
        };
        let (rect, scale) = (area.rect, self.scale);
        let on_screen = |[x, y]: [f32; 2]| [rect.x + x * scale, rect.y + y * scale];
        let line = |a, b, color| Some((curve(on_screen(a), on_screen(b)), color));
        // The one that is held is drawn to the pointer instead.
        let held = match (&self.drag, self.current_float == float) {
            (Some(Drag::Blocks(BlockDrag::Wire { wire, to })), true) => Some((wire, *to)),
            _ => None,
        };
        let off = held.and_then(|(wire, _)| match wire {
            Loose::From { off, .. } => off.as_ref(),
            Loose::To(_) => None,
        });
        let wires = board.item.wires.iter().filter(|w| Some(&w.to) != off);
        let wires = wires.filter_map(|w| {
            let color = board.color(&w.from, true);
            line(board.end(&w.from, true)?, board.end(&w.to, false)?, color)
        });
        let loose = held.and_then(|(wire, to)| match wire {
            Loose::From { from, .. } => line(board.end(from, true)?, to, board.color(from, true)),
            Loose::To(end) => line(to, board.end(end, false)?, board.color(end, false)),
        });
        wires.chain(loose).collect()
    }

    /// Whether the event was one among blocks.
    pub(super) fn blocks_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        let Some(board) = &self.parts.board else {
            return false;
        };
        match event {
            UiEvent::PointerPressed {
                id,
                button,
                position,
                modifiers,
                ..
            } if *id == board.area => {
                let at = [position.x / self.scale, position.y / self.scale];
                let more = modifiers.shift || modifiers.control;
                self.at_blocks = true;
                match button {
                    PointerButton::Primary => self.press_blocks(editor, at, more),
                    button => {
                        let (button, last) = (*button, at);
                        self.drag = Some(Drag::Blocks(BlockDrag::Look { button, last }));
                    }
                }
                true
            }
            UiEvent::DoubleClicked {
                id,
                position,
                button: PointerButton::Primary,
                ..
            } if *id == board.area => {
                let at = [position.x / self.scale, position.y / self.scale];
                if board.under(at) == Under::Nothing {
                    self.drag = None;
                    self.add_block(editor, at, None);
                }
                true
            }
            UiEvent::Scrolled {
                id,
                delta,
                position,
                ..
            } if *id == board.area && delta.y != 0.0 => {
                let at = [position.x / self.scale, position.y / self.scale];
                // What is under the pointer stays there.
                let [x, y] = board.meant(at);
                let zoom = board.zoom * 1.15f32.powf(delta.y);
                let zoom = zoom.clamp(ZOOMS[0], ZOOMS[1]);
                let view = [x - at[0] / zoom, y - at[1] / zoom];
                let args = json!({"at": view, "zoom": zoom});
                let request = with(&board.item.look, args);
                let _ = editor.run_quietly(&request);
                true
            }
            _ => false,
        }
    }

    /// Opens the form for a new block at `at` in the area, linked to `from`.
    fn add_block(&mut self, editor: &mut Editor, at: [f32; 2], from: Option<&End>) {
        let Some(board) = &self.parts.board else {
            return;
        };
        let look = with(&board.item.look, json!({"place": board.meant(at)}));
        let from = from.map(output_name);
        let request = with(&board.item.add, json!({ "from": from }));
        let _ = editor.run_quietly(&look);
        self.run(editor, Command::Ask(request));
    }

    fn press_blocks(&mut self, editor: &mut Editor, at: [f32; 2], more: bool) {
        let Some(board) = &self.parts.board else {
            return;
        };
        if board.item.view.is_none() {
            // It stays while blocks are moved.
            let args = json!({"at": board.view, "zoom": board.zoom});
            let _ = editor.run_quietly(&with(&board.item.look, args));
        }
        let wire = |wire| Some(Drag::Blocks(BlockDrag::Wire { wire, to: at }));
        match board.under(at) {
            Under::Output(from) => self.drag = wire(Loose::From { from, off: None }),
            Under::Input(to) => {
                let held = board.item.wires.iter().find(|w| w.to == to);
                self.drag = wire(match held {
                    Some(held) => Loose::From {
                        from: held.from.clone(),
                        off: Some(to),
                    },
                    None => Loose::To(to),
                });
            }
            Under::Block(name) => {
                let block = board.block(&name);
                let (on, moves) = block.map_or((false, false), |b| (b.on, b.moves));
                let select = json!({"nodes": [name], "add": more});
                let select = with(&board.item.select, select);
                if !on || more {
                    self.perform(editor, select);
                }
                if moves && !(on && more) {
                    self.drag = Some(Drag::Blocks(BlockDrag::Shift {
                        start: at,
                        by: [0.0; 2],
                        alone: (on && !more).then_some(name),
                    }));
                }
            }
            Under::Nothing => {
                self.drag = Some(Drag::Blocks(BlockDrag::Band {
                    start: at,
                    to: at,
                    add: more,
                }));
            }
        }
    }

    pub(super) fn continue_blocks(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        drag: BlockDrag,
    ) {
        let area = (self.parts.board.as_ref()).and_then(|b| self.node_rect(b.area));
        let (Some(area), Some(board)) = (area, &self.parts.board) else {
            self.drag = None;
            return;
        };
        let at = [(p[0] - area.x) / self.scale, (p[1] - area.y) / self.scale];
        let down = input.primary_down;
        let zoom = board.zoom;
        match drag {
            BlockDrag::Look { button, last } => {
                if !input.button(button).down {
                    self.drag = None;
                } else if at != last {
                    let [x, y] = board.view;
                    let view = [x - (at[0] - last[0]) / zoom, y - (at[1] - last[1]) / zoom];
                    let request = with(&board.item.look, json!({"at": view, "zoom": zoom}));
                    let _ = editor.run_quietly(&request);
                    let last = at;
                    self.drag = Some(Drag::Blocks(BlockDrag::Look { button, last }));
                }
            }
            BlockDrag::Shift { start, by, alone } => {
                let far = (at[0] - start[0]).hypot(at[1] - start[1]);
                let to = [0, 1].map(|i| ((at[i] - start[i]) / zoom).round());
                // A press that shakes a little moves nothing.
                let to = if by == [0.0; 2] && far < 3.0 { by } else { to };
                let request = with(&board.item.shift, json!({ "by": to }));
                let select = alone.as_ref();
                let select =
                    select.map(|name| with(&board.item.select, json!({ "nodes": [name] })));
                if !down {
                    self.drag = None;
                    if to != [0.0; 2] {
                        self.perform(editor, request);
                    } else if let Some(select) = select {
                        self.perform(editor, select);
                    }
                    self.generation += 1;
                } else if to != by {
                    if let Err(e) = editor.try_out(Some(&request)) {
                        self.status = e;
                    }
                    self.generation += 1;
                    let by = to;
                    self.drag = Some(Drag::Blocks(BlockDrag::Shift { start, by, alone }));
                }
            }
            BlockDrag::Wire { wire, to } => {
                if down {
                    if to != at {
                        self.drag = Some(Drag::Blocks(BlockDrag::Wire { wire, to: at }));
                    }
                    return;
                }
                self.drag = None;
                self.generation += 1;
                let under = board.under(at);
                let (from, to, off) = match (wire, under) {
                    // Back where it was.
                    (Loose::From { off: Some(off), .. }, Under::Input(to)) if off == to => return,
                    (Loose::From { from, off }, Under::Input(to)) => (from, to, off),
                    (Loose::To(to), Under::Output(from)) => (from, to, None),
                    (
                        Loose::From {
                            off: Some((node, input)),
                            ..
                        },
                        _,
                    ) => {
                        let args = json!({"node": node, "input": input});
                        let request = with(&board.item.unlink, args);
                        self.perform(editor, request);
                        return;
                    }
                    (Loose::From { from, off: None }, Under::Nothing) => {
                        self.add_block(editor, at, Some(&from));
                        return;
                    }
                    _ => return,
                };
                let off = off.map(|(node, input)| format!("{node}.{input}"));
                let args = json!({
                    "from": output_name(&from), "node": to.0, "input": to.1, "off": off,
                });
                let request = with(&board.item.link, args);
                self.perform(editor, request);
            }
            BlockDrag::Band { start, to, add } => {
                if !down {
                    self.drag = None;
                    let nodes = board.within(start, at);
                    let none = board.item.blocks.iter().all(|b| !b.on);
                    if !(nodes.is_empty() && (none || add)) {
                        let args = json!({"nodes": nodes, "add": add});
                        let request = with(&board.item.select, args);
                        self.perform(editor, request);
                    }
                    self.generation += 1;
                } else if to != at {
                    let to = at;
                    self.drag = Some(Drag::Blocks(BlockDrag::Band { start, to, add }));
                    self.draw_block_band(start, at);
                }
            }
        }
    }

    fn draw_block_band(&mut self, a: [f32; 2], b: [f32; 2]) {
        let Some(board) = &mut self.parts.board else {
            return;
        };
        let item = place(
            a[0].min(b[0]),
            a[1].min(b[1]),
            (a[0] - b[0]).abs(),
            (a[1] - b[1]).abs(),
        );
        if let Some(band) = board.band {
            let _ = self.ui.set_layout_item(band, item);
            return;
        }
        let accent = self.ui.theme().accent;
        let parent = self.ui.node(board.area).and_then(|n| n.parent);
        let Some(parent) = parent else {
            return;
        };
        let band = add(&mut self.ui, parent, layers(), item);
        let style = NodeStyle::filled(accent.with_alpha(50));
        let _ = self.ui.set_style(band, Some(style));
        board.band = Some(band);
    }

    /// A key that is about the blocks, while they are what was pressed last.
    pub(super) fn blocks_chord(&mut self, editor: &mut Editor, chord: &str) -> bool {
        let Some(board) = self.parts.board.as_ref().filter(|_| self.at_blocks) else {
            return false;
        };
        let item = &board.item;
        let request = match chord {
            "delete" | "backspace" => item.remove.clone(),
            "ctrl+d" => item.duplicate.clone(),
            "ctrl+a" => {
                let all: Vec<_> = item.blocks.iter().map(|b| &b.name).collect();
                with(&item.select, json!({ "nodes": all }))
            }
            "escape" => with(&item.select, json!({ "nodes": [] })),
            _ => return false,
        };
        self.perform(editor, request);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_blocks_fit_the_view() {
        let block = |at| PanelBlock {
            at,
            size: [150.0, 60.0],
            ..PanelBlock::default()
        };
        let blocks = [block([100.0, 0.0]), block([900.0, 300.0])];
        let (view, zoom) = all_of(&blocks, [800.0, 400.0]);
        let board = |p: [f32; 2]| [0, 1].map(|i| (p[i] - view[i]) * zoom);
        assert!(zoom < 1.0 && board([100.0, 0.0]).iter().all(|v| *v > 0.0));
        let [x, y] = board([1050.0, 360.0]);
        assert!(x < 800.0 && y < 400.0);
        // One alone is in the middle, not larger than it is.
        assert_eq!(all_of(&blocks[..1], [250.0, 160.0]), ([50.0, -50.0], 1.0));
    }

    #[test]
    fn a_wire_ends_at_both_ports() {
        for (a, b) in [([0.0, 0.0], [100.0, 40.0]), ([50.0, 9.0], [-80.0, 9.0])] {
            let line = curve(a, b);
            assert_eq!((line[0], *line.last().unwrap()), (a, b));
            assert!(line[1][0] > a[0], "it leaves to the right");
        }
    }
}
