//! A player who doesn't wait for the host, and the line of inputs at the
//! host.
//!
//! With [`Prediction`] the client applies each input locally the tick it is made
//! ([`Prediction::predict`]) and sends it to the server. When the server's
//! authoritative state for a tick arrives ([`Prediction::reconcile`]), the
//! prediction for that tick is compared with it. A match confirms the tick; a
//! mismatch rewinds to the server state and replays every input the server
//! has not processed yet, so the client ends up where the server will be.
//!
//! [`SmoothPrediction`] needs no rules that can be run again: it nudges the
//! player to where the server has it. On the server, [`InputLine`] hands out
//! one input a tick.
use crate::Inputs;
use quasar_math::DVec3;
use std::collections::VecDeque;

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

/// Our own player, where the rules can't be run again: with physics that
/// others take part in too, for example. It moves at once by the game's own
/// systems, notes where it got to ([`note`](Self::note)), and is moved over
/// bit by bit if the host saw it otherwise ([`correct`](Self::correct)).
///
/// Where the rules are a function of the player's state and input alone,
/// [`Prediction`] is exact instead.
///
/// # On a ship
///
/// Our player is ahead of what we see: a ship is shown a little in the past,
/// and further back the worse the line is. In the world, a player who stands
/// still on deck is therefore never where the host has it. So the host tells
/// where on the ship it is ([`Moved::on`](crate::Moved::on)), and all places
/// here count [from there](crate::Place::inside) while [`on`](Self::on) names
/// a body. The host decides what that is: the body the player stood on last,
/// also while it jumps.
#[derive(Clone, Debug, Default)]
pub struct SmoothPrediction {
    /// Where it was after each of our ticks that the host has yet to see.
    been: VecDeque<(u32, DVec3)>,
    jumps: Option<u8>,
    /// Up to this tick mistakes were made good.
    corrected: Option<u32>,
    /// The newest tick that the host spoke of.
    heard: u32,
    on: Option<u32>,
    /// It stood on something else until now.
    changed: bool,
}

/// What [`SmoothPrediction::correct`] wants done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Correction {
    /// Move it by this much, in the numbers of the body it is
    /// [on](SmoothPrediction::on).
    By(DVec3),
    /// Put it where the host has it, at once.
    There,
}

/// Further off than this many units, it goes there at once.
const FAR: f64 = 4.0;
/// The same just after it left a body or came onto one, where the way that a
/// ship makes until the host hears of us turns up as a mistake.
const FAR_CHANGED: f64 = 16.0;
/// How much of a mistake is made good with every piece of news.
const SHARE: f64 = 0.2;

impl SmoothPrediction {
    /// What came before is about another place.
    pub fn start_over(&mut self) {
        *self = Self::default();
    }

    /// The number of the body whose numbers places are in now, or `None` for
    /// those of the world.
    pub fn on(&self) -> Option<u32> {
        self.on
    }

    /// After our `tick` it is at `place`, as [`on`](Self::on) counts. Leave a
    /// tick out if that body isn't there.
    pub fn note(&mut self, tick: u32, place: DVec3) {
        self.been.push_back((tick, place));
        if self.been.len() > 256 {
            self.been.pop_front();
        }
    }

    /// The host has it at `place`, after our input of the tick `used`.
    /// `on` and `jumps` are those of [`Moved`](crate::Moved). What is told
    /// twice, or late, changes nothing.
    pub fn correct(
        &mut self,
        used: u32,
        on: Option<u32>,
        place: DVec3,
        jumps: u8,
    ) -> Option<Correction> {
        if used < self.heard {
            return None;
        }
        self.heard = used;
        if on != self.on {
            // Nothing noted so far says where it was on that. The host hears
            // of our next ticks soon.
            self.on = on;
            self.changed = true;
            self.been.clear();
            let jumped = self.jumps.replace(jumps).is_some_and(|j| j != jumps);
            return jumped.then_some(Correction::There);
        }
        while self.been.front().is_some_and(|(tick, _)| *tick < used) {
            self.been.pop_front();
        }
        let (_, was) = self.been.front().filter(|(tick, _)| *tick == used)?;
        let off = place - *was;
        let jumped = self.jumps.replace(jumps).is_some_and(|j| j != jumps);
        if !jumped && self.corrected == Some(used) {
            return None;
        }
        self.corrected = Some(used);
        let far = if self.changed { FAR_CHANGED } else { FAR };
        self.changed &= off.length() > FAR;
        if jumped || off.length() > far {
            self.changed = false;
            self.been.clear();
            Some(Correction::There)
        } else if off.length_squared() > 1e-8 {
            let step = off * SHARE;
            self.been.iter_mut().for_each(|(_, p)| *p += step);
            Some(Correction::By(step))
        } else {
            None
        }
    }
}

