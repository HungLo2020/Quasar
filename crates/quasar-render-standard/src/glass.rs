//! Copies of the picture for glass, which shows what is behind it bent and
//! blurred.
use super::StepContext;
use super::objects::Placed;
use quasar_frame::GraphicsResult;
use quasar_math::{Mat4, Vec2, Vec3};
use quasar_render_3d::SceneCopy;
use std::ops::Range;
use vulkanic_gal::TextureView;

/// Most copies in a frame. The farthest glass gets one, which others share
/// that don't overlap it, and the nearest. The rest does without.
const COPIES: usize = 4;

/// A part of the screen, from -1 to 1 each way.
type Area = [Vec2; 2];

const ALL: Area = [Vec2::NEG_ONE, Vec2::ONE];

/// What glass shows of the things behind it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Behind {
    /// The last copy.
    Same,
    /// A new one.
    Copy,
    /// None: it is blended with them.
    Blend,
}

#[derive(Default)]
pub(super) struct Glass {
    copier: Option<SceneCopy>,
    /// Pieces on the screen that are still to be drawn in this frame.
    left: usize,
    copies: usize,
    /// Frames without glass since the last one with some.
    idle: u32,
    /// Where something was drawn since the last copy.
    drawn: Vec<Area>,
}

impl Glass {
    /// Starts a frame.
    pub fn start(&mut self) {
        self.idle = match self.copies {
            0 => self.idle.saturating_add(1),
            _ => 0,
        };
        self.left = 0;
        self.copies = 0;
        self.drawn.clear();
    }

    /// Starts to count, before each [`Self::expect`] of a view.
    pub fn look(&mut self) {
        self.left = 0;
    }

    /// Counts `thing` if it is glass that needs a copy.
    pub fn expect(&mut self, thing: &Placed, view: &Mat4) {
        let needs = thing.is_glass() && meet(&area_of(thing, view), &ALL);
        self.left += usize::from(needs);
    }

    fn behind(&self, area: &Area) -> Behind {
        let old = self.copies == 0 || self.drawn.iter().any(|a| meet(a, area));
        match COPIES - self.copies {
            _ if !old => Behind::Same,
            COPIES => Behind::Copy,
            spare if self.left <= spare => Behind::Copy,
            _ => Behind::Blend,
        }
    }

    /// Splits `things`, which are drawn one after the other, into parts that
    /// show the same behind them.
    pub fn split(&mut self, things: &[&Placed], view: &Mat4) -> Vec<(Range<usize>, Behind)> {
        if self.left == 0 {
            return vec![(0..things.len(), Behind::Same)];
        }
        // Others have drawn since the last time.
        self.drawn = vec![ALL];
        let mut parts = Vec::new();
        let (mut start, mut now) = (0, Behind::Same);
        for (i, thing) in things.iter().enumerate() {
            let area = area_of(thing, view);
            if thing.is_glass() && meet(&area, &ALL) {
                let next = self.behind(&area);
                if next == Behind::Copy || (next == Behind::Blend) != (now == Behind::Blend) {
                    parts.push((start..i, now));
                    (start, now) = (i, next);
                }
                if next == Behind::Copy {
                    self.copies += 1;
                    self.drawn.clear();
                }
                self.left -= 1;
            }
            self.drawn.push(area);
        }
        parts.push((start..things.len(), now));
        parts.retain(|(part, _)| !part.is_empty());
        parts
    }

    /// Copies what is drawn so far.
    pub fn copy(&mut self, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if !SceneCopy::fits(ctx.target) {
            self.copier = None;
            return Ok(());
        }
        let copier = match &mut self.copier {
            Some(copier) => copier,
            none => none.insert(SceneCopy::new(ctx.gpu)?),
        };
        let work = copier.take(ctx.gpu, ctx.target, &ctx.view.view_projection)?;
        ctx.submit(work);
        Ok(())
    }

    pub fn picture(&self) -> Option<&TextureView> {
        self.copier.as_ref()?.picture()
    }

    /// Forgets the copy once there has been no glass for a while. Says when.
    pub fn is_done(&mut self) -> bool {
        self.idle > 60 && self.copier.take().is_some()
    }
}

fn meet(a: &Area, b: &Area) -> bool {
    a[0].cmplt(b[1]).all() && b[0].cmplt(a[1]).all()
}

/// Where `thing` is on the screen, or all of it if it reaches behind the
/// camera.
fn area_of(thing: &Placed, view: &Mat4) -> Area {
    let (min, max) = thing.mesh.local_bounds();
    let (min, max) = (Vec3::from(min), Vec3::from(max));
    let to_clip = *view * thing.model;
    let mut area = [Vec2::MAX, Vec2::MIN];
    for corner in 0..8 {
        let far = Vec3::from_array(std::array::from_fn(|i| f32::from(corner >> i & 1 == 1)));
        let at = to_clip * (min + (max - min) * far).extend(1.0);
        if at.w <= 1e-3 {
            return ALL;
        }
        let at = at.truncate().truncate() / at.w;
        area = [area[0].min(at), area[1].max(at)];
    }
    area
}
