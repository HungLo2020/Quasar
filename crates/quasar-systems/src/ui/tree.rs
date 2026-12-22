//! From the entities to a [`Ui`] tree.
use super::{ROW_HEIGHT, UiEntities};
use quasar_components::ui::*;
use quasar_ecs::prelude::*;
use quasar_ui::{
    ActionId, Align, Anchor, Edges, Layer, LayoutItem, Length, NodeId, PanelLayout, StackDirection,
    TextMeasure, TextStyle, Theme, Ui, UiText, Vec2, Widget,
};
use std::collections::HashMap;

/// The component an entity is shown with.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Panel(UiPanel),
    Label(UiLabel),
    Button(UiButton),
    Picture(UiPicture),
    Bar(UiBar),
    Slider(UiSlider),
    Toggle(UiToggle),
    TextBox(UiTextBox),
    Choice(UiChoice),
}

impl Kind {
    /// Something to use, unlike a label or a picture.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            Self::Button(_)
                | Self::Slider(_)
                | Self::Toggle(_)
                | Self::TextBox(_)
                | Self::Choice(_)
        )
    }

    /// What it sends along with a [`UiAction`].
    pub fn action(&self) -> &str {
        match self {
            Self::Button(b) => &b.action,
            Self::Slider(s) => &s.action,
            Self::Toggle(t) => &t.action,
            Self::TextBox(t) => &t.action,
            Self::Choice(c) => &c.action,
            _ => "",
        }
    }

    fn enabled(&self) -> bool {
        match self {
            Self::Button(b) => b.enabled,
            Self::Slider(s) => s.enabled,
            Self::Toggle(t) => t.enabled,
            Self::TextBox(t) => t.enabled,
            Self::Choice(c) => c.enabled,
            _ => true,
        }
    }
}

/// An entity of the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub entity: Entity,
    /// Its panel, by its position in the list (before its own).
    pub parent: Option<usize>,
    pub place: UiPlace,
    pub kind: Kind,
}

/// The entities to show, panels before what is in them, back to front.
pub fn collect(entities: &UiEntities) -> Vec<Spec> {
    struct Found {
        entity: Entity,
        parent: Option<Entity>,
        place: UiPlace,
        kind: Kind,
        /// Where it is in the scene.
        path: Vec<u32>,
    }
    let mut places: HashMap<Entity, HashMap<Entity, u32>> = HashMap::new();
    let mut found = Vec::new();
    'entities: for (entity, place, parts) in &entities.shown {
        let place = place.copied().unwrap_or_default();
        if place.hidden {
            continue;
        }
        let (panel, label, button, picture, bar, slider, toggle, text_box, choice) = parts;
        let kind = None
            .or_else(|| panel.map(|c| Kind::Panel(c.clone())))
            .or_else(|| button.map(|c| Kind::Button(c.clone())))
            .or_else(|| slider.map(|c| Kind::Slider(c.clone())))
            .or_else(|| toggle.map(|c| Kind::Toggle(c.clone())))
            .or_else(|| text_box.map(|c| Kind::TextBox(c.clone())))
            .or_else(|| choice.map(|c| Kind::Choice(c.clone())))
            .or_else(|| label.map(|c| Kind::Label(c.clone())))
            .or_else(|| bar.map(|c| Kind::Bar(*c)))
            .or_else(|| picture.map(|c| Kind::Picture(c.clone())));
        let Some(kind) = kind else { continue };
        let mut path = Vec::new();
        let mut parent = None;
        let mut at = entity;
        while let Ok(up) = entities.parents.get(at) {
            let up = up.parent();
            let order = places.entry(up).or_insert_with(|| {
                let children = entities.children.get(up);
                children
                    .map(|c| c.iter().zip(0..).collect())
                    .unwrap_or_default()
            });
            path.push(order.get(&at).copied().unwrap_or(u32::MAX));
            if let Ok((_, place, parts)) = entities.shown.get(up) {
                if place.is_some_and(|p| p.hidden) {
                    continue 'entities;
                }
                if parent.is_none() && parts.0.is_some() {
                    parent = Some(up);
                }
            } else if entities.places.get(up).is_ok_and(|p| p.hidden) {
                continue 'entities;
            }
            at = up;
        }
        path.push(at.index_u32());
        path.reverse();
        found.push(Found {
            entity,
            parent,
            place,
            kind,
            path,
        });
    }
    let mut below: HashMap<Option<Entity>, Vec<Found>> = HashMap::new();
    for f in found {
        below.entry(f.parent).or_default().push(f);
    }
    for group in below.values_mut() {
        group.sort_by(|a, b| (a.place.order.cmp(&b.place.order)).then_with(|| a.path.cmp(&b.path)));
    }
    let mut specs: Vec<Spec> = Vec::new();
    let mut waiting: Vec<(Option<usize>, Found)> = Vec::new();
    let roots = below.remove(&None).unwrap_or_default();
    waiting.extend(roots.into_iter().rev().map(|f| (None, f)));
    while let Some((parent, f)) = waiting.pop() {
        let index = specs.len();
        let inside = below.remove(&Some(f.entity)).unwrap_or_default();
        waiting.extend(inside.into_iter().rev().map(|f| (Some(index), f)));
        specs.push(Spec {
            entity: f.entity,
            parent,
            place: f.place,
            kind: f.kind,
        });
    }
    specs
}

