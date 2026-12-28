//! What an entity looks like: cameras, meshes, animations, sprites, lights
//! and text.
//!
//! These are plain data. A renderer draws them; Quasar's own is the
//! standard render plugin in `quasar-render-standard` (the
//! umbrella feature `render`), which the game window and the editor's
//! viewport both use, so a scene looks the same in both. Sizes are in
//! world units, angles in degrees, colours linear RGBA, and asset paths
//! relative to the game's asset folder.
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

use crate::GlobalTransform;
use crate::animator::{Animator, FindClips};
use crate::layers::LayerState;
use crate::sprites::SpriteClip;
use quasar_animation::{Blend, Marker, Matched, Mix, MixPart, passed};
use quasar_math::Vec3;

/// How a [`Camera`] projects the world.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Projection {
    /// 3D: `fov_y` is the vertical field of view in degrees.
    Perspective {
        #[serde(default = "fov_y")]
        fov_y: f32,
        #[serde(default = "near")]
        near: f32,
        #[serde(default = "far")]
        far: f32,
    },
    /// 2D (or isometric): `height` world units fit the view vertically.
    Orthographic {
        #[serde(default = "height")]
        height: f32,
        #[serde(default)]
        near: f32,
        #[serde(default = "far_2d")]
        far: f32,
    },
}

// What a scene that leaves a field out gets.
fn fov_y() -> f32 {
    60.0
}
fn near() -> f32 {
    0.1
}
fn far() -> f32 {
    500.0
}
fn height() -> f32 {
    10.0
}
fn far_2d() -> f32 {
    1000.0
}

impl Default for Projection {
    fn default() -> Self {
        Self::Perspective {
            fov_y: fov_y(),
            near: near(),
            far: far(),
        }
    }
}

/// A view into the world. It looks along its transform's -Z with +Y up.
/// The active camera with the lowest `order` draws the game window.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Camera {
    pub projection: Projection,
    /// What the view shows where nothing is drawn.
    pub clear_color: [f32; 4],
    /// Light on everything, also where no `Light` reaches: how dark the
    /// shadows are.
    pub ambient: [f32; 3],
    pub order: i32,
    pub active: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            projection: Projection::default(),
            clear_color: [0.07, 0.09, 0.12, 1.0],
            ambient: [0.34, 0.36, 0.4],
            order: 0,
            active: true,
        }
    }
}

impl Camera {
    /// A 2D camera showing `height` world units vertically, from 0 to
    /// 1000 units in front of it (put it at z = 100 to see z = 0).
    pub fn orthographic(height: f32) -> Self {
        Self {
            projection: Projection::Orthographic {
                height,
                near: 0.0,
                far: far_2d(),
            },
            ..Self::default()
        }
    }

    /// Where a pixel of the picture looks from, and which way: from the
    /// camera's `place`, for a window of `size` pixels.
    pub fn ray(&self, place: &GlobalTransform, pixel: [f32; 2], size: [f32; 2]) -> (Vec3, Vec3) {
        let across = 2.0 * pixel[0] / size[0].max(1.0) - 1.0;
        let up = 1.0 - 2.0 * pixel[1] / size[1].max(1.0);
        let shape = size[0].max(1.0) / size[1].max(1.0);
        let (from, way) = match self.projection {
            Projection::Perspective { fov_y, .. } => {
                let half = (fov_y.to_radians() / 2.0).tan();
                (
                    Vec3::ZERO,
                    Vec3::new(across * half * shape, up * half, -1.0),
                )
            }
            Projection::Orthographic { height, .. } => {
                let half = height / 2.0;
                (
                    Vec3::new(across * half * shape, up * half, 0.0),
                    Vec3::NEG_Z,
                )
            }
        };
        let way = place.0.transform_vector3(way).normalize_or(Vec3::NEG_Z);
        (place.0.transform_point3(from), way)
    }
}

/// A built-in shape, or a glTF model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// A 1x1x1 cube centred on the origin.
    #[default]
    Cube,
    /// A sphere of diameter 1.
    Sphere,
    /// A cylinder of diameter 1 and height 1, along Y.
    Cylinder,
    /// A 1x1 square in the XZ plane facing +Y (floors).
    Plane,
    /// A 1x1 square in the XY plane facing +Z (signs, cards).
    Quad,
    /// A `.gltf` or `.glb` file in the asset folder, or a `.model.json` that
    /// gives it the clips of other models.
    Model(String),
}

