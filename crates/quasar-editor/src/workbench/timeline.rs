//! Rows of keys in a plugin's panel ([`PanelItem::Timeline`]).
use super::*;
use crate::plugin::Timeline;

/// How wide the names of the rows are, at most.
const NAMES: f32 = 250.0;
/// Room before the first and after the last moment.
const EDGE: f32 = 10.0;
/// How high the band with the times is.
const RULER: f32 = 18.0;
const ROW: f32 = 18.0;
const KEY: f32 = 9.0;
/// How high the curves of the chosen row are.
const GRAPH: f32 = 72.0;
/// How near the pointer has to be to something, in units.
const NEAR: f32 = 6.0;

/// A timeline on screen.
pub(super) struct Lanes {
    item: Timeline,
    /// Where the keys are, right of the names.
    area: NodeId,
    playhead: NodeId,
    /// The width of `area` in units.
    width: f32,
    /// The box that keys are selected with, if there is one.
    band: Option<NodeId>,
}

/// What the pointer does in a timeline since it was pressed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum KeyDrag {
    /// The playhead goes along.
    Seek,
    /// The selected keys go along, from this time on; `alone` is the one to
    /// select if it was a click.
    Keys {
        from: f32,
        by: f32,
        alone: Option<(String, f32)>,
    },
    /// A marker, from its time.
    Mark { name: String, was: f32, time: f32 },
    /// A box around keys, in units of the area.
    Band {
        start: [f32; 2],
        to: [f32; 2],
        add: bool,
    },
}

/// Round numbers that are at least `least` apart.
fn step(least: f32) -> f32 {
    let ten = 10f32.powf(least.max(1e-6).log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].map(|s| s * ten);
    steps
        .into_iter()
        .find(|s| *s >= least * 0.999)
        .unwrap_or(ten * 10.0)
}

fn seconds(time: f32, step: f32) -> String {
    let digits = (-step.log10().floor()).max(0.0) as usize;
    format!("{time:.digits$}")
}

impl Lanes {
    fn span(&self) -> f32 {
        (self.item.view[1] - self.item.view[0]).max(1e-3)
    }

    fn x(&self, time: f32) -> f32 {
        EDGE + (time - self.item.view[0]) / self.span() * (self.width - 2.0 * EDGE)
    }

    fn time(&self, x: f32) -> f32 {
        self.item.view[0] + (x - EDGE) / (self.width - 2.0 * EDGE) * self.span()
    }

    /// Times that keys and the playhead keep to.
    fn grid(&self) -> f32 {
        step(self.span() / self.width * 4.0).max(0.001)
    }

    fn snap(&self, time: f32) -> f32 {
        let grid = self.grid();
        ((time / grid).round() * grid).clamp(0.0, f32::MAX)
    }

    /// The same, or the nearest key.
    fn snap_to_keys(&self, time: f32) -> f32 {
        let near = self.span() / self.width * NEAR;
        let keys = self.item.rows.iter().flat_map(|r| &r.keys).map(|k| k.0);
        let marks = self.item.marks.iter().map(|m| m.0);
        let nearest = keys
            .chain(marks)
            .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()));
        match nearest {
            Some(key) if (key - time).abs() <= near => key,
            _ => self.snap(time),
        }
    }

    /// Whether a time is between the edges.
    fn shows(&self, time: f32) -> bool {
        (0.0..=self.width).contains(&self.x(time))
    }

    fn playhead_item(&self) -> LayoutItem {
        let x = self.x(self.item.clock.time(self.item.length));
        place(x - 0.75, 0.0, 1.5, height(&self.item))
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let row = ((y - RULER) / ROW).floor();
        (row >= 0.0 && (row as usize) < self.item.rows.len()).then_some(row as usize)
    }

    fn key_at(&self, [x, y]: [f32; 2]) -> Option<(usize, f32, bool)> {
        let row = self.row_at(y)?;
        let keys = self.item.rows[row].keys.iter();
        let (time, on) = *keys.min_by(|a, b| {
            let far = |k: &(f32, bool)| (self.x(k.0) - x).abs();
            far(a).total_cmp(&far(b))
        })?;
        ((self.x(time) - x).abs() <= NEAR).then_some((row, time, on))
    }

    /// The keys inside a box.
    fn keys_in(&self, a: [f32; 2], b: [f32; 2]) -> Vec<Value> {
        let [low, high] = [
            [a[0].min(b[0]), a[1].min(b[1])],
            [a[0].max(b[0]), a[1].max(b[1])],
        ];
        let mut out = Vec::new();
        for (i, row) in self.item.rows.iter().enumerate() {
            let y = RULER + ROW * (i as f32 + 0.5);
            if y < low[1] || y > high[1] {
                continue;
            }
            for (time, _) in &row.keys {
                if (low[0]..=high[0]).contains(&self.x(*time)) {
                    out.push(json!([row.name, time]));
                }
            }
        }
        out
    }
}

