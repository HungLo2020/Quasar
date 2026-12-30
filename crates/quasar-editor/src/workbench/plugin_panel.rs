//! The panels of plugins.
use super::*;

/// A [`PanelItem::Look`] on screen, which the host draws as the image
/// [`LOOK_IMAGE`].
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub text: String,
    pub suffix: &'static str,
    pub moves: bool,
    pub size: [f32; 2],
}

/// A [`PanelItem::Film`] on screen.
pub(super) struct Film {
    pub(super) node: NodeId,
    pub(super) frames: Vec<([f32; 4], f32)>,
    /// The frame it shows.
    pub(super) shown: usize,
}

/// Builds plugin panel or inspector items.
pub(super) fn plugin_items(
    ui: &mut Ui,
    parent: NodeId,
    items: &[PanelItem],
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    for item in items {
        match item {
            PanelItem::Heading(text) => {
                add(ui, parent, label(text, TextStyle::Heading), line);
            }
            PanelItem::Text(text) => {
                add(ui, parent, label(text, TextStyle::Small), line);
            }
            PanelItem::Button {
                label: text,
                request,
                on,
            } => {
                let a = cmd(parts, Command::Act(request.clone()));
                let b = add(ui, parent, button(text, a), line);
                if *on {
                    let active = ui.theme().button_active;
                    let _ = ui.set_colors(
                        b,
                        Some(WidgetColors {
                            background: Some(active),
                            ..WidgetColors::default()
                        }),
                    );
                }
                parts.named.push((format!("button:{text}"), b));
            }
            PanelItem::Row(children) => {
                let height = children
                    .iter()
                    .map(|c| item_height(c, row))
                    .fold(row, f32::max);
                let r = add(
                    ui,
                    parent,
                    hstack(3.0, Edges::ZERO),
                    LayoutItem::size(Length::Fill, Length::Fixed(height)),
                );
                for child in children {
                    let cell = add(
                        ui,
                        r,
                        vstack(0.0, Edges::ZERO),
                        LayoutItem::size(Length::Fill, Length::Fixed(height)),
                    );
                    plugin_items(ui, cell, std::slice::from_ref(child), parts, cmd, row);
                }
            }
            PanelItem::Image { .. } => plugin_image(ui, parent, item, parts, cmd, row),
            PanelItem::Film { file, frames, size } => {
                let now = crate::plugin::preview_ms() as f64 / 1000.0;
                let shown = crate::plugin::film_frame(frames, now);
                let Some((source, _)) = frames.get(shown) else {
                    continue;
                };
                let node = picture(ui, parent, parts, file, *source, *size);
                parts.films.push(Film {
                    node,
                    frames: frames.clone(),
                    shown,
                });
            }
            PanelItem::Column(items) => {
                let column = add(
                    ui,
                    parent,
                    vstack(3.0, Edges::ZERO),
                    LayoutItem::size(Length::Fill, Length::Auto),
                );
                plugin_items(ui, column, items, parts, cmd, row);
            }
            PanelItem::Grid { min_width, items } => {
                let columns = items.iter().any(|i| matches!(i, PanelItem::Column(_)));
                let grid = add(
                    ui,
                    parent,
                    Widget::Panel {
                        layout: PanelLayout::AutoGrid {
                            min_width: *min_width,
                            gap: if columns { 10.0 } else { 2.0 },
                        },
                        padding: Edges::ZERO,
                        clip: false,
                        scrollable: false,
                    },
                    LayoutItem::size(Length::Fill, Length::Auto),
                );
                plugin_items(ui, grid, items, parts, cmd, row);
            }
            PanelItem::Ask {
                label: text,
                request,
            } => {
                let a = cmd(parts, Command::Ask(request.clone()));
                let b = add(ui, parent, button(text, a), line);
                parts.named.push((format!("button:{text}"), b));
            }
            PanelItem::Field { .. } => plugin_field(ui, parent, item, parts, row),
            PanelItem::Tree(item) => branches::build(ui, parent, item, parts, row),
            PanelItem::Timeline(item) => {
                let width = parts.width;
                timeline::build(ui, parent, item, parts, cmd, width);
            }
            PanelItem::Blocks { blocks, beside } => {
                let beside = &mut |ui: &mut Ui, at: NodeId, parts: &mut Parts| {
                    plugin_items(ui, at, beside, parts, cmd, row);
                };
                blocks::build(ui, parent, blocks, parts, row, beside);
            }
            PanelItem::Look {
                text,
                suffix,
                moves,
                size,
            } => {
                let image = Widget::Image {
                    image: LOOK_IMAGE,
                    source: None,
                    size: Vec2::new(size[0], size[1]),
                    tint: Color::WHITE,
                };
                let node = add(ui, parent, image, fixed(size[0], size[1]));
                parts.named.push(("look".into(), node));
                parts.look = Some(Look {
                    text: text.clone(),
                    suffix,
                    moves: *moves,
                    size: *size,
                });
            }
        }
    }
}

