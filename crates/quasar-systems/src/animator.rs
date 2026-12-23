//! [`Animator`]s choose what the [`Animation`]s beside them play.
//! [`SpritePlugin`](crate::sprites::SpritePlugin) runs this, for models too.
pub use quasar_components::animator::*;

use quasar_components::render::{Animation, AnimationState};
use quasar_ecs::prelude::*;
use quasar_runtime::Clock;

#[allow(clippy::type_complexity)]
pub(crate) fn choose(
    clock: Res<Clock>,
    mut entities: Query<(
        Entity,
        &mut Animator,
        &mut AnimatorState,
        &mut Animation,
        &mut AnimationState,
    )>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    for (entity, mut animator, mut state, mut animation, mut playing) in &mut entities {
        if animator.is_added()
            && let Some(problem) = animator.problem()
        {
            eprintln!("Animator of {entity}: {problem}");
        }
        // Only a trigger that was used changes it.
        let animator = animator.bypass_change_detection();
        let Some((next, fade)) = state.advance(animator, seconds) else {
            continue;
        };
        if animation.clip == next.clip {
            playing.restart();
        }
        *animation = Animation {
            clip: next.clip.clone(),
            speed: next.speed,
            looping: next.looping,
            playing: true,
            fade,
        };
    }
}
