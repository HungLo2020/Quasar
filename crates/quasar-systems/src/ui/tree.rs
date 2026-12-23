//! From the entities to a [`Ui`] tree.
use super::slots::SlotAt;
use super::{ROW_HEIGHT, UiEntities};
use quasar_components::ui::*;
use quasar_ecs::prelude::*;
use quasar_ui::{
    ActionId, Align, Anchor, Edges, Layer, LayoutItem, Length, NodeId, PanelLayout, ScrollBar,
    SliderKeys, SliderOptions, StackDirection, TextMeasure, TextStyle, Theme, Ui, UiText, Vec2,
    Widget,
};
use std::collections::{HashMap, HashSet};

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
    Slot(Box<Shown>),
}

/// What a slot looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The slot of some [`UiStacks`] it is, if it isn't a button.
    pub at: Option<SlotAt>,
    pub action: String,
    pub image: String,
    pub area: [f32; 4],
    pub smooth: bool,
    pub count: u32,
    /// Shown for something without a picture.
    pub letters: String,
    pub selected: bool,
    pub color: [f32; 4],
    pub select_color: [f32; 4],
    pub radius: f32,
    pub enabled: bool,
}

/// Width and height of a slot that doesn't say, in points.
const SLOT_SIZE: f32 = 56.0;

/// A slot, and the tip of what is in it.
fn slot(slot: &UiSlot, entities: &UiEntities) -> (Kind, Option<UiTip>) {
    let mut shown = Shown {
        at: None,
        action: slot.action.clone(),
        image: slot.image.clone(),
        area: slot.area,
        smooth: slot.smooth,
        count: slot.count,
        letters: String::new(),
        selected: slot.selected,
        color: slot.color,
        select_color: slot.select_color,
        radius: slot.radius,
        enabled: slot.enabled,
    };
    if slot.entity.is_none() && slot.stacks.is_empty() {
        return (Kind::Slot(Box::new(shown)), None);
    }
    shown.count = 0;
    shown.image.clear();
    let mut tip = None;
    let entity = slot.entity.or_else(|| entities.stacks_of(&slot.stacks));
    let stacks = entity.and_then(|e| Some((e, entities.stacks(e)?)));
    if let Some((entity, stacks)) = stacks
        && (slot.slot as usize) < stacks.0.len()
    {
        shown.at = Some(SlotAt {
            entity,
            slot: slot.slot,
        });
        if let Some(stack) = stacks.get(slot.slot) {
            shown.count = stack.count;
            shown.image.clone_from(&stack.image);
            (shown.area, shown.smooth) = (stack.area, stack.smooth);
            if shown.image.is_empty() {
                shown.letters = stack.tip.title.chars().take(3).collect();
            }
            tip = Some(stack.tip.clone());
        }
    }
    (Kind::Slot(Box::new(shown)), tip)
}

/// The slots of a [`UiSlots`], one after another.
fn slots(all: &UiSlots, entities: &UiEntities) -> impl Iterator<Item = UiSlot> {
    let entity = all.entity.or_else(|| entities.stacks_of(&all.stacks));
    let size = entity.and_then(|e| Some(entities.stacks(e)?.0.len() as u32));
    let rest = size.map_or(all.count, |s| s.saturating_sub(all.first));
    let count = if all.count == 0 {
        rest
    } else {
        rest.min(all.count)
    };
    let look = UiSlot {
        stacks: all.stacks.clone(),
        entity,
        color: all.color,
        select_color: all.select_color,
        radius: all.radius,
        ..UiSlot::default()
    };
    let (first, selected) = (all.first, all.selected);
    (first..first.saturating_add(count)).map(move |slot| UiSlot {
        slot,
        selected: selected == Some(slot),
        ..look.clone()
    })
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
                | Self::Slot(_)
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
            Self::Slot(s) => &s.action,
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
            Self::Slot(s) => s.enabled,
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
    /// 0 for the entity itself; the slots of a [`UiSlots`] count from 1.
    pub part: u32,
    pub tip: Option<UiTip>,
}

