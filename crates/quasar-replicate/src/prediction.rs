//! Client-side prediction with rewind and replay, and the server-side input
//! queue that feeds it.
//!
//! The client applies each input locally the tick it is made
//! ([`Prediction::predict`]) and sends it to the server. When the server's
//! authoritative state for a tick arrives ([`Prediction::reconcile`]), the
//! prediction for that tick is compared with it. A match confirms the tick; a
//! mismatch rewinds to the server state and replays every input the server
//! has not processed yet, so the client ends up where the server will be.
//!
//! On the server, [`InputQueue`] collects inputs that clients send
//! redundantly over an unreliable channel and hands out exactly one per tick.
use std::collections::{BTreeMap, VecDeque};

/// Game rules that a [`Prediction`] runs on the client exactly as the
/// server runs them.
pub trait PredictionModel {
    /// The predicted state (for example a player's position and velocity).
    type State: Clone + PartialEq;
    /// One tick of player input.
    type Input: Clone;
    /// Advances `state` by one tick with `input`.
    fn step(&mut self, state: &mut Self::State, input: &Self::Input);
}

/// What a [`Prediction::reconcile`] call found.
#[derive(Clone, Debug, PartialEq)]
pub enum Reconcile<S> {
    /// The prediction for the tick matched the server.
    Confirmed,
    /// The prediction was wrong. The client rewound to the server state and
    /// replayed `replayed` inputs. `before` is the state the client showed
    /// before the correction, so games can smooth the visual error.
    Corrected {
        /// The tick the server state belongs to.
        tick: u32,
        /// Inputs replayed on top of the server state.
        replayed: usize,
        /// The current state before the correction.
        before: S,
    },
    /// The server state is older than one already reconciled; ignored.
    Stale,
}

/// Counters for a [`Prediction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PredictionStats {
    /// Ticks predicted locally.
    pub predicted: u64,
    /// Server states that matched the prediction.
    pub confirmed: u64,
    /// Server states that did not, causing a rewind.
    pub corrections: u64,
    /// Inputs replayed during rewinds.
    pub replayed: u64,
    /// Server states ignored as stale.
    pub stale: u64,
}

struct Pending<M: PredictionModel> {
    tick: u32,
    input: M::Input,
    /// State after applying `input`.
    after: M::State,
}

/// A client's predicted state with its unconfirmed inputs.
pub struct Prediction<M: PredictionModel> {
    model: M,
    state: M::State,
    pending: VecDeque<Pending<M>>,
    last_reconciled: Option<u32>,
    max_pending: usize,
    stats: PredictionStats,
}

impl<M: PredictionModel> Prediction<M> {
    /// Starts predicting from `state`. At most `max_pending` unconfirmed
    /// inputs are kept; older ones are dropped (the server is too far behind
    /// to rewind to them).
    pub fn new(model: M, state: M::State, max_pending: usize) -> Self {
        Self {
            model,
            state,
            pending: VecDeque::new(),
            last_reconciled: None,
            max_pending: max_pending.max(1),
            stats: PredictionStats::default(),
        }
    }

    /// The current predicted state.
    pub fn state(&self) -> &M::State {
        &self.state
    }

    /// The rules.
    pub fn model(&self) -> &M {
        &self.model
    }

    /// Mutable access to the rules (for example to change a tuning value
    /// that the server changed too).
    pub fn model_mut(&mut self) -> &mut M {
        &mut self.model
    }

    /// Counters.
    pub fn stats(&self) -> PredictionStats {
        self.stats
    }

    /// The last tick reconciled with the server.
    pub fn last_reconciled(&self) -> Option<u32> {
        self.last_reconciled
    }

    /// Applies `input` for `tick` locally. Ticks must increase.
    pub fn predict(&mut self, tick: u32, input: M::Input) -> &M::State {
        if let Some(last) = self.pending.back() {
            assert!(tick > last.tick, "prediction ticks must increase");
        }
        self.model.step(&mut self.state, &input);
        self.pending.push_back(Pending {
            tick,
            input,
            after: self.state.clone(),
        });
        while self.pending.len() > self.max_pending {
            self.pending.pop_front();
        }
        self.stats.predicted += 1;
        &self.state
    }

