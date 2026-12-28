//! Scoring choices, also called utility AI.
//!
//! A [`Consideration`] turns a fact into a number from 0 (don't) to 1 (do).
//! [`combine`] makes one score of several, and [`pick`] takes a choice by its
//! score.
//!
//! ```
//! use quasar_decide::score::{Combine, Consideration, Curve, Pick, combine, pick};
//!
//! // Eating is for the hungry, the more so the nearer the food is.
//! let hunger = Consideration::new("hunger", 0.0, 100.0).with_curve(Curve::Power { exponent: 2.0 });
//! let near = Consideration::new("way to food", 30.0, 0.0);
//! let eat = combine(Combine::Product, [hunger.score(90.0), near.score(3.0)].map(|s| (s, 1.0)));
//! assert!(eat > 0.8);
//! let sleep = 0.3;
//! assert_eq!(pick(&[sleep, eat], Pick::Best, None, 0.0, || 0.0), Some(1));
//! ```
use serde::{Deserialize, Serialize};

/// How a score follows a fact. Both go from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Curve {
    #[default]
    Linear,
    /// Above 1, only high values count; below 1, low ones do already.
    Power { exponent: f32 },
    /// Starts and ends gently.
    Smooth,
    /// Goes from 0 to 1 around `middle`, the quicker the higher `steepness` is.
    /// 10 fills the whole range.
    Logistic { middle: f32, steepness: f32 },
    /// 0 below `at`, and 1 from there on.
    Step { at: f32 },
    /// Straight lines between points `[fact, score]`, from left to right.
    Points { points: Vec<[f32; 2]> },
}

impl Curve {
    /// The score for `x`, which is cut to 0 to 1, as the result is.
    pub fn value(&self, x: f32) -> f32 {
        let x = unit(x);
        unit(match self {
            Self::Linear => x,
            Self::Power { exponent } => x.powf(*exponent),
            Self::Smooth => x * x * (3.0 - 2.0 * x),
            Self::Logistic { middle, steepness } => {
                // Moved so that it reaches 0 and 1.
                let at = |x: f32| 1.0 / (1.0 + (-steepness * (x - middle)).exp());
                let (low, high) = (at(0.0), at(1.0));
                if high == low {
                    x
                } else {
                    (at(x) - low) / (high - low)
                }
            }
            Self::Step { at } => f32::from(u8::from(x >= *at)),
            Self::Points { points } => {
                let after = points.partition_point(|p| p[0] <= x);
                match (after.checked_sub(1).map(|i| points[i]), points.get(after)) {
                    (Some(a), Some(b)) => a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]),
                    (Some(p), None) => p[1],
                    (None, Some(p)) => p[1],
                    (None, None) => 0.0,
                }
            }
        })
    }

    pub(crate) fn problem(&self) -> Option<&'static str> {
        let ok = |all: &[f32]| all.iter().all(|v| v.is_finite());
        match self {
            Self::Linear | Self::Smooth => None,
            Self::Power { exponent } => {
                (!ok(&[*exponent]) || *exponent <= 0.0).then_some("the exponent must be above 0")
            }
            Self::Logistic { middle, steepness } => (!ok(&[*middle, *steepness])
                || *steepness <= 0.0)
                .then_some("the steepness must be above 0"),
            Self::Step { at } => (!ok(&[*at])).then_some("'at' must be a number"),
            Self::Points { points } => {
                let rising = points.is_sorted_by(|a, b| a[0] < b[0]);
                (points.is_empty() || !rising || !points.iter().all(|p| ok(p)))
                    .then_some("the points must go from left to right")
            }
        }
    }
}

/// From 0 to 1; what isn't a number is 0.
fn unit(x: f32) -> f32 {
    if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) }
}

fn one() -> f32 {
    1.0
}
fn is_one(x: &f32) -> bool {
    *x == 1.0
}
fn is_linear(curve: &Curve) -> bool {
    *curve == Curve::Linear
}

