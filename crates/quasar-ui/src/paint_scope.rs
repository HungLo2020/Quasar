//! What a node does to everything it and its children paint: turning it,
//! scaling it, showing it through a picture ([`Ui::set_paint_transform`],
//! [`Ui::set_mask`]), and how it combines with what is under it ([`Blend`]).
use crate::math::{Rect, Vec2};
use crate::paint::PaintCommand;
use crate::scroll_bar::Bar;
use crate::widget::{LayoutEntry, NodeId, Widget};
use crate::{Ui, UiError, UiNode, UiResult};
use std::collections::BTreeMap;

/// How painted colours combine with what is under them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Blend {
    /// Over it, as far as it is opaque.
    #[default]
    Alpha,
    /// Adds light: glows and flashes. Alpha says how much.
    Add,
    /// Opaque white turns what is under it into its opposite, so that it
    /// stands out on any background. A colour does it for its own red, green
    /// and blue. Alpha says how much.
    Invert,
    /// Darkens: white changes nothing, black gives black. Alpha says how
    /// much.
    Multiply,
}

/// Turns and scales what a node and its children paint
/// ([`Ui::set_paint_transform`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaintTransform {
    /// In radians, clockwise on the screen.
    pub angle: f32,
    pub scale: Vec2,
    /// The point that stays where it is, as a part of the node's size:
    /// `(0.5, 0.5)`, the default, is its middle.
    pub pivot: Vec2,
}

impl Default for PaintTransform {
    fn default() -> Self {
        Self {
            angle: 0.0,
            scale: Vec2::new(1.0, 1.0),
            pivot: Vec2::new(0.5, 0.5),
        }
    }
}

impl PaintTransform {
    /// Turned about the middle.
    pub fn turned(angle: f32) -> Self {
        Self {
            angle,
            ..Self::default()
        }
    }
    pub fn with_pivot(mut self, x: f32, y: f32) -> Self {
        self.pivot = Vec2::new(x, y);
        self
    }
    pub fn with_scale(mut self, x: f32, y: f32) -> Self {
        self.scale = Vec2::new(x, y);
        self
    }

    fn matrix(&self, rect: Rect) -> PaintMatrix {
        let (sin, cos) = self.angle.sin_cos();
        let x = Vec2::new(cos, sin) * self.scale.x;
        let y = Vec2::new(-sin, cos) * self.scale.y;
        let pivot = Vec2::new(
            rect.x + rect.width * self.pivot.x,
            rect.y + rect.height * self.pivot.y,
        );
        let offset = pivot - x * pivot.x - y * pivot.y;
        PaintMatrix { x, y, offset }
    }
}

/// Where points go when they are painted: `x * p.x + y * p.y + offset`, in
/// physical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintMatrix {
    pub x: Vec2,
    pub y: Vec2,
    pub offset: Vec2,
}

impl PaintMatrix {
    pub fn point(&self, p: Vec2) -> Vec2 {
        self.x * p.x + self.y * p.y + self.offset
    }
    /// This one first, then `next`.
    pub fn then(&self, next: &Self) -> Self {
        Self {
            x: next.x * self.x.x + next.y * self.x.y,
            y: next.x * self.y.x + next.y * self.y.y,
            offset: next.point(self.offset),
        }
    }
    /// The upright rectangle around a turned one.
    pub fn bounds(&self, rect: Rect) -> Rect {
        let corners = [
            Vec2::new(rect.x, rect.y),
            Vec2::new(rect.right(), rect.y),
            Vec2::new(rect.x, rect.bottom()),
            Vec2::new(rect.right(), rect.bottom()),
        ]
        .map(|corner| self.point(corner));
        let least = |of: fn(&Vec2) -> f32| corners.iter().map(of).fold(f32::INFINITY, f32::min);
        let most = |of: fn(&Vec2) -> f32| corners.iter().map(of).fold(f32::NEG_INFINITY, f32::max);
        let (x, y) = (least(|p| p.x), least(|p| p.y));
        Rect::new(x, y, most(|p| p.x) - x, most(|p| p.y) - y)
    }
}

/// A picture that hides what a node and its children paint, except where it
/// is opaque ([`Ui::set_mask`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaintMask {
    /// The game's texture id.
    pub image: u64,
    /// The part of the picture to use, in its own units (`None`: all of it).
    pub source: Option<Rect>,
}

impl PaintMask {
    pub fn new(image: u64) -> Self {
        Self {
            image,
            source: None,
        }
    }
}

/// A [`PaintMask`] where a node with it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedMask {
    pub mask: PaintMask,
    /// What it covers, before turning.
    pub rect: Rect,
    /// How it is turned.
    pub matrix: Option<PaintMatrix>,
}

/// A node that shows, and what the nodes around it do to what it paints: for
/// a game that paints its nodes itself ([`Ui::painted_nodes`]).
#[derive(Clone)]
pub struct PaintedNode<'a> {
    pub node: &'a UiNode,
    /// Its rectangle here is the one before turning.
    pub entry: &'a LayoutEntry,
    /// Turns and scales all of it; `None` leaves it as it is.
    pub matrix: Option<PaintMatrix>,
    pub mask: Option<PlacedMask>,
    place: PaintPlace,
}