pub(super) fn with(request: &ActionRequest, args: Value) -> ActionRequest {
    let mut request = request.clone();
    if let (Some(all), Value::Object(args)) = (request.args.as_object_mut(), args) {
        all.extend(args);
    }
    request
}

pub(super) fn place(x: f32, y: f32, w: f32, h: f32) -> LayoutItem {
    fixed(w, h).with_offset(Vec2::new(x, y))
}

/// How high the timeline is.
pub(super) fn height(item: &Timeline) -> f32 {
    let graph = if item.graph.is_empty() { 0.0 } else { GRAPH };
    RULER + ROW * item.rows.len().max(1) as f32 + graph + 4.0
}

/// Builds a timeline that is `width` units wide.
pub(super) fn build(
    ui: &mut Ui,
    parent: NodeId,
    item: &Timeline,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    width: f32,
) {
    let theme = ui.theme().clone();
    let height = height(item);
    let names = NAMES.min(width * 0.4);
    let whole = add(
        ui,
        parent,
        layers(),
        LayoutItem::size(Length::Fill, Length::Fixed(height)),
    );
    let block = |ui: &mut Ui, at: NodeId, item: LayoutItem, color: Color, radius: f32| {
        let node = add(ui, at, layers(), item);
        let _ = ui.set_style(node, Some(NodeStyle::filled(color).with_radius(radius)));
        node
    };
    let area_width = (width - names).max(60.0);
    let mut lanes = Lanes {
        item: item.clone(),
        area: whole,
        playhead: whole,
        width: area_width,
        band: None,
    };
    for (i, row) in item.rows.iter().enumerate() {
        let y = RULER + ROW * i as f32;
        if row.on {
            block(ui, whole, place(0.0, y, width, ROW), theme.selection, 0.0);
        } else if i % 2 == 0 {
            block(ui, whole, place(0.0, y, width, ROW), theme.panel_alt, 0.0);
        }
        let select = json!({"track": if row.on { "" } else { row.name.as_str() }});
        let a = cmd(parts, Command::Act(with(&item.select, select)));
        let b = add(ui, whole, button("", a), place(0.0, y, names, ROW));
        flat_button(ui, b);
        let _ = ui.set_access_name(b, Some(row.name.clone()));
        parts.named.push((format!("track:{}", row.name), b));
        let short = |text: &str, style: TextStyle| Widget::Label {
            text: UiText::literal(text),
            style,
            wrap: quasar_ui::LabelWrap::Shorten { lines: 1 },
            max_width: None,
        };
        let note = (names * 0.36).min(84.0);
        let name = add(
            ui,
            whole,
            short(&row.label, TextStyle::Small),
            place(4.0, y + 1.0, names - note - 10.0, ROW - 2.0),
        );
        let value = add(
            ui,
            whole,
            short(&row.note, TextStyle::Dim),
            place(names - note, y + 1.0, note, ROW - 2.0),
        );
        if row.wrong {
            for node in [name, value] {
                let _ = ui.set_text_color(node, Some(theme.danger));
            }
        }
    }
    if item.rows.is_empty() {
        let text = "No tracks yet: + Track, or Record and change something";
        add(
            ui,
            whole,
            label(text, TextStyle::Dim),
            place(4.0, RULER + 1.0, width, ROW),
        );
    }
    let area = add(ui, whole, layers(), place(names, 0.0, area_width, height));
    let _ = ui.set_pointer_events(area, true);
    let _ = ui.set_style(area, Some(NodeStyle::transparent()));
    lanes.area = area;
    block(
        ui,
        area,
        place(0.0, 0.0, area_width, RULER - 2.0),
        theme.button,
        0.0,
    );
    // Times, about a hundred units apart, with smaller lines between.
    let every = step(lanes.span() / area_width * 70.0);
    let line = theme.dim_text.with_alpha(70);
    let first = (item.view[0] / every).ceil() as i64;
    let last = (item.view[1] / every).floor() as i64;
    for n in first..=last.min(first + 60) {
        let time = n as f32 * every;
        let x = lanes.x(time);
        block(ui, area, place(x, 0.0, 1.0, height), line, 0.0);
        add(
            ui,
            area,
            label(&seconds(time, every), TextStyle::Small),
            place(x + 3.0, 0.0, 60.0, RULER - 2.0),
        );
    }
    // Where the clip ends.
    let end = lanes.x(item.length);
    if end < area_width {
        let shade = theme.background.with_alpha(150);
        let rest = place(end + 1.0, RULER, area_width - end, height - RULER);
        block(ui, area, rest, shade, 0.0);
    }
    for (time, name) in &item.marks {
        let x = lanes.x(*time);
        if !(0.0..=area_width).contains(&x) {
            continue;
        }
        let color = Color::rgba(240, 190, 70, 255);
        block(
            ui,
            area,
            place(x, 0.0, 1.0, height),
            color.with_alpha(110),
            0.0,
        );
        let flag = place(x - 3.0, RULER - 9.0, 7.0, 7.0);
        let flag = block(ui, area, flag, color, 1.0);
        parts.named.push((format!("marker:{name}@{time}"), flag));
        let text = add(
            ui,
            area,
            label(name, TextStyle::Small),
            place(x + 6.0, RULER - 3.0, 90.0, ROW - 2.0),
        );
        let _ = ui.set_text_color(text, Some(color));
    }
    for (i, row) in item.rows.iter().enumerate() {
        let y = RULER + ROW * (i as f32 + 0.5);
        for pair in row.keys.windows(2) {
            let (a, b) = (lanes.x(pair[0].0), lanes.x(pair[1].0));
            let color = theme.dim_text.with_alpha(110);
            block(ui, area, place(a, y - 1.0, b - a, 2.0), color, 0.0);
        }
        for (time, on) in &row.keys {
            let x = lanes.x(*time);
            if !(-KEY..=area_width + KEY).contains(&x) {
                continue;
            }
            let color = if *on { theme.accent } else { theme.text };
            let size = if *on { KEY + 2.0 } else { KEY };
            let spot = place(x - size / 2.0, y - size / 2.0, size, size);
            // Square where the value jumps.
            let radius = if row.steps { 1.0 } else { size / 2.0 };
            let key = block(ui, area, spot, color, radius);
            parts.named.push((format!("key:{}@{time}", row.name), key));
        }
    }
    if !item.graph.is_empty() {
        let top = RULER + ROW * item.rows.len() as f32 + 4.0;
        graph(ui, area, &lanes, top, &block);
    }
    let playhead = lanes.playhead_item();
    let shown = lanes.shows(item.clock.time(item.length));
    lanes.playhead = block(ui, area, playhead, theme.danger, 0.0);
    let _ = ui.set_visible(lanes.playhead, shown);
    parts.named.push(("timeline".into(), area));
    parts.lanes = Some(lanes);
}

