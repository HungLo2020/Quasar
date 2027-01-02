//! Smooth movement of others, out of news that come now and then, late, or
//! not at all.
use crate::Moved;
use quasar_math::{DVec3, Quat, Vec3};
use std::collections::VecDeque;

/// Which tick of the host the others are shown at: a little in its past, so
/// that there is news from before and after.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostClock {
    /// Our own ticks.
    local: f64,
    newest: Option<u32>,
    /// How far the host's ticks are ahead of ours, as they arrive.
    ahead: f64,
    jitter: f64,
    /// Ticks from one piece of news to the next.
    period: f64,
    shown: Option<f64>,
    /// How late something has to be shown to have had news all the time, in
    /// each of the last tens of ticks, newest first.
    late: [Option<f64>; 6],
    /// How late the news since our last tick were: most of all, and the newest.
    came: Option<[f64; 2]>,
    /// News are late all of a sudden: since when, and how much at most.
    stall: Option<(f64, f64)>,
    /// When the last stall was over.
    stalled: Option<f64>,
    /// When the newest news came, in our ticks.
    heard: f64,
    due: Option<f64>,
    soonest: Option<f64>,
}

/// How many ticks one takes at least to change how late something is shown.
const CHANGES: f64 = 10.0;
/// How much faster or slower it may look meanwhile.
const HURRY: f64 = 0.3;
/// How much faster what can't wait catches up after news stood still, and how
/// much slower it falls back when they are late.
const CATCH_UP: f64 = 0.4;
/// Our ticks that news which are late all of a sudden get to be on time again.
/// If they are, it was a stall, and not a slower line.
const STALL: f64 = 5.0;
/// Two stalls within so many ticks are a bad line.
const AGAIN: f64 = 60.0;

impl HostClock {
    /// News of the host's `tick` arrived.
    pub fn hear(&mut self, tick: u32) {
        let ahead = f64::from(tick) - self.local;
        self.note_late(tick);
        let Some(newest) = self.newest else {
            self.newest = Some(tick);
            self.ahead = ahead;
            self.period = 3.0;
            self.jitter = 1.0;
            return;
        };
        if tick <= newest {
            return;
        }
        let since = f64::from(tick - newest).min(30.0);
        self.newest = Some(tick);
        // Lost ones don't make it slower for long.
        self.period += (since - self.period) * 0.05;
        let off = ahead - self.ahead;
        self.ahead += off * 0.1;
        self.jitter += (off.abs() - self.jitter) * 0.1;
    }

    fn note_late(&mut self, tick: u32) {
        let since = match self.newest {
            // Another packet of the same tick, which may have taken longer.
            Some(newest) if tick == newest => 1.0,
            Some(newest) if tick < newest => return,
            Some(newest) => f64::from(tick - newest),
            None => 1.0,
        };
        // Nobody waits for a host that says nothing for so long.
        let since = if since > STILL { 1.0 } else { since };
        self.heard = self.local;
        // It is first used in our next tick. Until the one before that, the
        // news before it had to do.
        let late = self.local + 1.0 - f64::from(tick) + since - 1.0;
        self.came = Some([self.came.map_or(late, |[most, _]| most.max(late)), late]);
    }

    /// Takes note of how late the news of this tick were. A single stall, after
    /// which everything comes at once, says nothing about the next news.
    fn count_late(&mut self) {
        let worst = |late: &[Option<f64>]| late.iter().flatten().copied().reduce(f64::max);
        let Some([most, newest]) = self.came.take() else {
            return;
        };
        let usual = worst(&self.late);
        let first = self.stalled.is_none_or(|at| self.local - at > AGAIN);
        if self.stall.is_none() && first && usual.is_some_and(|usual| most > usual + 2.0) {
            self.stall = Some((self.local, most));
        }
        let mut late = most;
        if let (Some((since, before)), Some(usual)) = (self.stall, usual) {
            late = before.max(most);
            self.stall = None;
            if newest <= usual + 1.0 {
                self.stalled = Some(self.local);
                late = newest;
            } else if self.local - since < STALL {
                self.stall = Some((since, late));
                return;
            }
        }
        self.late[0] = Some(self.late[0].map_or(late, |most| most.max(late)));
    }

    /// The host's tick that is shown now of what can't wait, see
    /// [`Following::now`]. Not a whole number. It stops at the newest news when
    /// the host stalls, and then catches up 1.4 times as fast.
    pub fn soonest(&self) -> Option<f64> {
        self.soonest
    }

