//! Smoke, sparks, rain and magic.
use crate::Transform;
use quasar_ecs::prelude::*;
pub use quasar_particles::ParticleEffect;
use serde::{Deserialize, Serialize};

/// Lets out particles where the entity is, along its turn and scale.
///
/// What they are like is set right here in [`effect`](Self::effect), or in
/// a file that any number of entities share. The file is JSON with the
/// same fields, or a list of such effects that belong together: the smoke,
/// flames and sparks of a fire, each drawn over the one before.
///
/// ```
/// use quasar_components::particles::Particles;
/// use quasar_components::Transform;
/// use quasar_ecs::prelude::*;
/// # let mut world = World::new();
/// // An explosion that cleans up after itself.
/// world.spawn((
///     Particles::once("effects/explosion.particles.json"),
///     Transform::from_xyz(3.0, 1.0, 0.0),
/// ));
/// ```
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Particles {
    /// An effect file in the asset folder. Without one, `effect` is used.
    pub file: String,
    pub effect: ParticleEffect,
    /// Let out new ones. Setting it again starts the effect over.
    pub playing: bool,
    /// Despawn the entity when the last particle is gone.
    pub despawn: bool,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            file: String::new(),
            effect: ParticleEffect::default(),
            playing: true,
            despawn: false,
        }
    }
}

impl Particles {
    /// The effect in a file.
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Self::default()
        }
    }

    /// The effect in a file, once: the entity is gone when it is over.
    pub fn once(file: impl Into<String>) -> Self {
        Self {
            despawn: true,
            ..Self::new(file)
        }
    }
}

impl From<ParticleEffect> for Particles {
    fn from(effect: ParticleEffect) -> Self {
        Self {
            effect,
            ..Self::default()
        }
    }
}