/// The curves of the chosen row, from its lowest to its highest number.
fn graph(
    ui: &mut Ui,
    area: NodeId,
    lanes: &Lanes,
    top: f32,
    block: &dyn Fn(&mut Ui, NodeId, LayoutItem, Color, f32) -> NodeId,
) {
    let all = || lanes.item.graph.iter().flatten().copied();
    let (low, high) = (
        all().fold(f32::INFINITY, f32::min),
        all().fold(f32::NEG_INFINITY, f32::max),
    );
    let room = GRAPH - 14.0;
    let y = |v: f32| match high - low {
        d if d > 1e-6 => top + 6.0 + (high - v) / d * room,
        _ => top + 6.0 + room / 2.0,
    };
    let colors = [
        [235, 95, 95],
        [120, 205, 100],
        [95, 150, 245],
        [200, 200, 200],
    ];
    let inside = lanes.width - 2.0 * EDGE;
    for (line, [r, g, b]) in lanes.item.graph.iter().zip(colors) {
        let wide = inside / (line.len() - 1).max(1) as f32;
        for (i, pair) in line.windows(2).enumerate() {
            let (a, b_) = (y(pair[0]), y(pair[1]));
            let x = EDGE + wide * i as f32;
            let item = place(x, a.min(b_) - 0.75, wide + 0.5, (a - b_).abs() + 1.5);
            block(ui, area, item, Color::rgba(r, g, b, 230), 0.0);
        }
    }
    for (value, at) in [(high, top - 1.0), (low, top + GRAPH - 17.0)] {
        let text = label(&format!("{value:.2}"), TextStyle::Dim);
        add(ui, area, text, place(lanes.width - 44.0, at, 44.0, 14.0));
    }
}