    /// The host's tick that [`Self::soonest`] would be at if the host never
    /// stalled. For a game that goes on moving things by its own guess while
    /// news are missing: this goes on as well, so that the guess and the news
    /// after it meet.
    pub fn due(&self) -> Option<f64> {
        self.due
    }

    /// The host's tick that is shown now. Not a whole number.
    pub fn shown(&self) -> Option<f64> {
        self.shown
    }

    /// One of our ticks later. Gives [`shown`](Self::shown).
    pub fn tick(&mut self) -> Option<f64> {
        self.local += 1.0;
        self.newest?;
        let late = 1.5 * self.period + 2.0 * self.jitter + 1.0;
        self.shown = Some(towards(self.shown, self.local + self.ahead - late));
        self.count_late();
        let late = self.late.iter().flatten().copied().reduce(f64::max);
        self.due = match late {
            Some(late) => Some(towards(self.due, self.local - late)),
            None => self.due.map(|due| due + 1.0),
        };
        // Without news things stop. If the clock went on, they would jump
        // with the next ones.
        let waits = self.local - self.heard <= STILL;
        let newest = self.newest.filter(|_| waits).map(f64::from);
        self.soonest = self.due.map(|due| {
            let newest = newest.unwrap_or(f64::INFINITY);
            let wanted = late.map_or(due, |late| due.min(self.local - late));
            match self.soonest.map(|s| s + 1.0) {
                Some(next) if (wanted - next).abs() < 30.0 => {
                    wanted.clamp(next - CATCH_UP, next + CATCH_UP)
                }
                _ => wanted,
            }
            .min(newest)
        });
        if self.local % 10.0 == 0.0 {
            self.late.rotate_right(1);
            self.late[0] = None;
        }
        self.shown
    }
}

/// A tick later than `shown`, and a little nearer to where it should be.
fn towards(shown: Option<f64>, wanted: f64) -> f64 {
    match shown.map(|s| s + 1.0) {
        // Nobody sees a clock that is a little fast or slow.
        Some(next) if (wanted - next).abs() < 30.0 => {
            next + ((wanted - next) * 0.05).clamp(-0.5, 0.5)
        }
        _ => wanted,
    }
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    tick: f64,
    place: DVec3,
    rotation: Quat,
    scale: Vec3,
    jumps: u8,
}

/// The way of one thing that the host moves.
#[derive(Clone, Debug, Default)]
pub struct Following {
    seen: VecDeque<Seen>,
    jumps: Option<u8>,
    /// From 0, as [`HostClock::shown`], to 1, as [`HostClock::soonest`].
    soon: Option<f64>,
}

/// Where it is at some moment.
#[derive(Clone, Copy, Debug)]
pub struct Followed {
    pub place: DVec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// It wasn't on its way there, but is there at once.
    pub jumped: bool,
}

/// After so many ticks without news something was standing still.
const STILL: f64 = 12.0;
/// What it is then taken to have moved in.
const START: f64 = 3.0;

impl Following {
    /// What came before is about another place.
    pub fn start_over(&mut self) {
        self.seen.clear();
        self.jumps = None;
    }

    /// At the host's `tick` it was at `place`: where `moved` says, counted
    /// from [the origin](crate::MovedFrom::origin). Old news may come after
    /// new ones.
    pub fn hear(&mut self, tick: u32, place: DVec3, moved: &Moved) {
        let new = Seen {
            tick: f64::from(tick),
            place,
            rotation: moved.at.rotation,
            scale: moved.at.scale,
            jumps: moved.jumps,
        };
        let after = self.seen.iter().rposition(|s| s.tick <= new.tick);
        if let Some(i) = after
            && self.seen[i].tick == new.tick
        {
            return;
        }
        let i = after.map_or(0, |i| i + 1);
        if let Some(before) = after.map(|i| self.seen[i])
            && i == self.seen.len()
            && new.tick - before.tick > STILL
        {
            self.seen.push_back(Seen {
                tick: new.tick - START,
                ..before
            });
            self.seen.push_back(new);
        } else {
            self.seen.insert(i, new);
        }
        if self.seen.len() > 64 {
            self.seen.pop_front();
        }
    }