/// Draws a shape at the entity's transform.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Mesh {
    pub shape: Shape,
    /// Base colour; multiplies the texture.
    pub color: [f32; 4],
    /// An image in the asset folder, or empty.
    pub texture: String,
    /// Light the mesh gives off (linear RGB).
    pub emissive: [f32; 3],
    /// Ignore lights: draw in its own colour.
    pub unlit: bool,
    /// Whether it casts shadows and shadows fall on it.
    pub shadows: bool,
    /// See-through things draw from far to near. One on a higher layer draws
    /// over those on lower ones, whatever its distance. Solid things ignore
    /// it.
    pub layer: i32,
}

impl Default for Mesh {
    fn default() -> Self {
        Self {
            shape: Shape::Cube,
            color: [0.8, 0.8, 0.8, 1.0],
            texture: String::new(),
            emissive: [0.0; 3],
            unlit: false,
            shadows: true,
            layer: 0,
        }
    }
}

/// Plays an animation of the entity's model ([`Shape::Model`]), or of its
/// [`Sprite`]'s sheet.
///
/// Set [`Animation::clip`] to change to another clip; the old one fades into
/// it. [`AnimationState`], added along with this, tells how far it is.
/// [`AnimationLayers`](crate::AnimationLayers) plays more clips on parts of
/// the model.
///
/// ```
/// use quasar_components::render::{Animation, AnimationState};
/// use quasar_ecs::prelude::*;
/// /// Goes back to standing once the jump is over.
/// fn land(mut players: Query<(&mut Animation, &AnimationState)>) {
///     for (mut animation, state) in &mut players {
///         if animation.clip == "Jump" && state.finished() {
///             animation.play("Idle");
///         }
///     }
/// }
/// # let _ = land;
/// ```
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(AnimationState)]
#[serde(default)]
pub struct Animation {
    /// The clip's name in the model or sheet file; empty plays its first one.
    pub clip: String,
    /// How fast it plays; 2 is twice as fast.
    pub speed: f32,
    /// Start over at the end, instead of holding the last pose.
    pub looping: bool,
    pub playing: bool,
    /// Seconds the previous clip takes to fade into this one. Sprites change
    /// at once.
    pub fade: f32,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            clip: String::new(),
            speed: 1.0,
            looping: true,
            playing: true,
            fade: 0.2,
        }
    }
}

impl Animation {
    /// Plays `clip`, over and over.
    pub fn new(clip: impl Into<String>) -> Self {
        Self {
            clip: clip.into(),
            ..Self::default()
        }
    }

    /// Changes to `clip`, over and over. Playing it already changes nothing.
    pub fn play(&mut self, clip: &str) {
        self.set(clip, true);
    }

    /// Changes to `clip`, holding its last pose at the end.
    pub fn play_once(&mut self, clip: &str) {
        self.set(clip, false);
    }

    fn set(&mut self, clip: &str, looping: bool) {
        if self.clip != clip {
            self.clip = clip.to_owned();
        }
        self.looping = looping;
        self.playing = true;
    }
}

/// Where an [`Animation`] is. Written every tick.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize)]
pub struct AnimationState {
    /// The clip that plays.
    pub clip: String,
    /// Seconds into it.
    pub time: f32,
    /// Its length in seconds; 0 until the model is loaded. For a blend, how
    /// long a round of its clips takes now.
    pub duration: f32,
    /// What a blend of the [`Animator`] plays; empty for a clip.
    pub mix: Mix,
    /// What motion matching of the [`Animator`] plays, or empty. The time and
    /// the duration are then those of the clip it is in now.
    pub matched: Matched,
    /// The clip that fades out, and where it is.
    pub previous: Option<(String, f32)>,
    /// How much of the pose is the new clip's, 0 to 1.
    pub weight: f32,
    /// What plays on parts of the model, from its
    /// [`AnimationLayers`](crate::AnimationLayers).
    pub layers: Vec<LayerState>,
    #[serde(skip)]
    pub(crate) started: bool,
    /// Plays the same clip again, fading over from where it is.
    #[serde(skip)]
    pub(crate) again: bool,
    #[serde(skip)]
    looping: bool,
    /// Whether `previous` starts over at its end.
    #[serde(skip)]
    previous_loops: bool,
    #[serde(skip)]
    previous_mix: Mix,
    #[serde(skip)]
    previous_matched: Matched,
    #[serde(skip)]
    previous_duration: f32,
    /// The last step; nothing while it stands still.
    #[serde(skip)]
    pub(crate) last: Option<LastStep>,
}