    /// Inputs the server has not confirmed, oldest first: send the newest
    /// few with every packet so a lost packet costs nothing.
    pub fn unconfirmed(&self) -> impl DoubleEndedIterator<Item = (u32, &M::Input)> + '_ {
        self.pending.iter().map(|p| (p.tick, &p.input))
    }

    /// Takes the server's authoritative `state` after it processed the input
    /// for `tick`.
    pub fn reconcile(&mut self, tick: u32, state: M::State) -> Reconcile<M::State> {
        if self.last_reconciled.is_some_and(|last| tick <= last) {
            self.stats.stale += 1;
            return Reconcile::Stale;
        }
        self.last_reconciled = Some(tick);
        while self.pending.front().is_some_and(|p| p.tick < tick) {
            self.pending.pop_front();
        }
        let predicted = match self.pending.front() {
            Some(p) if p.tick == tick => Some(self.pending.pop_front().unwrap().after),
            _ => None,
        };
        let matches = match &predicted {
            Some(after) => *after == state,
            // No prediction for this tick (it was dropped, or the server
            // stepped without our input): the newest state must match.
            None => self.pending.is_empty() && self.state == state,
        };
        if matches {
            self.stats.confirmed += 1;
            return Reconcile::Confirmed;
        }
        let before = std::mem::replace(&mut self.state, state);
        for p in self.pending.iter_mut() {
            self.model.step(&mut self.state, &p.input);
            p.after = self.state.clone();
        }
        let replayed = self.pending.len();
        self.stats.corrections += 1;
        self.stats.replayed += replayed as u64;
        Reconcile::Corrected {
            tick,
            replayed,
            before,
        }
    }
}

/// Counters for an [`InputQueue`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputStats {
    /// Inputs accepted.
    pub received: u64,
    /// Duplicates and inputs for ticks already processed.
    pub ignored: u64,
    /// Ticks with no input, filled by repeating the last one.
    pub missing: u64,
}

/// Server-side buffer of one client's inputs by tick.
///
/// Clients resend recent inputs in every packet; the queue drops duplicates
/// and late arrivals and [`take`](Self::take)s exactly one input per tick,
/// repeating the last known input when one never arrived.
pub struct InputQueue<I> {
    inputs: BTreeMap<u32, I>,
    last: Option<(u32, I)>,
    capacity: usize,
    stats: InputStats,
}

impl<I: Clone> InputQueue<I> {
    /// A queue that holds at most `capacity` future inputs.
    pub fn new(capacity: usize) -> Self {
        Self {
            inputs: BTreeMap::new(),
            last: None,
            capacity: capacity.max(1),
            stats: InputStats::default(),
        }
    }

    /// Adds the input for `tick`. Returns whether it was new.
    pub fn push(&mut self, tick: u32, input: I) -> bool {
        let done = self.last.as_ref().is_some_and(|(t, _)| tick <= *t);
        if done || self.inputs.contains_key(&tick) || self.inputs.len() >= self.capacity {
            self.stats.ignored += 1;
            return false;
        }
        self.inputs.insert(tick, input);
        self.stats.received += 1;
        true
    }

    /// The input for `tick`, or the last processed input if it is missing
    /// (`None` before any input arrived). Inputs for earlier ticks are
    /// discarded.
    pub fn take(&mut self, tick: u32) -> Option<I> {
        let input = match self.inputs.remove(&tick) {
            Some(input) => Some(input),
            None => {
                self.stats.missing += 1;
                self.last.as_ref().map(|(_, i)| i.clone())
            }
        };
        self.inputs.retain(|t, _| *t > tick);
        if let Some(input) = &input {
            self.last = Some((tick, input.clone()));
        } else {
            self.last = None;
        }
        input
    }

    /// The last tick handed out by [`take`](Self::take) with an input.
    pub fn last_tick(&self) -> Option<u32> {
        self.last.as_ref().map(|(t, _)| *t)
    }

    /// Whether the input for `tick` is waiting.
    pub fn contains(&self, tick: u32) -> bool {
        self.inputs.contains_key(&tick)
    }

    /// Inputs waiting for their tick.
    pub fn buffered(&self) -> usize {
        self.inputs.len()
    }

    /// Counters.
    pub fn stats(&self) -> InputStats {
        self.stats
    }
}