/// A text box shows this for `text`.
pub fn shown_text(text: &str, password: bool) -> String {
    if password {
        "•".repeat(text.chars().count())
    } else {
        text.to_owned()
    }
}

fn anchor(anchor: UiAnchor) -> Anchor {
    match anchor {
        UiAnchor::TopLeft => Anchor::TopLeft,
        UiAnchor::Top => Anchor::Top,
        UiAnchor::TopRight => Anchor::TopRight,
        UiAnchor::Left => Anchor::Left,
        UiAnchor::Center => Anchor::Center,
        UiAnchor::Right => Anchor::Right,
        UiAnchor::BottomLeft => Anchor::BottomLeft,
        UiAnchor::Bottom => Anchor::Bottom,
        UiAnchor::BottomRight => Anchor::BottomRight,
    }
}

/// The size something needs, in points; `None` for what the layout works out.
fn natural(kind: &Kind, measure: &dyn TextMeasure, image: impl Fn(&str) -> Vec2) -> Option<Vec2> {
    // Measured large: glyph positions are rounded at small sizes.
    let wide = |text: &str, size: f32| measure.measure(text, 64.0).x * size / 64.0 + 1.0;
    Some(match kind {
        Kind::Panel(_) | Kind::Label(_) => return None,
        Kind::Button(b) => Vec2::new(wide(&b.text, b.size) + b.size * 1.6, b.size * 2.1),
        Kind::Picture(p) if p.image.is_empty() => Vec2::new(64.0, 64.0),
        Kind::Picture(p) => image(&p.image),
        Kind::Bar(_) => Vec2::new(200.0, 18.0),
        Kind::Slider(_) => Vec2::new(220.0, 28.0),
        Kind::Toggle(t) => {
            let text = if t.text.is_empty() {
                0.0
            } else {
                wide(&t.text, t.size) + t.size * 0.6
            };
            Vec2::new(t.size * 1.2 * 1.8 + text, t.size * 1.6)
        }
        Kind::TextBox(t) => Vec2::new(t.size * 14.0, t.size * 2.0),
        Kind::Choice(c) => {
            let widest = c.options.iter().map(|o| wide(o, c.size));
            Vec2::new(widest.fold(80.0, f32::max) + c.size * 2.4, c.size * 2.0)
        }
    })
}