/// How a clip moved on in a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Went {
    from: f32,
    /// How often it started over, less than 0 when it plays backwards.
    rounds: i32,
}

impl Went {
    /// The time a part of the step earlier.
    fn back(self, time: f32, length: f32, part: f32) -> f32 {
        let way = time - self.from + self.rounds as f32 * length;
        let time = time - way * part;
        if self.rounds == 0 || length <= 0.0 {
            time
        } else {
            time.rem_euclid(length)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LastStep {
    /// The clip has just been started.
    new: bool,
    back: bool,
    clip: Went,
    previous: Went,
    /// How much [`AnimationState::weight`] grew.
    weight: f32,
}

/// A clip that an [`AnimationState`] is made of, and how it went on in the
/// last step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipStep<'a> {
    pub clip: &'a str,
    /// How much of the pose it is. All together are 1.
    pub weight: f32,
    /// The time in the clip before the step.
    pub from: f32,
    /// The time in it now.
    pub to: f32,
    /// How often it started over on the way, less than 0 when backwards.
    pub rounds: i32,
}

/// Keeps an entity on a bone of an animated model: a sword in a hand, a hat
/// on a head, a camera behind the eyes. Make it a child of the entity with
/// the model's [`Mesh`]; its [`Transform`] then counts from the bone.
///
/// ```json
/// {"id": "sword", "parent": "knight", "components": {
///     "OnBone": {"bone": "hand.R"}, "Transform": {}, "Mesh": {"shape": {"model": "sword.glb"}}}}
/// ```
///
/// It follows where the bone is and how it is turned, not its size. This is
/// about what is seen: like the pose itself, it changes with every frame, and
/// [`GlobalTransform`] and physics know nothing of it.
/// [`DrawnTransforms`](crate::DrawnTransforms) has the place.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnBone {
    /// The bone's name in the model file. Any other node of the model works too.
    pub bone: String,
}

impl OnBone {
    pub fn new(bone: impl Into<String>) -> Self {
        Self { bone: bone.into() }
    }
}

/// The clips of one of the two that fade over.
fn clips_of<'a>(
    clip: &'a str,
    (mix, matched): (&'a Mix, &'a Matched),
    time: f32,
    length: f32,
    went: Option<Went>,
    weight: f32,
) -> impl Iterator<Item = ClipStep<'a>> {
    let Went { from, rounds } = went.unwrap_or(Went {
        from: time,
        rounds: 0,
    });
    let alone = (mix.is_empty() && matched.is_empty()).then_some(ClipStep {
        clip,
        weight,
        from,
        to: time,
        rounds,
    });
    let parts = mix.parts().iter().filter(|p| p.weight() > 0.0);
    let parts = parts.map(move |p| ClipStep {
        clip: p.clip(),
        weight: weight * p.weight(),
        from: p.time(from / length),
        to: p.time(time / length),
        rounds: if p.speed() < 0.0 { -rounds } else { rounds },
    });
    let moments = matched.parts().map(move |(p, share)| ClipStep {
        clip: p.clip(),
        weight: weight * share,
        from: p.from(),
        to: p.time(),
        rounds: p.rounds(),
    });
    alone.into_iter().chain(parts).chain(moments)
}

impl AnimationState {
    /// A state `time` seconds into `clip`, for drawing a chosen moment.
    pub fn at(clip: impl Into<String>, time: f32) -> Self {
        Self {
            clip: clip.into(),
            time,
            weight: 1.0,
            started: true,
            ..Self::default()
        }
    }

    /// Whether a clip that doesn't loop has reached its end.
    pub fn finished(&self) -> bool {
        self.duration > 0.0 && self.time >= self.duration
    }

    /// Plays the clip again from its start.
    pub fn restart(&mut self) {
        self.time = 0.0;
        self.started = false;
    }