impl PaintedNode<'_> {
    /// What it is cut off at, on the screen.
    pub fn clip(&self) -> Rect {
        self.place.clip()
    }
    /// Cuts it off at a part of itself as well: the clip for that, on the
    /// screen.
    pub fn clip_to(&self, rect: Rect) -> Rect {
        self.place.clip_to(rect)
    }
}

impl Ui {
    /// The nodes that show, in drawing order, for a game that paints them
    /// itself instead of using [`Ui::paint`] or a renderer. Each comes with
    /// the [transform](Self::set_paint_transform) and
    /// [mask](Self::set_mask) it is under.
    pub fn painted_nodes(&self) -> impl Iterator<Item = PaintedNode<'_>> {
        let mut scopes = PaintScopes::default();
        self.layout_entries().iter().filter_map(move |entry| {
            let node = self.node(entry.id).filter(|node| node.visible)?;
            let place = scopes.enter(self, node, entry, &mut |_| {});
            place.shows().then(|| PaintedNode {
                node,
                entry,
                matrix: place.turned.map(|turned| turned.matrix),
                mask: scopes.open.iter().rev().find_map(|open| open.mask),
                place,
            })
        })
    }

    /// Turns and scales what a node and its children paint, about a point of
    /// the node: a map that turns with the player, a compass needle, a gauge,
    /// a spinner. `None` puts it back. Layout doesn't change, so setting it
    /// every frame costs next to nothing.
    ///
    /// Clicks, hovering and focus still go by the untransformed rectangles.
    /// Clipping in a turned node can't turn with it: its rectangles clip to
    /// the upright box around them. Use a [mask](Self::set_mask) for an exact
    /// edge.
    pub fn set_paint_transform(
        &mut self,
        id: NodeId,
        transform: Option<PaintTransform>,
    ) -> UiResult<()> {
        if transform.is_some_and(|t| !t.angle.is_finite() || !t.scale.finite() || !t.pivot.finite())
        {
            return Err(UiError::InvalidValue);
        }
        self.node_mut(id)?.paint_transform = transform;
        Ok(())
    }

    pub fn paint_transform(&self, id: NodeId) -> Option<PaintTransform> {
        self.node(id)?.paint_transform
    }

    /// Shows a node and its children through a picture that covers the node:
    /// its alpha is theirs, and nothing shows outside it. For round and
    /// shaped frames and soft edges. `None` removes it.
    ///
    /// The mask turns with the node's own
    /// [transform](Self::set_paint_transform), not with those of its
    /// children. In a mask within a mask only the inner one counts.
    pub fn set_mask(&mut self, id: NodeId, mask: Option<PaintMask>) -> UiResult<()> {
        self.node_mut(id)?.mask = mask;
        Ok(())
    }

    pub fn mask(&self, id: NodeId) -> Option<PaintMask> {
        self.node(id)?.mask
    }
}

/// Whether a widget cuts its children off at its own rectangle.
pub(crate) fn clips_children(widget: &Widget) -> bool {
    matches!(
        widget,
        Widget::Panel { clip, scrollable, .. } if *clip || *scrollable
    ) || matches!(widget, Widget::VirtualList { .. })
}

/// Follows the transforms and masks around the nodes of a layout, which come
/// parents first and each with its children.
#[derive(Default)]
pub(crate) struct PaintScopes {
    open: Vec<Open>,
    /// In a turned node: what each node cuts its children off at, before
    /// turning (`None`: nothing).
    clips: BTreeMap<NodeId, Option<Rect>>,
}

struct Open {
    node: NodeId,
    turned: Option<Turned>,
    mask: Option<PlacedMask>,
}

#[derive(Clone, Copy)]
struct Turned {
    /// Of everything from here out.
    matrix: PaintMatrix,
    /// Where the outermost transform is cut off.
    outer: Rect,
}

impl Turned {
    fn place(&self, rect: Option<Rect>) -> Rect {
        match rect {
            Some(rect) => self.matrix.bounds(rect).intersection(self.outer),
            None => self.outer,
        }
    }
}

/// Where one node paints.
#[derive(Clone)]
pub(crate) struct PaintPlace {
    turned: Option<Turned>,
    /// What the node is cut off at, before turning.
    clip: Option<Rect>,
}