impl Workbench {
    /// Puts the playhead where the clip is.
    pub(super) fn move_playhead(&mut self) {
        let Some(lanes) = &self.parts.lanes else {
            return;
        };
        let shown = lanes.shows(lanes.item.clock.time(lanes.item.length));
        let _ = self.ui.set_visible(lanes.playhead, shown);
        let item = lanes.playhead_item();
        if self.ui.node(lanes.playhead).is_some_and(|n| n.item != item) {
            let _ = self.ui.set_layout_item(lanes.playhead, item);
        }
    }

    /// The pointer in units of the keys' area.
    fn in_lanes(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let area = self.node_rect(self.parts.lanes.as_ref()?.area)?;
        Some([(p[0] - area.x) / self.scale, (p[1] - area.y) / self.scale])
    }

    /// Whether the event was one in a timeline.
    pub(super) fn lanes_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        let Some(lanes) = &self.parts.lanes else {
            return false;
        };
        match event {
            UiEvent::PointerPressed {
                id,
                button: PointerButton::Primary,
                position,
                modifiers,
                ..
            } if *id == lanes.area => {
                let at = [position.x / self.scale, position.y / self.scale];
                let more = modifiers.shift || modifiers.control;
                self.press_lanes(editor, at, more);
                true
            }
            UiEvent::DoubleClicked { id, position, .. } if *id == lanes.area => {
                let at = [position.x / self.scale, position.y / self.scale];
                if let Some(row) = lanes.row_at(at[1])
                    && lanes.key_at(at).is_none()
                {
                    let time = lanes.snap(lanes.time(at[0]));
                    let key = json!({"track": lanes.item.rows[row].name, "time": time});
                    let request = with(&lanes.item.add, key);
                    self.drag = None;
                    self.perform(editor, request);
                }
                true
            }
            UiEvent::Scrolled {
                id,
                delta,
                position,
                modifiers,
            } if *id == lanes.area
                && (modifiers.control || position.y < RULER * self.scale)
                && delta.y != 0.0 =>
            {
                let time = lanes.time(position.x / self.scale);
                let factor = 0.8f32.powf(delta.y);
                let [from, to] = lanes.item.view.map(|t| time + (t - time) * factor);
                let from = from.max(0.0);
                let all = from <= 0.0 && to >= lanes.item.length;
                let args = match all || to - from < 0.02 {
                    true if all => json!({}),
                    true => return true,
                    false => {
                        json!({"from": from, "to": to.min(lanes.item.length.max(from + 0.02))})
                    }
                };
                let request = with(&lanes.item.zoom, args);
                let _ = editor.run_quietly(&request);
                true
            }
            _ => false,
        }
    }

    fn press_lanes(&mut self, editor: &mut Editor, at: [f32; 2], more: bool) {
        let Some(lanes) = &self.parts.lanes else {
            return;
        };
        let time = lanes.time(at[0]);
        let marks = lanes.item.marks.iter();
        let mut marks = marks.filter(|(t, _)| (lanes.x(*t) - at[0]).abs() <= NEAR);
        if at[1] < RULER {
            let mark = marks.next().filter(|_| at[1] > RULER - 12.0).cloned();
            self.drag = Some(Drag::Keys(match mark {
                Some((was, name)) => KeyDrag::Mark {
                    name,
                    was,
                    time: was,
                },
                None => {
                    let request = json!({"time": lanes.snap_to_keys(time)});
                    let request = with(&lanes.item.seek, request);
                    let _ = editor.run_quietly(&request);
                    KeyDrag::Seek
                }
            }));
            return;
        }
        let Some((row, key, on)) = lanes.key_at(at) else {
            self.drag = Some(Drag::Keys(KeyDrag::Band {
                start: at,
                to: at,
                add: more,
            }));
            return;
        };
        let name = lanes.item.rows[row].name.clone();
        let select = json!({"keys": [[name, key]], "add": more});
        let select = with(&lanes.item.select, select);
        if !on || more {
            self.perform(editor, select);
        }
        if !(on && more) {
            let alone = (on && !more).then_some((name, key));
            self.drag = Some(Drag::Keys(KeyDrag::Keys {
                from: time,
                by: 0.0,
                alone,
            }));
        }
    }

    pub(super) fn continue_keys(
        &mut self,
        editor: &mut Editor,
        down: bool,
        p: [f32; 2],
        drag: KeyDrag,
    ) {
        let (Some(at), Some(lanes)) = (self.in_lanes(p), &self.parts.lanes) else {
            self.drag = None;
            return;
        };
        let time = lanes.time(at[0]);
        let item = &lanes.item;
        match drag {
            KeyDrag::Seek => {
                let to = lanes.snap_to_keys(time).min(item.length);
                let request = with(&item.seek, json!({ "time": to }));
                if !down {
                    self.drag = None;
                    self.perform(editor, request);
                } else if item.clock.time(item.length) != to {
                    let _ = editor.run_quietly(&request);
                }
            }
            KeyDrag::Keys { from, by, alone } => {
                let far = (time - from).abs() * lanes.width / lanes.span();
                let grid = lanes.grid();
                let to = ((time - from) / grid).round() * grid;
                // A press that shakes a little moves nothing.
                let to = if by == 0.0 && far < 3.0 { 0.0 } else { to };
                let request = with(&item.shift, json!({ "by": to }));
                let select = alone.as_ref();
                let select = select.map(|key| with(&item.select, json!({ "keys": [key] })));
                if !down {
                    self.drag = None;
                    if to != 0.0 {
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
                    self.drag = Some(Drag::Keys(KeyDrag::Keys {
                        from,
                        by: to,
                        alone,
                    }));
                }
            }
            KeyDrag::Mark {
                name,
                was,
                time: shown,
            } => {
                let to = lanes.snap(time);
                let to = if shown == was && (lanes.x(was) - at[0]).abs() < 3.0 {
                    was
                } else {
                    to
                };
                let args = json!({"name": name, "was": was, "time": to});
                let request = with(&item.mark, args);
                if !down {
                    self.drag = None;
                    if to != was {
                        self.perform(editor, request);
                    } else {
                        let seek = with(&item.seek, json!({ "time": was }));
                        self.perform(editor, seek);
                    }
                    self.generation += 1;
                } else if to != shown {
                    let _ = editor.try_out(Some(&request));
                    self.generation += 1;
                    let time = to;
                    self.drag = Some(Drag::Keys(KeyDrag::Mark { name, was, time }));
                }
            }
            KeyDrag::Band { start, add, to } => {
                if !down {
                    self.drag = None;
                    let keys = lanes.keys_in(start, at);
                    let none = item.rows.iter().all(|r| r.keys.iter().all(|k| !k.1));
                    if !(keys.is_empty() && (none || add)) {
                        let args = json!({"keys": keys, "add": add});
                        let request = with(&item.select, args);
                        self.perform(editor, request);
                    }
                    self.generation += 1;
                } else if to != at {
                    let to = at;
                    self.drag = Some(Drag::Keys(KeyDrag::Band { start, to, add }));
                    self.draw_band(start, at);
                }
            }
        }
    }

    fn draw_band(&mut self, a: [f32; 2], b: [f32; 2]) {
        let Some(lanes) = &mut self.parts.lanes else {
            return;
        };
        let item = place(
            a[0].min(b[0]),
            a[1].min(b[1]),
            (a[0] - b[0]).abs(),
            (a[1] - b[1]).abs(),
        );
        if let Some(band) = lanes.band {
            let _ = self.ui.set_layout_item(band, item);
            return;
        }
        let accent = self.ui.theme().accent;
        let band = add(&mut self.ui, lanes.area, layers(), item);
        let style = NodeStyle::filled(accent.with_alpha(50));
        let _ = self.ui.set_style(band, Some(style));
        lanes.band = Some(band);
    }
}