/// One player's inputs at the host, waiting for their tick.
///
/// They come over an unreliable channel, each of them many times
/// ([`Inputs`]). The line keeps what is new, and hands out one a tick. If
/// more wait than are needed for that, those that repeat the one before are
/// left out first, so that a player's button is never missed and a delay
/// doesn't stay.
#[derive(Clone, Debug)]
pub struct InputLine<T> {
    line: VecDeque<(u32, T)>,
    comfort: usize,
    newest: u32,
    newest_seen: f64,
    used: u32,
    seen: f64,
    empty: u32,
}

/// More inputs than this don't wait in line.
const LONGEST: usize = 20;

impl<T: PartialEq> Default for InputLine<T> {
    fn default() -> Self {
        Self::new(3)
    }
}

impl<T: PartialEq> InputLine<T> {
    /// So many may wait before some are left out. With [`Prediction`] each
    /// one that is left out is a correction, so give it more there.
    pub fn new(comfort: usize) -> Self {
        Self {
            line: VecDeque::new(),
            comfort,
            newest: 0,
            newest_seen: 0.0,
            used: 0,
            seen: 0.0,
            empty: 0,
        }
    }

    /// What the player sent. Ticks count from 1.
    pub fn hear(&mut self, inputs: Inputs<T>) {
        let seen = inputs.seen;
        for (tick, input) in inputs.each() {
            if tick > self.newest {
                self.newest = tick;
                self.newest_seen = seen;
                self.line.push_back((tick, input));
            }
        }
        while self.line.len() > self.comfort {
            let line = &self.line;
            let same = (1..line.len()).find(|i| line[*i].1 == line[*i - 1].1);
            match same {
                Some(i) => {
                    self.line.remove(i - 1);
                }
                None if self.line.len() > LONGEST.max(self.comfort) => {
                    self.line.pop_front();
                }
                None => break,
            }
        }
    }

    /// The input for the host's next tick, with the player's tick. `None`
    /// if none came in time: the player goes on as before.
    pub fn take(&mut self) -> Option<(u32, T)> {
        let Some((tick, input)) = self.line.pop_front() else {
            self.empty += 1;
            return None;
        };
        self.empty = 0;
        self.used = tick;
        self.seen = self.newest_seen - f64::from(self.newest - tick);
        Some((tick, input))
    }

    /// Those that wait are about something that is over.
    pub fn clear(&mut self) {
        self.line.clear();
    }

    /// How many wait.
    pub fn waiting(&self) -> usize {
        self.line.len()
    }

    /// The player's tick whose input was used last, for
    /// [`Moves::used`](crate::Moves::used). 0 before the first.
    pub fn used(&self) -> u32 {
        self.used
    }

    /// The host's tick that the player saw when making that input: the time
    /// to look at in a [`HitboxHistory`](crate::HitboxHistory).
    pub fn seen(&self) -> f64 {
        self.seen
    }

