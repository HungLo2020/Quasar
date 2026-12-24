//! Which tip shows: that of what the mouse or the keyboard is on.
use super::UiScreen;
use quasar_ecs::prelude::*;
use quasar_ui::Vec2;

/// How long the mouse is on something before its tip shows, in seconds.
const TIP_DELAY: f32 = 0.35;

/// Which tip shows, or soon will.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tip {
    of: Option<Entity>,
    time: f32,
}

impl UiScreen {
    /// Whether a part of the UI gets input: with a menu open, only what is
    /// in it.
    fn reachable(&self, mut index: usize) -> bool {
        let Some(menu) = self.ui.modal() else {
            return true;
        };
        loop {
            if self.nodes[index] == menu {
                return true;
            }
            match self.specs[index].parent {
                Some(parent) => index = parent,
                None => return false,
            }
        }
    }

    /// The parts at a point that get input, front to back.
    fn under(&self, point: Vec2) -> impl Iterator<Item = usize> + '_ {
        let entries = self.ui.layout_entries().iter().rev();
        entries
            .filter(move |e| e.clip.contains(point) && e.rect.contains(point))
            .filter_map(|e| self.nodes.iter().position(|n| *n == e.id))
            .filter(|i| self.reachable(*i))
    }

    /// Finds out whose tip to show.
    pub(super) fn update_tip(&mut self, dt: f32) {
        let index = if self.ui.drag().is_some() {
            None
        } else if self.keys {
            let focused = self.ui.focused();
            focused.and_then(|id| self.nodes.iter().position(|n| *n == id))
        } else {
            let pointer = self.ui.pointer().filter(|_| self.pointer_over_any);
            pointer.and_then(|p| self.under(p).next())
        };
        // Its own, or that of the panel it is in.
        let mut index = index;
        while let Some(i) = index
            && self.specs[i].tip.is_none()
        {
            index = self.specs[i].parent;
        }
        let of = index.map(|i| self.specs[i].entity);
        if of == self.tip.of {
            self.tip.time += dt;
        } else {
            // From one tip to the next there is no wait.
            let time = if of.is_some() && self.tip.time >= TIP_DELAY {
                TIP_DELAY
            } else {
                0.0
            };
            self.tip = Tip { of, time };
        }
    }

    /// The part whose tip shows now.
    pub(super) fn tip(&self) -> Option<usize> {
        let of = self.tip.of.filter(|_| self.tip.time >= TIP_DELAY)?;
        let mut specs = self.specs.iter();
        specs.position(|s| s.entity == of)
    }
}
