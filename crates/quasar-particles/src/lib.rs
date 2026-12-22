//! Particle effects: smoke, sparks, rain and magic.
//!
//! A [`ParticleEffect`] says what particles look like and how they move. It
//! is plain data, and the same in every way to run it:
//!
//! * [`Clouds`] let out and move the particles of one or more effects at a
//!   place that may move, on the processor. Whoever draws them reads
//!   [`Cloud::live`].
//! * With [`ParticleEffect::many`], [`Clouds`] only let them out, and the
//!   `ParticleSystem` of `quasar-render-3d` moves them on the graphics card,
//!   by the rules of [`Particle::step`].
//! * [`Particle::new`] makes single ones, for a game that lets them out
//!   itself.
//!
//! ```
//! use quasar_math::{Affine3A, Vec3};
//! use quasar_particles::{Clouds, ParticleEffect};
//! use std::sync::Arc;
//!
//! let sparks = ParticleEffect { rate: 100.0, pull: [0.0, -9.0, 0.0], ..Default::default() };
//! let mut clouds = Clouds::default();
//! clouds.play([Arc::new(sparks)], true, || 7);
//! // Each frame, with the seconds that passed and where the torch is.
//! clouds.advance(0.25, &Affine3A::from_translation(Vec3::Y));
//! assert_eq!(clouds.clouds()[0].live.len(), 25);
//! ```
//!
//! In a scene, the `Particles` component does this. Particles are only for
//! show: nothing in a game may depend on them.
mod cloud;
mod effect;

pub use cloud::{Cloud, Clouds, Particle, size_of};
pub use effect::{ParticleEffect, read_effects};

/// The most particles one effect has at a time.
pub const MOST: usize = 20_000;
/// The same, for one with [`ParticleEffect::many`].
pub const MOST_MANY: usize = 1 << 20;