/// How much one fact speaks for a choice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Consideration<F> {
    pub fact: F,
    /// The fact that scores 0. It may be above `to`, for something that is
    /// better the less there is of it.
    #[serde(default)]
    pub from: f32,
    /// The fact that scores 1.
    #[serde(default = "one")]
    pub to: f32,
    #[serde(default, skip_serializing_if = "is_linear")]
    pub curve: Curve,
    /// How much it counts beside the others of its choice.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub weight: f32,
}

impl<F> Consideration<F> {
    pub fn new(fact: F, from: f32, to: f32) -> Self {
        Self {
            fact,
            from,
            to,
            curve: Curve::Linear,
            weight: 1.0,
        }
    }

    #[must_use]
    pub fn with_curve(mut self, curve: Curve) -> Self {
        self.curve = curve;
        self
    }

    #[must_use]
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    /// The score when the fact is `value`.
    pub fn score(&self, value: f32) -> f32 {
        self.curve
            .value((value - self.from) / (self.to - self.from))
    }
}

/// What the scores of several considerations make together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    /// All have to be fair: they are multiplied, and one that is 0 rules the
    /// choice out. It is the geometric mean, so a choice doesn't score less for
    /// having more considerations.
    #[default]
    Product,
    /// A bad one can be made up for by a good one.
    Average,
    /// The worst one decides.
    Least,
}

/// One score from several with their weights. Without any it is 1.
pub fn combine(how: Combine, scores: impl IntoIterator<Item = (f32, f32)>) -> f32 {
    let scores = scores.into_iter().map(|(s, w)| (unit(s), w.max(0.0)));
    let (mut sum, mut weights, mut least) = (0.0, 0.0, 1.0_f32);
    // Most weigh 1, and those need no logarithm of their own.
    let mut product = 1.0_f32;
    for (score, weight) in scores {
        if weight == 0.0 {
            continue;
        }
        weights += weight;
        least = least.min(score);
        match how {
            Combine::Product if weight == 1.0 => product *= score,
            Combine::Product => sum += weight * score.ln(),
            _ => sum += weight * score,
        }
    }
    if weights == 0.0 {
        return 1.0;
    }
    match how {
        Combine::Product => ((sum + product.ln()) / weights).exp(),
        Combine::Average => sum / weights,
        Combine::Least => least,
    }
}

/// Which choice is taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Pick {
    /// The one with the highest score, and the first of those that are equal.
    #[default]
    Best,
    /// By chance, one of the best so many. A score twice as high is taken twice
    /// as often.
    Weighted { among: u32 },
}