impl PaintPlace {
    /// Outside any transform.
    pub fn flat(entry: &LayoutEntry) -> Self {
        Self {
            turned: None,
            clip: Some(entry.paint_clip),
        }
    }
    /// The clip the node paints under, on the screen.
    pub fn clip(&self) -> Rect {
        self.on_screen(self.clip)
    }
    /// A clip within the node, on the screen.
    pub fn clip_to(&self, rect: Rect) -> Rect {
        let clip = self.clip.map_or(rect, |clip| clip.intersection(rect));
        self.on_screen(Some(clip))
    }
    fn on_screen(&self, rect: Option<Rect>) -> Rect {
        match &self.turned {
            Some(turned) => turned.place(rect),
            None => rect.unwrap_or(Rect::ZERO),
        }
    }
    pub fn shows(&self) -> bool {
        let clip = self.clip();
        clip.width > 0.0 && clip.height > 0.0
    }
    /// The node's entry with clips that fit its own coordinates.
    pub fn entry(&self, entry: &LayoutEntry) -> LayoutEntry {
        let mut entry = entry.clone();
        if self.turned.is_some() {
            let clip = self.clip.unwrap_or(entry.rect);
            entry.paint_clip = clip;
            entry.clip = clip.intersection(entry.rect);
        }
        entry
    }
    /// Puts the clips that the node itself pushed on the screen.
    pub fn place_clips(&self, commands: &mut [PaintCommand]) {
        if self.turned.is_none() {
            return;
        }
        for command in commands {
            if let PaintCommand::PushClip(rect) = command {
                *rect = self.clip_to(*rect);
            }
        }
    }
}

impl PaintScopes {
    /// Closes what `node` is not in, opens what it brings, and tells where it
    /// paints.
    pub fn enter(
        &mut self,
        ui: &Ui,
        node: &UiNode,
        entry: &LayoutEntry,
        out: &mut dyn FnMut(PaintCommand),
    ) -> PaintPlace {
        if !self.open.is_empty() {
            while let Some(last) = self.open.last()
                && !ui.is_within(node, last.node)
            {
                self.close(out);
            }
        }
        let mut turned = self.open.iter().rev().find_map(|open| open.turned);
        // What the parent cuts this node off at.
        let mut around = match turned {
            Some(_) => node.parent.and_then(|id| *self.clips.get(&id)?),
            None => Some(entry.parent_clip),
        };
        if node.paint_transform.is_some() || node.mask.is_some() {
            if let Some(transform) = &node.paint_transform {
                let matrix = transform.matrix(entry.rect);
                out(PaintCommand::PushTransform(matrix));
                turned = Some(match turned {
                    Some(outer) => Turned {
                        matrix: matrix.then(&outer.matrix),
                        outer: outer.place(around),
                    },
                    None => Turned {
                        matrix,
                        outer: entry.parent_clip,
                    },
                });
                around = None;
            }
            if let Some(mask) = node.mask {
                out(PaintCommand::PushMask {
                    image: mask.image,
                    rect: entry.rect,
                    source: mask.source,
                });
            }
            self.open.push(Open {
                node: node.id,
                turned: turned.filter(|_| node.paint_transform.is_some()),
                mask: node.mask.map(|mask| PlacedMask {
                    mask,
                    rect: entry.rect,
                    matrix: turned.map(|turned| turned.matrix),
                }),
            });
        }
        if turned.is_none() {
            return PaintPlace::flat(entry);
        }
        let own = around.map_or(entry.rect, |around| around.intersection(entry.rect));
        let children = if clips_children(&node.widget) {
            Some(own)
        } else {
            around
        };
        self.clips.insert(node.id, children);
        PaintPlace {
            turned,
            clip: if node.paint_overflow {
                around
            } else {
                Some(own)
            },
        }
    }

    /// Paints the scroll bar of a node over what is in it: turned and masked
    /// like the node, whatever its children are.
    pub fn paint_bar(&mut self, ui: &Ui, bar: &Bar, out: &mut Vec<PaintCommand>) {
        let Some(node) = ui.node(bar.node) else {
            return;
        };
        while let Some(last) = self.open.last()
            && !ui.is_within(node, last.node)
        {
            self.close(&mut |command| out.push(command));
        }
        let first = out.len();
        ui.paint_scroll_bar(bar, out);
        if let Some(turned) = self.open.iter().rev().find_map(|open| open.turned) {
            for command in &mut out[first..] {
                if let PaintCommand::PushClip(rect) = command {
                    *rect = turned.place(Some(*rect));
                }
            }
        }
    }

    pub fn close_all(&mut self, out: &mut dyn FnMut(PaintCommand)) {
        while !self.open.is_empty() {
            self.close(out);
        }
    }

    fn close(&mut self, out: &mut dyn FnMut(PaintCommand)) {
        let Some(last) = self.open.pop() else {
            return;
        };
        if last.mask.is_some() {
            out(PaintCommand::PopMask);
        }
        if last.turned.is_some() {
            out(PaintCommand::PopTransform);
        }
        if self.open.iter().all(|open| open.turned.is_none()) {
            self.clips.clear();
        }
    }
}

impl Ui {
    fn is_within(&self, node: &UiNode, ancestor: NodeId) -> bool {
        let mut at = Some(node);
        while let Some(node) = at {
            if node.id == ancestor {
                return true;
            }
            at = node.parent.and_then(|parent| self.node(parent));
        }
        false
    }
}