/// A picture with its name under it, which may be a button.
fn plugin_image(
    ui: &mut Ui,
    parent: NodeId,
    item: &PanelItem,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let PanelItem::Image {
        file,
        source,
        size,
        label: text,
        request,
        on,
    } = item
    else {
        return;
    };
    let height = item_height(item, row);
    let width = size[0].max(if text.is_empty() { 0.0 } else { size[1] });
    let cell = add(
        ui,
        parent,
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        },
        fixed(width + 2.0 * TILE_EDGE, height),
    );
    if *on {
        let accent = ui.theme().accent;
        let _ = ui.set_style(cell, Some(NodeStyle::filled(accent).with_radius(3.0)));
    }
    let inside = add(
        ui,
        cell,
        vstack(1.0, Edges::all(TILE_EDGE)),
        LayoutItem::fill(),
    );
    picture(ui, inside, parts, file, *source, *size);
    if !text.is_empty() {
        add(
            ui,
            inside,
            label(text, TextStyle::Small),
            LayoutItem::size(Length::Fill, Length::Fixed(TILE_LABEL)),
        );
    }
    if let Some(request) = request {
        let a = cmd(parts, Command::Act(request.clone()));
        let b = add(ui, cell, button("", a), LayoutItem::fill());
        let _ = ui.set_colors(
            b,
            Some(WidgetColors {
                background: Some(Color::TRANSPARENT),
                hover: Some(Color::rgba(255, 255, 255, 40)),
                active: Some(Color::rgba(255, 255, 255, 70)),
                ..WidgetColors::default()
            }),
        );
        let _ = ui.set_access_name(b, Some(text.clone()));
        parts.named.push((format!("button:{text}"), b));
        let name = format!("tile:{}:{text}", request.action);
        parts.named.push((name, b));
    }
}

/// A value of the plugin's action, edited like one in the inspector.
fn plugin_field(ui: &mut Ui, parent: NodeId, item: &PanelItem, parts: &mut Parts, row: f32) {
    let PanelItem::Field {
        label: text,
        value,
        request,
        key,
    } = item
    else {
        return;
    };
    let mut path = format!("{}:{key}", request.action);
    // The second such field, for another color, has a 2 behind it.
    let same = |path: &String| parts.fields.contains_key(path);
    if same(&path) {
        let more = (2..).map(|n| format!("{path}:{n}"));
        path = more.into_iter().find(|p| !same(p)).unwrap_or_default();
    }
    let mut field = PropertyRow::new(&path, text, value.clone());
    field.file = matches!(value, PropertyValue::Asset(_));
    if let Ok(grid) = PropertyGrid::build(ui, parent, vec![field], 110.0, row) {
        parts.grids.push(grid);
        parts.fields.insert(path, (request.clone(), key.clone()));
    }
}