    /// Moves on by `seconds`. `animator` has the blends that `animation` can
    /// name, and `clips` finds a clip's length.
    pub fn advance(
        &mut self,
        animation: &Animation,
        seconds: f32,
        animator: Option<&Animator>,
        clips: impl FindClips,
    ) {
        self.step(animation, seconds, animation.fade, animator, &clips);
    }

    /// Moves a sprite's animation on by `seconds`, and gives the events of
    /// its clip it came past.
    pub fn advance_sprite<'a>(
        &mut self,
        animation: &Animation,
        seconds: f32,
        clip: Option<&'a SpriteClip>,
    ) -> Vec<&'a str> {
        let new = self.clip != animation.clip || !self.started;
        let before = if new { 0.0 } else { self.time };
        let length = |_: &str| clip.map(SpriteClip::duration);
        self.step(animation, seconds, 0.0, None, &length);
        let Some(clip) = clip.filter(|c| animation.playing && !c.events.is_empty()) else {
            return Vec::new();
        };
        let count = clip.frames.len() as i64;
        let from = clip.place_at(before) as i64;
        // Frames it went on by, also over whole rounds.
        let mut moved = clip.place_at(self.time) as i64 - from;
        if animation.looping && self.duration > 0.0 {
            let after = before + seconds * animation.speed;
            moved += ((after - self.time) / self.duration).round() as i64 * count;
        }
        let most = 4 * count;
        let start = new.then_some(from);
        let passed = (1..=moved.abs().min(most)).map(|i| from + i * moved.signum());
        start
            .into_iter()
            .chain(passed)
            .filter_map(|i| clip.events.get(&(i.rem_euclid(count) as u32)))
            .map(String::as_str)
            .collect()
    }

    /// The `markers` of its clip that the last step came past.
    pub fn passed<'a>(&self, markers: &'a [Marker]) -> Vec<&'a Marker> {
        let Some(last) = self.last else {
            return Vec::new();
        };
        if !self.matched.is_empty() {
            return self.matched.passed(markers);
        }
        // What is at the very start counts too.
        let from = if last.new { -1.0 } else { last.clip.from };
        let around = last.clip.rounds != 0;
        let Some(part) = self.mix.main() else {
            return passed(markers, from, self.time, last.back, around);
        };
        // The markers are in the time of the clip, which can be backwards.
        let backwards = part.speed() < 0.0;
        let at = |time: f32| part.time(time / self.duration);
        let from = match (last.new, backwards) {
            (false, _) => at(from),
            (true, false) => -1.0,
            (true, true) => part.length() + 1.0,
        };
        let back = last.back != backwards;
        passed(markers, from, at(self.time), back, around)
    }

    /// The clip whose events count: its own, the main one of a blend, or the
    /// one that motion matching is in.
    pub fn main_clip(&self) -> &str {
        match self.matched.now() {
            Some(now) => now.clip(),
            None => self.mix.main().map_or(&self.clip, MixPart::clip),
        }
    }

    /// Every clip that the pose is made of now: those that fade out, then
    /// its own. Blend them in this order.
    pub fn clips(&self) -> impl Iterator<Item = ClipStep<'_>> {
        let last = self.last;
        let weight = self.weight.clamp(0.0, 1.0);
        let own = match self.previous {
            Some(_) => weight * weight * (3.0 - 2.0 * weight),
            None => 1.0,
        };
        let previous = self.previous.as_ref().map(|(clip, time)| {
            let went = last.map(|l| l.previous);
            let length = self.previous_duration;
            let plays = (&self.previous_mix, &self.previous_matched);
            clips_of(clip, plays, *time, length, went, 1.0 - own)
        });
        let went = last.map(|l| l.clip);
        let now = clips_of(
            &self.clip,
            (&self.mix, &self.matched),
            self.time,
            self.duration,
            went,
            own,
        );
        previous.into_iter().flatten().chain(now)
    }

    /// The state before a part of the last step, from 0 (all of it is done)
    /// to 1: to draw what changes in ticks smoothly in between.
    pub fn before(&self, part: f32) -> Self {
        let mut out = self.clone();
        out.go_back(part.clamp(0.0, 1.0));
        out
    }

    fn go_back(&mut self, part: f32) {
        for layer in &mut self.layers {
            layer.weight -= layer.grew * part;
            layer.state.go_back(part);
        }
        self.mix.go_back(part);
        self.previous_mix.go_back(part);
        self.matched.go_back(part);
        self.previous_matched.go_back(part);
        let Some(last) = self.last.filter(|_| part > 0.0) else {
            return;
        };
        self.time = last.clip.back(self.time, self.duration, part);
        if let Some((_, time)) = &mut self.previous {
            *time = last.previous.back(*time, self.previous_duration, part);
            self.weight -= last.weight * part;
        }
    }

    /// Stands still in this step.
    pub(crate) fn rest(&mut self) {
        self.last = None;
        self.matched.rest();
        self.previous_matched.rest();
    }

    pub(crate) fn step(
        &mut self,
        animation: &Animation,
        seconds: f32,
        fade: f32,
        animator: Option<&Animator>,
        clips: &impl FindClips,
    ) {
        // How long a clip or a blend is now. In a blend that got longer or
        // shorter, all stays at the same part of a round.
        let find = |clip: &str, mix: &mut Mix, time: &mut f32, before: f32| {
            let Some((animator, blend)) = animator.and_then(|a| Some((a, a.blends.get(clip)?)))
            else {
                mix.clear();
                return clips.length(clip).unwrap_or(0.0);
            };
            mix.update(blend, &animator.parameters, |clip| clips.length(clip));
            let length = mix.duration();
            if before > 0.0 {
                *time *= length / before;
            }
            length
        };
        let new = self.clip != animation.clip || !self.started || self.again;
        if self.weight >= 1.0 {
            self.previous = None;
        }
        if new {
            let fades = self.started && fade > 0.0;
            self.previous = fades.then(|| (std::mem::take(&mut self.clip), self.time));
            self.weight = if fades { 0.0 } else { 1.0 };
            self.previous_loops = self.looping;
            self.previous_duration = std::mem::take(&mut self.duration);
            self.previous_mix = std::mem::take(&mut self.mix);
            self.previous_matched = std::mem::take(&mut self.matched);
            self.clip.clone_from(&animation.clip);
            self.time = 0.0;
            self.started = true;
            self.again = false;
        }
        self.looping = animation.looping;
        self.last = None;
        let how = animator.and_then(|a| Some((a.matching(&self.clip)?, &a.parameters)));
        let moments = how.and_then(|(how, _)| clips.moments(how));
        if let Some((how, parameters)) = how {
            self.mix.clear();
            if let Some(moments) = &moments {
                let seconds = match animation.playing {
                    true => seconds * animation.speed,
                    false => 0.0,
                };
                if animation.playing || self.matched.is_empty() {
                    let wanted = how.wanted(parameters);
                    self.matched.advance(seconds, moments, wanted);
                } else {
                    self.matched.rest();
                }
            } else {
                // The first clip that is there.
                self.matched.clear();
                let first = how.clips.iter().find(|c| clips.length(c).is_some());
                let alone = first.map(|c| Blend::default().with([], c.as_str()));
                let length = |clip: &str| clips.length(clip);
                (self.mix).update(&alone.unwrap_or_default(), parameters, length);
                self.duration = self.mix.duration();
            }
        } else {
            self.matched.clear();
            self.duration = find(&self.clip, &mut self.mix, &mut self.time, self.duration);
        }
        if self.previous_matched.now().is_some() {
            if animation.playing {
                let seconds = seconds * animation.speed;
                self.previous_matched.go_on(seconds, animation.fade);
            } else {
                self.previous_matched.rest();
            }
        } else if let Some((clip, time)) = &mut self.previous {
            let before = self.previous_duration;
            self.previous_duration = find(clip, &mut self.previous_mix, time, before);
        }
        if !animation.playing {
            return;
        }
        let step = seconds * animation.speed;
        let go = |time: &mut f32, length: f32, looping: bool| {
            let from = *time;
            let to = from + step;
            if !looping {
                *time = to.clamp(0.0, length);
                return Went { from, rounds: 0 };
            }
            *time = to.rem_euclid(length);
            let rounds = ((to - *time) / length).round() as i32;
            Went { from, rounds }
        };
        let mut last = LastStep {
            new,
            back: step < 0.0,
            clip: Went::default(),
            previous: Went::default(),
            weight: 0.0,
        };
        if let Some((_, time)) = &mut self.previous {
            if self.previous_duration > 0.0 {
                let before = self.weight;
                self.weight = (before + seconds / fade.max(1e-3)).min(1.0);
                last.weight = self.weight - before;
                last.previous = go(time, self.previous_duration, self.previous_loops);
            } else {
                self.weight = 1.0;
                self.previous = None;
            }
        }
        if let Some(now) = self.matched.now() {
            (self.time, self.duration) = (now.time(), now.length());
            last.clip = Went {
                from: now.from(),
                rounds: now.rounds(),
            };
            self.last = Some(last);
        } else if self.duration > 0.0 {
            last.clip = go(&mut self.time, self.duration, animation.looping);
            self.last = Some(last);
        }
    }
}