    /// Where it is now by this clock, which is read once in each of our
    /// ticks. `None` before the first news.
    ///
    /// Others are shown late enough that bad lines don't show. With `soonest`
    /// it is shown as soon as its news come: for what our player steers, where
    /// every moment is felt. It may then stop for a moment when news take
    /// longer than any did in the last 60 ticks. A change of `soonest` lets it
    /// catch up or fall back over some ticks, without a jump. Use the same for
    /// things that touch.
    pub fn now(&mut self, clock: &HostClock, soonest: bool) -> Option<Followed> {
        let (usual, soon) = (clock.shown()?, clock.soonest()?);
        let wanted = f64::from(u8::from(soonest));
        let part = match self.soon {
            Some(part) => {
                let most = (HURRY / (soon - usual).abs()).min(1.0 / CHANGES);
                part + (wanted - part).clamp(-most, most)
            }
            None => wanted,
        };
        self.soon = Some(part);
        self.at(usual + (soon - usual) * part)
    }

    /// Where it is at the host's tick `now`. `None` before the first news.
    pub fn at(&mut self, now: f64) -> Option<Followed> {
        while self.seen.len() > 1 && self.seen[1].tick <= now {
            self.seen.pop_front();
        }
        let from = *self.seen.front()?;
        let jumped = self.jumps.is_some_and(|j| j != from.jumps);
        self.jumps = Some(from.jumps);
        let mut at = Followed {
            place: from.place,
            rotation: from.rotation,
            scale: from.scale,
            jumped,
        };
        if let Some(to) = self.seen.get(1).filter(|to| to.jumps == from.jumps) {
            let part = ((now - from.tick) / (to.tick - from.tick)).clamp(0.0, 1.0);
            at.place = from.place.lerp(to.place, part);
            at.rotation = from.rotation.slerp(to.rotation, part as f32);
            at.scale = from.scale.lerp(to.scale, part as f32);
        }
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(jumps: u8) -> Moved {
        Moved {
            jumps,
            ..Moved::default()
        }
    }

    #[test]
    fn the_way_between_news_is_smooth_even_if_some_are_late_or_lost() {
        let mut clock = HostClock::default();
        let mut following = Following::default();
        let mut shown = Vec::new();
        // The host moves it by 1 a tick and says so every third one. News
        // take 5 to 9 ticks, and every fifth is lost.
        let mut line: Vec<(u32, u32)> = Vec::new();
        for now in 0..600u32 {
            let host = now + 1000;
            if host.is_multiple_of(3) && !host.is_multiple_of(15) {
                line.push((now + 5 + host * 7 % 5, host));
            }
            for (_, tick) in line.extract_if(.., |(at, _)| *at <= now) {
                clock.hear(tick);
                following.hear(tick, DVec3::X * f64::from(tick), &moved(0));
            }
            if let Some(at) = clock.tick().and_then(|t| following.at(t)) {
                shown.push((f64::from(host) - at.place.x, at.place.x));
            }
        }
        for pair in shown[60..].windows(2) {
            let step = pair[1].1 - pair[0].1;
            assert!((0.7..1.3).contains(&step), "{step}");
            assert!((8.0..22.0).contains(&pair[0].0), "{} late", pair[0].0);
        }
    }

    /// Plays news of something that moves by 1 a tick, which come as `line`
    /// says: how late each is, or that it is lost. It is shown soonest from
    /// tick 200 to 400. Gives how late it was shown and its steps.
    fn play(every: u32, line: impl Fn(u32) -> Option<u32>) -> Vec<(f64, f64)> {
        let mut clock = HostClock::default();
        let mut following = Following::default();
        let mut on_the_way: Vec<(u32, u32)> = Vec::new();
        let (mut shown, mut before) = (Vec::new(), 0.0);
        for now in 0..600u32 {
            let host = now + 1000;
            if host.is_multiple_of(every) {
                on_the_way.extend(line(host).map(|late| (now + late, host)));
            }
            for (_, tick) in on_the_way.extract_if(.., |(at, _)| *at <= now) {
                clock.hear(tick);
                following.hear(tick, DVec3::X * f64::from(tick), &moved(0));
            }
            clock.tick();
            let at = following.now(&clock, (200..400).contains(&now));
            let at = at.map_or(0.0, |at| at.place.x);
            shown.push((f64::from(host) - at, at - before));
            before = at;
        }
        shown
    }

    #[test]
    fn what_we_steer_is_shown_as_soon_as_its_news_come() {
        // At once, as in a game that is its own host: no wait at all.
        let near = play(1, |_| Some(0));
        assert!(near[190].0 > 1.4, "{}", near[190].0);
        assert!(
            (215..400).all(|i| near[i].0 < 0.05),
            "{:?}",
            &near[215..225]
        );
        assert!(near[450].0 > 1.4);
        // A steady line costs what it takes, and news every third tick two
        // more, since there is none in between.
        let far = play(3, |_| Some(6));
        assert!((240..400).all(|i| (far[i].0 - 8.0).abs() < 0.1));
        // On a bad one it is as late as the worst, which still is sooner.
        let bad = play(3, |host| {
            (!host.is_multiple_of(15)).then_some(5 + host * 7 % 5)
        });
        let most = (260..400).map(|i| bad[i].0).fold(0.0, f64::max);
        let usual = (100..200).map(|i| bad[i].0).fold(f64::MAX, f64::min);
        assert!(most < 11.1 && usual > 13.0, "{most} {usual}");
        for (name, shown) in [("near", near), ("far", far), ("bad", bad)] {
            for (i, (_, step)) in shown.iter().enumerate().skip(100) {
                // It never stops or jumps, also while it changes.
                assert!((0.55..1.45).contains(step), "{name} {i}: {step}");
            }
        }
    }

    #[test]
    fn one_late_packet_does_not_keep_it_late() {
        // For a while news take 8 ticks longer.
        let shown = play(1, |host| {
            Some(if (1250..1270).contains(&host) { 8 } else { 0 })
        });
        assert!(shown[249].0 < 0.05);
        assert!((7.0..9.0).contains(&shown[300].0), "{}", shown[300].0);
        assert!(shown[395].0 < 1.0, "{}", shown[395].0);
        // It stops only in the moment that nobody could foresee.
        let stops = (200..400).filter(|i| shown[*i].1 < 0.4).count();
        assert!(stops <= 9, "{stops}");
    }

    /// The host stands still for 9 ticks each time, and then does them at once.
    fn stalls(at: &'static [u32]) -> impl Fn(u32) -> Option<u32> {
        move |host| {
            let stall = at.iter().find(|at| (**at..**at + 9).contains(&host));
            Some(stall.map_or(0, |at| at + 8 - host))
        }
    }

    #[test]
    fn one_stall_of_the_host_is_soon_over() {
        let shown = play(1, stalls(&[1250]));
        assert!(shown[257].0 > 7.9, "{}", shown[257].0);
        for (i, (late, step)) in shown.iter().enumerate().take(400).skip(258) {
            assert!((0.9..1.45).contains(step), "{i}: {step}");
            assert!(i < 280 || *late < 0.05, "{i}: {late}");
        }
        // Also when what was missed takes some ticks to come.
        let shown = play(1, |host| match host {
            1250..1259 => Some(1258 - host + (host - 1250) / 3),
            _ => Some(0),
        });
        assert!((285..400).all(|i| shown[i].0 < 0.05), "{}", shown[285].0);
        // One that stalls again and again is shown late enough for it.
        let shown = play(1, stalls(&[1220, 1250, 1280, 1310, 1340, 1370]));
        assert!((350..395).all(|i| shown[i].1 > 0.55));
        assert!((7.0..9.0).contains(&shown[390].0), "{}", shown[390].0);
    }

    #[test]
    fn a_guess_meets_the_news_after_a_stall() {
        let mut clock = HostClock::default();
        let line = stalls(&[250]);
        let mut due = 0.0;
        for now in 0..400u32 {
            for host in now.saturating_sub(9)..=now {
                if line(host) == Some(now - host) {
                    clock.hear(host);
                }
            }
            clock.tick();
            let before = std::mem::replace(&mut due, clock.due().unwrap());
            assert!(now < 100 || (due - before - 1.0).abs() < 0.05, "{now}");
            assert!(clock.soonest().unwrap() <= due);
        }
        assert!((due - 399.0).abs() < 0.05, "{due}");
    }

    #[test]
    fn standing_still_and_jumping_are_no_slides() {
        let mut it = Following::default();
        it.hear(100, DVec3::ZERO, &moved(0));
        it.hear(400, DVec3::X, &moved(0));
        assert_eq!(it.at(390.0).unwrap().place, DVec3::ZERO);
        assert!((it.at(398.5).unwrap().place.x - 0.5).abs() < 1e-6);
        it.hear(403, DVec3::X * 90.0, &moved(1));
        let before = it.at(402.9).unwrap();
        assert_eq!((before.place.x, before.jumped), (1.0, false));
        let after = it.at(403.0).unwrap();
        assert_eq!((after.place.x, after.jumped), (90.0, true));
        assert!(!it.at(404.0).unwrap().jumped);
        // Too late to be of use, or told twice.
        it.hear(300, DVec3::Y, &moved(0));
        it.hear(403, DVec3::Y, &moved(1));
        assert_eq!(it.at(405.0).unwrap().place.x, 90.0);
    }
}