/// Part of a PNG file in a plugin panel.
pub(super) fn picture(
    ui: &mut Ui,
    parent: NodeId,
    parts: &mut Parts,
    file: &std::path::Path,
    source: [f32; 4],
    size: [f32; 2],
) -> NodeId {
    let id = image_id(file);
    if !parts.images.iter().any(|(i, _)| *i == id) {
        parts.images.push((id, file.to_owned()));
    }
    let [x, y, w, h] = source;
    add(
        ui,
        parent,
        Widget::Image {
            image: id,
            source: Some(Rect::new(x, y, w, h)),
            size: Vec2::new(size[0], size[1]),
            tint: Color::WHITE,
        },
        fixed(size[0], size[1]),
    )
}

/// `request` with a plugin panel's input as its argument `key`.
pub(super) fn field_request(
    request: &ActionRequest,
    key: &str,
    value: &PropertyValue,
) -> Option<ActionRequest> {
    let value = match value {
        PropertyValue::Number { value, integer, .. } if *integer => json!(value.round() as i64),
        PropertyValue::Number { value, .. } => json!(value),
        PropertyValue::Bool(on) => json!(on),
        PropertyValue::Text(text) | PropertyValue::Asset(text) => json!(text),
        PropertyValue::Choice { options, selected } => json!(options.get(*selected)?),
        PropertyValue::Numbers { values, .. } => json!(values),
        PropertyValue::ReadOnly(_) | PropertyValue::Custom(_) => return None,
    };
    let mut request = request.clone();
    if !request.args.is_object() {
        request.args = json!({});
    }
    // `settings.radius` is in an object among the arguments.
    let keys: Vec<&str> = key.split('.').collect();
    let place = keys.iter().fold(&mut request.args, |at, key| &mut at[*key]);
    *place = value;
    Some(request)
}

/// The image that a [`PanelItem::Look`] shows.
pub const LOOK_IMAGE: u64 = 0x4c4f_4f4b; // "LOOK"

/// Image IDs of plugin panel pictures start here.
pub const IMAGE_BASE: u64 = 0x494d_0000_0000; // "IM"

/// A stable image ID for a picture file.
fn image_id(file: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    IMAGE_BASE | (h.finish() & 0xffff_ffff)
}

/// How tall a plugin item is in a panel with rows `row` units tall.
fn item_height(item: &PanelItem, row: f32) -> f32 {
    match item {
        PanelItem::Image { size, label, .. } => {
            let text = if label.is_empty() {
                0.0
            } else {
                TILE_LABEL + 1.0
            };
            size[1] + 2.0 * TILE_EDGE + text
        }
        PanelItem::Film { size, .. } | PanelItem::Look { size, .. } => size[1],
        PanelItem::Timeline(item) => timeline::height(item),
        PanelItem::Tree(item) => row * item.rows.len() as f32,
        PanelItem::Row(children) => children
            .iter()
            .map(|c| item_height(c, row))
            .fold(row, f32::max),
        _ => row,
    }
}

impl Workbench {
    /// The shader that a panel of the main window or of the floating one
    /// `float` shows on a ball.
    pub fn look(&self, float: Option<u32>) -> Option<&Look> {
        let parts = match float {
            None => &self.parts,
            Some(id) => &self.floats.iter().find(|f| f.id == id)?.parts,
        };
        parts.look.as_ref()
    }

    /// Image IDs and files of the pictures plugin panels show.
    pub fn images(&self) -> Vec<(u64, std::path::PathBuf)> {
        let mut out = self.parts.images.clone();
        for f in &self.floats {
            out.extend(f.parts.images.iter().cloned());
        }
        out
    }

    /// Shows the frame of every moving picture that is due.
    pub(super) fn play_films(&mut self) {
        self.move_playhead();
        let now = crate::plugin::preview_ms() as f64 / 1000.0;
        for film in &mut self.parts.films {
            let due = crate::plugin::film_frame(&film.frames, now);
            if due != film.shown {
                film.shown = due;
                let [x, y, w, h] = film.frames[due].0;
                let _ = (self.ui).set_image_source(film.node, Some(Rect::new(x, y, w, h)));
            }
        }
    }
}