/// A flat picture facing +Z, `size` world units, drawn unlit (2D games
/// look along -Z with an orthographic [`Camera`]). Higher `layer`s draw on
/// top of lower ones at the same depth.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Sprite {
    /// A PNG in the asset folder, a sheet (`.sprites.json`, see
    /// [`SpriteSheet`](crate::sprites::SpriteSheet)), or empty for a plain
    /// rectangle.
    pub image: String,
    /// Which frame of a sheet it shows, from 0. An [`Animation`] on the same
    /// entity sets it.
    pub frame: u32,
    /// The part of a PNG it shows: left, top, width and height in pixels.
    /// All zero is all of it.
    pub area: [f32; 4],
    /// Blend between pixels; turn it off for pixel art.
    pub smooth: bool,
    pub size: [f32; 2],
    pub tint: [f32; 4],
    pub layer: i32,
    /// Mirror the picture.
    pub flip_x: bool,
    pub flip_y: bool,
    /// In a scene with [`Lighting2d`](crate::Lighting2d): how brightly it
    /// can be seen in the dark, from 0 to 1. It doesn't light what is around
    /// it; add a [`Light2d`](crate::Light2d) for that.
    pub glow: f32,
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            image: String::new(),
            frame: 0,
            area: [0.0; 4],
            smooth: true,
            size: [1.0, 1.0],
            tint: [1.0; 4],
            layer: 0,
            flip_x: false,
            flip_y: false,
            glow: 0.0,
        }
    }
}

