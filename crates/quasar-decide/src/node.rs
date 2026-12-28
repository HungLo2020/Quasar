//! What trees are written as.
use crate::score::{Combine, Consideration, Pick};
use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}
fn is_yes(b: &bool) -> bool {
    *b
}
fn is_no(b: &bool) -> bool {
    !*b
}
fn one() -> f32 {
    1.0
}
fn is_one(x: &f32) -> bool {
    *x == 1.0
}
fn some_sticks() -> f32 {
    0.1
}

/// A part of a behaviour tree with the actions `A` and the facts `F` of a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Node<A, F> {
    /// Does something.
    Do { action: A },
    /// One after the other. It fails as soon as one does.
    Sequence { of: Vec<Self> },
    /// The first that doesn't fail. Those before it can take over while it runs:
    /// see [`When`](Self::When) and [`Cooldown`](Self::Cooldown).
    Selector { of: Vec<Self> },
    /// All at the same time. It is done when `needs` of them are, and fails when
    /// that is no longer possible; the rest is stopped then.
    Parallel {
        of: Vec<Self>,
        /// All of them when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        needs: Option<u32>,
    },
    /// Runs `then` if all conditions hold, and fails otherwise. Without `then` it
    /// is done at once if they hold.
    When {
        #[serde(rename = "if")]
        conditions: Vec<Check<F>>,
        #[serde(default = "nothing", skip_serializing_if = "Option::is_none")]
        then: Option<Box<Self>>,
        /// Stops `then` as soon as a condition no longer holds.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        keep: bool,
        /// In a [`Selector`](Self::Selector), takes over from what comes after it
        /// at the moment when the conditions begin to hold.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        interrupt: bool,
    },
    /// The choice with the best score. It is scored again in each tick, and one
    /// that becomes better takes over. If a choice fails, the next best is tried.
    Utility {
        of: Vec<Choice<A, F>>,
        #[serde(default)]
        pick: Pick,
        /// How much better another choice must be than the one that runs.
        #[serde(default = "some_sticks")]
        sticks: f32,
    },
    /// Done when `of` fails, and the other way round.
    Not { of: Box<Self> },
    /// Done when `of` ends, whether it fails or not.
    Try { of: Box<Self> },
    /// Again and again until it fails, or so many times.
    Repeat {
        of: Box<Self>,
        #[serde(default = "nothing", skip_serializing_if = "Option::is_none")]
        times: Option<u32>,
    },
    /// Does nothing for a while.
    Wait { seconds: f32 },
    /// Fails if `of` takes longer.
    TimeLimit { of: Box<Self>, seconds: f32 },
    /// Fails for so long after `of` ended or was stopped. In a
    /// [`Selector`](Self::Selector) it takes over from what comes after it when
    /// that time has passed.
    Cooldown { of: Box<Self>, seconds: f32 },
}

fn nothing<T>() -> Option<T> {
    None
}

/// A condition of a [`Node::When`]. Without a limit, the fact must not be 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check<F> {
    pub fact: F,
    #[serde(default = "nothing", skip_serializing_if = "Option::is_none")]
    pub above: Option<f32>,
    #[serde(default = "nothing", skip_serializing_if = "Option::is_none")]
    pub below: Option<f32>,
    /// It holds when it otherwise would not.
    #[serde(default, skip_serializing_if = "is_no")]
    pub not: bool,
}

impl<F> Check<F> {
    pub fn new(fact: F) -> Self {
        Self {
            fact,
            above: None,
            below: None,
            not: false,
        }
    }

    /// Whether it holds when the fact is `value`.
    pub fn holds(&self, value: f32) -> bool {
        let is = if self.above.is_none() && self.below.is_none() {
            value != 0.0
        } else {
            self.above.is_none_or(|v| value > v) && self.below.is_none_or(|v| value < v)
        };
        is != self.not
    }
}

/// One of the choices of a [`Node::Utility`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice<A, F> {
    pub then: Node<A, F>,
    /// What speaks for it. Without any it scores its `weight`.
    #[serde(default = "Vec::new")]
    pub score: Vec<Consideration<F>>,
    #[serde(default)]
    pub combine: Combine,
    /// The score is multiplied by it.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub weight: f32,
}

/// Something that is wrong in a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The number of the node: nodes are counted from the top down, each before
    /// what is in it, from 0. A [`Choice`] counts as a node.
    pub node: usize,
    pub what: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "node {}: {}", self.node, self.what)
    }
}
impl std::error::Error for Problem {}

impl<A, F> Node<A, F> {
    pub fn action(action: A) -> Self {
        Self::Do { action }
    }

    /// The same tree with other actions and facts, such as those that names in a
    /// file stand for.
    pub fn try_map<B, G, E>(
        self,
        action: &mut impl FnMut(A) -> Result<B, E>,
        fact: &mut impl FnMut(F) -> Result<G, E>,
    ) -> Result<Node<B, G>, E> {
        macro_rules! one {
            ($of:expr) => {
                Box::new($of.try_map(action, fact)?)
            };
        }
        macro_rules! all {
            ($of:expr) => {
                $of.into_iter()
                    .map(|n| n.try_map(action, fact))
                    .collect::<Result<_, E>>()?
            };
        }
        Ok(match self {
            Self::Do { action: a } => Node::Do { action: action(a)? },
            Self::Sequence { of } => Node::Sequence { of: all!(of) },
            Self::Selector { of } => Node::Selector { of: all!(of) },
            Self::Parallel { of, needs } => Node::Parallel {
                of: all!(of),
                needs,
            },
            Self::When {
                conditions,
                then,
                keep,
                interrupt,
            } => Node::When {
                conditions: (conditions.into_iter())
                    .map(|c| {
                        Ok(Check {
                            fact: fact(c.fact)?,
                            above: c.above,
                            below: c.below,
                            not: c.not,
                        })
                    })
                    .collect::<Result<_, E>>()?,
                then: match then {
                    Some(then) => Some(one!(then)),
                    None => None,
                },
                keep,
                interrupt,
            },
            Self::Utility { of, pick, sticks } => {
                let mut choices = Vec::with_capacity(of.len());
                for choice in of {
                    let mut score = Vec::with_capacity(choice.score.len());
                    for c in choice.score {
                        score.push(Consideration {
                            fact: fact(c.fact)?,
                            from: c.from,
                            to: c.to,
                            curve: c.curve,
                            weight: c.weight,
                        });
                    }
                    choices.push(Choice {
                        then: choice.then.try_map(action, fact)?,
                        score,
                        combine: choice.combine,
                        weight: choice.weight,
                    });
                }
                Node::Utility {
                    of: choices,
                    pick,
                    sticks,
                }
            }
            Self::Not { of } => Node::Not { of: one!(of) },
            Self::Try { of } => Node::Try { of: one!(of) },
            Self::Repeat { of, times } => Node::Repeat {
                of: one!(of),
                times,
            },
            Self::Wait { seconds } => Node::Wait { seconds },
            Self::TimeLimit { of, seconds } => Node::TimeLimit {
                of: one!(of),
                seconds,
            },
            Self::Cooldown { of, seconds } => Node::Cooldown {
                of: one!(of),
                seconds,
            },
        })
    }
}