fn widget(entity: Entity, kind: &Kind) -> Widget {
    let plain = |text: &str| UiText::literal(text);
    match kind {
        Kind::Panel(p) => Widget::Panel {
            layout: match p.layout {
                UiLayout::Column => PanelLayout::Stack {
                    direction: StackDirection::Vertical,
                    gap: p.gap,
                },
                UiLayout::Row => PanelLayout::Stack {
                    direction: StackDirection::Horizontal,
                    gap: p.gap,
                },
                UiLayout::Grid => PanelLayout::Grid {
                    columns: p.columns.max(1),
                    gap: p.gap,
                },
                UiLayout::Free => PanelLayout::Absolute,
            },
            padding: Edges::all(p.padding),
            clip: p.scroll,
            scrollable: p.scroll,
        },
        Kind::Label(l) if l.wrap => Widget::wrapped_label(plain(&l.text), TextStyle::Body, None),
        Kind::Label(l) => Widget::label(plain(&l.text), TextStyle::Body),
        Kind::Button(b) => Widget::Button {
            text: plain(&b.text),
            action: Some(ActionId::new(entity.to_bits())),
        },
        Kind::Picture(_) | Kind::Bar(_) => Widget::Spacer,
        Kind::Slider(s) => Widget::Slider {
            label: plain(""),
            value: s.value,
            min: s.min,
            max: s.max.max(s.min),
            step: s.step,
            action: None,
        },
        Kind::Toggle(t) => Widget::Checkbox {
            label: plain(&t.text),
            checked: t.on,
            action: None,
        },
        Kind::TextBox(t) => {
            let end = t.text.chars().count();
            Widget::TextInput {
                text: t.text.clone(),
                placeholder: plain(&t.hint),
                cursor: end,
                anchor: end,
                max_len: match t.limit {
                    0 => usize::MAX,
                    n => n as usize,
                },
                password: t.password,
                action: None,
            }
        }
        Kind::Choice(c) => Widget::Select {
            label: plain(""),
            options: c.options.iter().map(|o| plain(o)).collect(),
            selected: c.chosen as usize,
            action: None,
        },
    }
}

/// Builds the tree of `specs`; the nodes are in the same order.
pub fn build(
    specs: &[Spec],
    measure: &dyn TextMeasure,
    image: impl Fn(&str) -> Vec2,
) -> (Ui, Vec<NodeId>) {
    let mut theme = Theme::modern();
    theme.padding = super::TEXT_BOX_PADDING;
    theme.row_height = ROW_HEIGHT;
    theme.control_inset = 0.0;
    let mut ui = Ui::new(theme);
    ui.set_hover_policy(quasar_ui::HoverPolicy::Independent);
    ui.set_focus_navigation(quasar_ui::FocusNavigation::Directional);
    ui.set_caret_blink(Some(1.0));
    let mut nodes: Vec<NodeId> = Vec::with_capacity(specs.len());
    for spec in specs {
        let place = &spec.place;
        let panel = spec.parent.map(|p| match &specs[p].kind {
            Kind::Panel(panel) => panel,
            _ => unreachable!("only panels hold others"),
        });
        let natural = natural(&spec.kind, measure, &image);
        let length = |axis: usize| {
            let stretched = panel.is_some_and(|p| {
                p.align == UiAlign::Stretch
                    && match p.layout {
                        UiLayout::Column | UiLayout::Grid => axis == 0,
                        UiLayout::Row => axis == 1,
                        UiLayout::Free => false,
                    }
            });
            if place.fill[axis] {
                Length::Fill
            } else if place.size[axis] > 0.0 {
                Length::Fixed(place.size[axis])
            } else if stretched {
                Length::Fill
            } else {
                Length::Auto
            }
        };
        let item = LayoutItem {
            width: length(0),
            height: length(1),
            margin: Edges::all(place.margin),
            offset: Vec2::new(place.offset[0], place.offset[1]),
            align: match panel.map(|p| p.align) {
                None | Some(UiAlign::Start) => Align::Start,
                Some(UiAlign::Center) => Align::Center,
                Some(UiAlign::End) => Align::End,
                Some(UiAlign::Stretch) => Align::Stretch,
            },
            anchor: panel
                .is_none_or(|p| p.layout == UiLayout::Free)
                .then(|| anchor(place.anchor)),
        };
        let widget = widget(spec.entity, &spec.kind);
        let id = match spec.parent.map(|p| nodes[p]) {
            Some(parent) => ui.add_child(parent, widget, item).expect("made before it"),
            None => ui.add_root(widget, item, Layer::Normal, false),
        };
        let _ = ui.set_key(id, Some(spec.entity.to_bits().to_string()));
        let _ = ui.set_enabled(id, spec.kind.enabled());
        let _ = ui.set_paint_overflow(id, true);
        let _ = ui.set_content_size(id, natural);
        let size = match &spec.kind {
            Kind::Label(l) => Some(l.size),
            Kind::TextBox(t) => Some(t.size),
            _ => None,
        };
        if let Some(size) = size {
            let _ = ui.set_text_size(id, Some(size.clamp(1.0, 1000.0)));
        }
        nodes.push(id);
    }
    (ui, nodes)
}