    /// For how many ticks in a row none came.
    pub fn empty(&self) -> u32 {
        self.empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(first: u32, ticks: &[u8]) -> Inputs<u8> {
        Inputs {
            round: 0,
            seen: 100.0 + f64::from(first) + ticks.len() as f64 - 1.0,
            first,
            ticks: ticks.to_vec(),
        }
    }

    #[test]
    fn a_long_line_loses_only_what_repeats() {
        let mut line = InputLine::default();
        line.hear(sent(1, &[0, 0, 0, 1, 0, 0]));
        let left: Vec<_> = std::iter::from_fn(|| line.take()).collect();
        assert_eq!(left, [(3, 0), (4, 1), (6, 0)]);
        assert_eq!((line.used(), line.empty()), (6, 1));
        // The press in the middle is kept, however long it takes.
        line.hear(sent(7, &[1, 2, 3, 4, 5]));
        assert_eq!(line.waiting(), 5);
    }

    #[test]
    fn repeated_inputs_are_used_once_and_tell_what_was_seen() {
        let mut line = InputLine::default();
        line.hear(sent(1, &[1, 2]));
        line.hear(sent(1, &[1, 2, 3]));
        line.hear(sent(2, &[2]));
        for tick in 1..=3 {
            assert_eq!(line.take(), Some((tick, tick as u8)));
            assert_eq!(line.seen(), 100.0 + f64::from(tick));
        }
        assert_eq!(line.take(), None);
    }

    #[test]
    fn small_mistakes_are_made_good_smoothly_and_big_ones_at_once() {
        let mut own = SmoothPrediction::default();
        let at = |tick: u32| DVec3::X * f64::from(tick);
        (1..=10).for_each(|t| own.note(t, at(t)));
        assert_eq!(own.correct(2, None, at(2), 0), None);
        let mut off = DVec3::Z;
        for tick in 3..=6 {
            let Some(Correction::By(step)) = own.correct(tick, None, at(tick) + DVec3::Z, 0) else {
                panic!("no step")
            };
            off -= step;
        }
        assert!(off.z < 0.42 && off.z > 0.4, "{off}");
        assert_eq!(
            own.correct(6, None, at(6) + DVec3::Z, 0),
            None,
            "told again"
        );
        assert_eq!(own.correct(5, None, at(5) + DVec3::Z, 0), None, "told late");
        assert_eq!(own.correct(6, None, at(6), 1), Some(Correction::There));
        assert_eq!(own.correct(7, None, at(7), 1), None, "it starts over");
        own.note(11, at(11));
        assert_eq!(own.correct(11, None, at(99), 1), Some(Correction::There));
    }
    #[test]
    fn places_count_from_the_body_that_the_host_names() {
        let mut own = SmoothPrediction::default();
        let ship = Some(7);
        (1..=5).for_each(|t| own.note(t, DVec3::X * f64::from(t)));
        assert_eq!(own.correct(2, None, DVec3::X * 2.0, 0), None);
        // What was noted is of the world, so there is nothing to compare.
        assert_eq!(own.correct(3, ship, DVec3::Z, 0), None);
        assert_eq!(own.on(), ship);
        assert_eq!(own.correct(4, ship, DVec3::Z, 0), None);
        // Late news of the time before.
        assert_eq!(own.correct(3, None, DVec3::X, 0), None);
        assert_eq!(own.on(), ship);
        (6..=9).for_each(|t| own.note(t, DVec3::Z));
        assert_eq!(own.correct(6, ship, DVec3::Z, 0), None);
        // Back in the world it is far off, and goes there step by step.
        assert_eq!(own.correct(7, None, DVec3::ZERO, 0), None);
        (10..=40).for_each(|t| own.note(t, DVec3::ZERO));
        let mut left = 10.0;
        for tick in 10..=30 {
            match own.correct(tick, None, DVec3::X * 10.0, 0) {
                Some(Correction::By(step)) => left -= step.x,
                other => panic!("{other:?}"),
            }
        }
        assert!(left < 0.1, "{left}");
        // As far off as that later on is a mistake.
        let far = own.correct(31, None, DVec3::X * 20.0, 0);
        assert_eq!(far, Some(Correction::There));
        // A jump onto something is one at once.
        assert_eq!(own.correct(32, ship, DVec3::Y, 1), Some(Correction::There));
    }
}
