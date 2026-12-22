//! Sprite sheets in a running game: [`SpritePlugin`] reads the sheets that
//! [`Sprite`]s name, plays their [`Animation`]s and sends their
//! [`AnimationEvent`]s. The standard renderer adds it and draws the frame
//! each sprite is at.
//!
//! Animations move on with the ticks, also on a server that draws nothing,
//! so a hit can count from the moment the sword is down.
//!
//! ```
//! use quasar_ecs::prelude::*;
//! use quasar_systems::sprites::AnimationEvent;
//!
//! fn step_sounds(mut events: MessageReader<AnimationEvent>) {
//!     for event in events.read().filter(|e| e.event == "step") {
//!         println!("{} put a foot down", event.entity);
//!     }
//! }
//! # let _ = step_sounds;
//! ```
pub use quasar_components::render::{Animation, AnimationState, Sprite};
pub use quasar_components::sprites::{AnimationEvent, SpriteClip, SpriteSheet};

use crate::files::Files;
use quasar_components::AssetRoot;
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PostTick};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// How the name of a sheet file ends.
pub const SHEET: &str = ".sprites.json";

/// The sheets that were read (a resource).
#[derive(Resource, Default)]
pub struct SpriteSheets {
    files: Files<Arc<SpriteSheet>>,
}

/// The width and height of a PNG, from its first bytes.
fn picture_size(path: &Path) -> Result<[u32; 2], String> {
    use std::io::Read;
    let mut head = [0; 24];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map_err(|e| e.to_string())?;
    if !head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("not a PNG".into());
    }
    let number = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    Ok([number(16), number(20)])
}

impl SpriteSheets {
    /// The sheet in the file `name` of the asset folder `root`, or `None`
    /// when it can't be used. A file that changes is read again.
    pub fn get(&mut self, root: &Path, name: &str) -> Option<Arc<SpriteSheet>> {
        let read = |json: &str| {
            let mut sheet: SpriteSheet = serde_json::from_str(json).map_err(|e| e.to_string())?;
            let size = picture_size(&root.join(&sheet.image))
                .map_err(|e| format!("{}: {e}", sheet.image))?;
            sheet.fit(size)?;
            Ok(Arc::new(sheet))
        };
        self.files.get(root, name, "sprites", read).cloned()
    }

    /// Why sheets could not be used, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files.problems()
    }
}

/// Plays the [`Animation`]s of [`Sprite`]s. The standard render plugin adds
/// it; a server that wants their events adds it too.
pub struct SpritePlugin;

impl SpritePlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<SpriteSheets>() {
            app.add_plugins(Self);
        }
    }
}

/// The systems that choose sprites' frames, in `PostTick` and `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpriteSystems;

impl Plugin for SpritePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<SpriteSheets>()
            .add_message::<AnimationEvent>()
            .add_systems(PostTick, animate.in_set(SpriteSystems))
            .add_systems(Extract, preview.in_set(SpriteSystems));
    }
}

fn animate(
    root: Res<AssetRoot>,
    clock: Res<Clock>,
    mut sheets: ResMut<SpriteSheets>,
    mut sprites: Query<(Entity, &mut Sprite, &Animation, &mut AnimationState)>,
    mut events: MessageWriter<AnimationEvent>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    // In an order that is the same in every run.
    let mut all: Vec<_> = sprites
        .iter_mut()
        .filter(|(_, sprite, ..)| sprite.image.ends_with(SHEET))
        .collect();
    all.sort_unstable_by_key(|(entity, ..)| *entity);
    for (entity, mut sprite, animation, mut state) in all {
        let sheet = sheets.get(&root.0, &sprite.image);
        let clip = sheet.as_ref().and_then(|s| s.clip(&animation.clip));
        for event in state.advance_sprite(animation, seconds, clip) {
            events.write(AnimationEvent {
                entity,
                clip: animation.clip.clone(),
                event: event.to_owned(),
            });
        }
        show(&mut sprite, clip, state.time);
    }
}

fn show(sprite: &mut Mut<'_, Sprite>, clip: Option<&SpriteClip>, time: f32) {
    if let Some(frame) = clip.and_then(|c| c.frame_at(time))
        && sprite.frame != frame
    {
        sprite.frame = frame;
    }
}

/// Plays the animations of a scene that is shown but not played, as in the
/// editor.
fn preview(
    root: Res<AssetRoot>,
    time: Option<Res<FrameTime>>,
    clock: Res<Clock>,
    mut since: Local<Option<Instant>>,
    mut sheets: ResMut<SpriteSheets>,
    mut sprites: Query<(&mut Sprite, &Animation)>,
) {
    if time.is_none_or(|t| t.frame > 0) || clock.tick() > 0 {
        return;
    }
    let passed = since.get_or_insert_with(Instant::now).elapsed();
    for (mut sprite, animation) in &mut sprites {
        if !sprite.image.ends_with(SHEET) {
            continue;
        }
        let sheet = sheets.get(&root.0, &sprite.image);
        let clip = sheet.as_ref().and_then(|s| s.clip(&animation.clip));
        let length = clip.map_or(0.0, SpriteClip::duration);
        let time = if animation.playing && length > 0.0 {
            (passed.as_secs_f32() * animation.speed).rem_euclid(length)
        } else {
            0.0
        };
        show(&mut sprite, clip, time);
    }
}