/// The entities to show, panels before what is in them, back to front. Also
/// what they were found below of.
pub fn collect(entities: &UiEntities) -> (Vec<Spec>, HashSet<Entity>) {
    struct Found<'a> {
        entity: Entity,
        parent: Option<Entity>,
        place: UiPlace,
        kind: Kind,
        tip: Option<UiTip>,
        slots: Option<&'a UiSlots>,
        /// Where it is in the scene.
        path: Vec<u32>,
    }
    let mut places: HashMap<Entity, HashMap<Entity, u32>> = HashMap::new();
    let mut found = Vec::new();
    'entities: for (entity, place, parts) in &entities.shown {
        let place = place.copied().unwrap_or_default();
        if place.hidden || !entities.is_here(entity) {
            continue;
        }
        let (panel, label, button, picture, bar, slider, toggle, text_box, choice, one, many) =
            parts;
        let mut tip = None;
        let kind = None
            .or_else(|| panel.map(|c| Kind::Panel(c.clone())))
            .or_else(|| button.map(|c| Kind::Button(c.clone())))
            .or_else(|| slider.map(|c| Kind::Slider(c.clone())))
            .or_else(|| toggle.map(|c| Kind::Toggle(c.clone())))
            .or_else(|| text_box.map(|c| Kind::TextBox(c.clone())))
            .or_else(|| choice.map(|c| Kind::Choice(c.clone())))
            .or_else(|| {
                let (kind, of_item) = slot(one?, entities);
                tip = of_item;
                Some(kind)
            })
            .or_else(|| {
                many.map(|c| {
                    Kind::Panel(UiPanel {
                        columns: c.columns,
                        gap: c.gap,
                        ..UiPanel::invisible(UiLayout::Grid)
                    })
                })
            })
            .or_else(|| label.map(|c| Kind::Label(c.clone())))
            .or_else(|| bar.map(|c| Kind::Bar(*c)))
            .or_else(|| picture.map(|c| Kind::Picture(c.clone())));
        let Some(kind) = kind else { continue };
        let slots = many.filter(|_| panel.is_none() && matches!(kind, Kind::Panel(_)));
        let tip = tip.or_else(|| entities.tips.get(entity).ok().cloned());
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
            tip,
            slots,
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
            part: 0,
            tip: f.tip,
        });
        let Some(all) = f.slots else { continue };
        for (one, part) in slots(all, entities).zip(1..) {
            let (kind, tip) = slot(&one, entities);
            specs.push(Spec {
                entity: f.entity,
                parent: Some(index),
                place: UiPlace::default().with_size(all.size, all.size),
                kind,
                part,
                tip,
            });
        }
    }
    (specs, places.into_keys().collect())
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
        Kind::Picture(p) if p.area[2] > 0.0 => Vec2::new(p.area[2], p.area[3]),
        Kind::Picture(p) => image(&p.image),
        Kind::Slot(_) => Vec2::new(SLOT_SIZE, SLOT_SIZE),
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

fn slider_options(slider: &UiSlider) -> SliderOptions {
    let step = slider.key_step;
    SliderOptions {
        keys: match slider.edit_first {
            true => SliderKeys::WhileEditing { on_focus: false },
            false => SliderKeys::Always,
        },
        key_step: (step.is_finite() && step > 0.0).then_some(step),
        ..SliderOptions::default()
    }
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
        Kind::Slot(s) => Widget::Button {
            text: plain(&s.letters),
            action: s.at.is_none().then(|| ActionId::new(entity.to_bits())),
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

/// How large text is that the layout measures, in points.
fn text_size(kind: &Kind) -> Option<f32> {
    let size = match kind {
        Kind::Label(l) => l.size,
        Kind::TextBox(t) => t.size,
        _ => return None,
    };
    Some(size.clamp(1.0, 1000.0))
}

/// Whether two parts have the same place in the tree and differ at most in
/// what [`adjust`] can change.
fn is_alike(a: &Spec, b: &Spec) -> bool {
    let of = |s: &Spec| (s.entity, s.part, s.parent, s.place, s.kind.enabled());
    of(a) == of(b)
        && match (&a.kind, &b.kind) {
            (Kind::Panel(a), Kind::Panel(b)) => {
                (a.align, a.menu, a.scroll_bar) == (b.align, b.menu, b.scroll_bar)
            }
            (Kind::Slider(a), Kind::Slider(b)) => {
                (a.edit_first, a.key_step) == (b.edit_first, b.key_step)
            }
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
}

/// Changes a tree that was built of `old` into that of `new`, if only texts
/// and looks differ: a score counts up, a bar fills. Returns whether the
/// layout has to be done again, or `None` if the tree has to be built anew.
pub fn adjust(
    ui: &mut Ui,
    nodes: &[NodeId],
    [old, new]: [&[Spec]; 2],
    measure: &dyn TextMeasure,
    image: impl Fn(&str) -> Vec2,
) -> Option<bool> {
    if old.len() != new.len() {
        return None;
    }
    let mut moves = false;
    for ((old, new), id) in old.iter().zip(new).zip(nodes) {
        if old == new {
            continue;
        }
        if !is_alike(old, new) {
            return None;
        }
        let wanted = widget(new.entity, &new.kind);
        if ui.node(*id)?.widget != wanted {
            if let Widget::Label { text, .. } | Widget::Button { text, .. } = &wanted {
                ui.set_text(*id, text.clone()).ok()?;
                moves |= matches!(wanted, Widget::Label { .. });
            }
            if ui.node(*id)?.widget != wanted {
                return None;
            }
        }
        let sizes = [&old.kind, &new.kind].map(|kind| natural(kind, measure, &image));
        if sizes[0] != sizes[1] {
            ui.set_content_size(*id, sizes[1]).ok()?;
            moves = true;
        }
        if text_size(&old.kind) != text_size(&new.kind) {
            ui.set_text_size(*id, text_size(&new.kind)).ok()?;
            moves = true;
        }
    }
    Some(moves)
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
        let mut key = spec.entity.to_bits().to_string();
        if spec.part > 0 {
            key += &format!(":{}", spec.part);
        }
        let _ = ui.set_key(id, Some(key));
        let _ = ui.set_enabled(id, spec.kind.enabled());
        let _ = ui.set_paint_overflow(id, true);
        let _ = ui.set_content_size(id, natural);
        if let Kind::Panel(p) = &spec.kind
            && p.scroll_bar > 0.0
        {
            let _ = ui.set_scroll_bar(id, Some(ScrollBar::new(p.scroll_bar)));
        }
        if let Kind::Slider(s) = &spec.kind {
            let _ = ui.set_slider(id, slider_options(s));
        }
        if let Some(size) = text_size(&spec.kind) {
            let _ = ui.set_text_size(id, Some(size));
        }
        nodes.push(id);
    }
    (ui, nodes)
}