/// The choice to take from `scores`, or `None` if all are 0. What is `running`
/// counts as `sticks` higher, so that it isn't dropped for something that is
/// hardly better. `chance` gives a number from 0 up to 1 and is only asked for
/// [`Pick::Weighted`].
pub fn pick(
    scores: &[f32],
    how: Pick,
    running: Option<usize>,
    sticks: f32,
    chance: impl FnOnce() -> f32,
) -> Option<usize> {
    let score = |i: usize| {
        let bonus = if running == Some(i) { sticks } else { 0.0 };
        (scores[i] > 0.0).then(|| scores[i] + bonus)
    };
    match how {
        Pick::Best => {
            let mut best: Option<(usize, f32)> = None;
            for i in 0..scores.len() {
                if let Some(score) = score(i)
                    && best.is_none_or(|(_, most)| score > most)
                {
                    best = Some((i, score));
                }
            }
            best.map(|(i, _)| i)
        }
        Pick::Weighted { among } => {
            let mut all: Vec<_> = (0..scores.len())
                .filter_map(|i| Some((i, score(i)?)))
                .collect();
            // Stable, so equal ones stay in order.
            all.sort_by(|a, b| b.1.total_cmp(&a.1));
            all.truncate(among.max(1) as usize);
            let mut left = unit(chance()) * all.iter().map(|(_, s)| s).sum::<f32>();
            let last = all.last()?.0;
            let taken = all.iter().find(|(_, score)| {
                left -= score;
                left < 0.0
            });
            Some(taken.map_or(last, |(i, _)| *i))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_go_from_zero_to_one() {
        let points = vec![[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]];
        for curve in [
            Curve::Linear,
            Curve::Power { exponent: 3.0 },
            Curve::Smooth,
            Curve::Logistic {
                middle: 0.3,
                steepness: 10.0,
            },
            Curve::Step { at: 0.5 },
            Curve::Points { points },
        ] {
            assert_eq!(curve.problem(), None);
            let all: Vec<f32> = (-5..=25).map(|i| curve.value(i as f32 / 20.0)).collect();
            assert!(all.is_sorted(), "{curve:?}: {all:?}");
            assert!(all[0].abs() < 1e-6 && (all[30] - 1.0).abs() < 1e-6);
            assert_eq!(curve.value(f32::NAN), curve.value(0.0));
        }
        let points = Curve::Points {
            points: vec![[0.2, 1.0], [0.4, 0.5]],
        };
        assert_eq!([0.0, 0.3, 1.0].map(|x| points.value(x)), [1.0, 0.75, 0.5]);
    }

    #[test]
    fn a_fact_can_count_the_other_way_round() {
        let near = Consideration::new((), 10.0, 0.0);
        let scores = [-5.0, 0.0, 2.5, 10.0, 99.0, f32::NAN].map(|v| near.score(v));
        assert_eq!(scores, [1.0, 1.0, 0.75, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn scores_are_combined() {
        let all = [(0.25, 1.0), (1.0, 1.0)];
        assert_eq!(combine(Combine::Product, all), 0.5);
        assert_eq!(combine(Combine::Average, all), 0.625);
        assert_eq!(combine(Combine::Least, all), 0.25);
        for how in [Combine::Product, Combine::Average, Combine::Least] {
            assert_eq!(combine(how, []), 1.0);
            assert_eq!(combine(how, [(0.5, 0.0)]), 1.0);
            // More of the same is no worse.
            assert!((combine(how, [(0.7, 1.0); 5]) - 0.7).abs() < 1e-6);
        }
        assert_eq!(combine(Combine::Product, [(0.0, 0.1), (1.0, 9.0)]), 0.0);
        assert!(combine(Combine::Product, [(0.25, 1.0), (1.0, 3.0)]) > 0.7);
    }

    #[test]
    fn the_first_of_the_best_is_taken_and_kept() {
        let best = |scores: &[f32], running| pick(scores, Pick::Best, running, 0.1, || 0.0);
        assert_eq!(best(&[0.2, 0.7, 0.7], None), Some(1));
        assert_eq!(best(&[0.2, 0.7, 0.65], Some(2)), Some(2));
        assert_eq!(best(&[0.2, 0.8, 0.65], Some(2)), Some(1));
        // What rules itself out doesn't stay for having run.
        assert_eq!(best(&[0.05, 0.0], Some(1)), Some(0));
        assert_eq!(best(&[0.0, f32::NAN], None), None);
        assert_eq!(best(&[], None), None);
    }

    #[test]
    fn chance_takes_better_ones_more_often() {
        let how = Pick::Weighted { among: 2 };
        let mut taken = [0; 4];
        for i in 0..300 {
            let chance = i as f32 / 300.0;
            taken[pick(&[0.2, 0.0, 0.8, 0.4], how, None, 0.0, || chance).unwrap()] += 1;
        }
        assert_eq!(taken[..2], [0, 0]);
        assert!((199..=201).contains(&taken[2]), "{taken:?}");
        assert_eq!(pick(&[0.5], how, None, 0.0, || 1.0), Some(0));
        assert_eq!(pick(&[0.0], how, None, 0.0, || 0.5), None);
    }
}