/// The kind of a [`Light`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    /// Sunlight along the transform's -Z everywhere.
    #[default]
    Directional,
    /// From the entity's position in every direction, out to `range`.
    Point,
    /// A cone along the transform's -Z of `angle` degrees, out to `range`.
    Spot,
}

/// Lights meshes.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Light {
    pub kind: LightKind,
    /// Linear RGB.
    pub color: [f32; 3],
    pub intensity: f32,
    /// Point and spot lights: how far the light reaches.
    pub range: f32,
    /// Spot lights: the cone's full angle in degrees.
    pub angle: f32,
    /// Whether things cast shadows in this light.
    pub shadows: bool,
    /// Directional lights: how far from the camera shadows are drawn.
    /// Shorter is sharper.
    pub shadow_distance: f32,
    /// Point and spot lights: how fine the shadows are, against 1 for others
    /// that light as much of the picture. Less leaves more for others.
    pub shadow_detail: f32,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            kind: LightKind::Directional,
            color: [1.0, 0.97, 0.92],
            intensity: 1.0,
            range: 10.0,
            angle: 45.0,
            shadows: true,
            shadow_distance: 60.0,
            shadow_detail: 1.0,
        }
    }
}

/// A line of text facing +Z, drawn unlit; `size` is its height in world
/// units.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Text {
    pub text: String,
    pub size: f32,
    pub color: [f32; 4],
}

impl Default for Text {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            size: 0.5,
            color: [1.0; 4],
        }
    }
}

/// Where a scene is looked at from while a tool shows it without running it
/// (a resource). What loads around the camera then also loads around this,
/// in `Extract`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviewEye {
    pub position: [f32; 3],
    /// Load all of it at once, for a picture.
    pub wait: bool,
}

/// Models whose [`Animation`] plays while a tool shows the scene without
/// running it, and for how many seconds by now (a resource). One that doesn't
/// loop starts over after a moment.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct PreviewAnimations(pub std::collections::BTreeMap<Entity, f32>);
