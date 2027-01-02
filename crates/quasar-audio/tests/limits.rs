//! Voice limits of the mixer, a bus and a group that are full together.

use quasar_audio::{
    AudioEngine, AudioError, AudioResult, BusId, Clip, EngineConfig, Mixer, MixerConfig,
    PlaybackConfig, VoiceGroup, VoiceHandle, VoicePolicy, VoiceStatus,
};
use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

const GROUP: VoiceGroup = VoiceGroup(1);

fn clip() -> Clip {
    static CLIP: LazyLock<Clip> =
        LazyLock::new(|| Clip::from_samples(vec![0.1; 480_000], 1, 48_000, "clip").unwrap());
    CLIP.clone()
}

struct Test {
    mixer: Mixer,
    bus: BusId,
}
impl Test {
    /// Limits of the mixer, the bus and the group; 0 for none.
    fn new(all: usize, bus_limit: usize, group_limit: usize) -> Self {
        let mut mixer = Mixer::new(MixerConfig {
            max_voices: all,
            ..Default::default()
        })
        .unwrap();
        let bus = mixer.create_bus("bus", 1.0, bus_limit).unwrap();
        mixer.set_group_limit(GROUP, group_limit).unwrap();
        Self { mixer, bus }
    }
    fn play(
        &mut self,
        on_bus: bool,
        in_group: bool,
        priority: i32,
        policy: VoicePolicy,
    ) -> AudioResult<VoiceHandle> {
        self.mixer.play(
            clip(),
            PlaybackConfig {
                bus: if on_bus { self.bus } else { BusId::MASTER },
                group: in_group.then_some(GROUP),
                priority,
                policy,
                ..Default::default()
            },
        )
    }
    /// Starts voices of (on the bus, in the group, priority).
    fn start<const N: usize>(&mut self, voices: [(bool, bool, i32); N]) -> [VoiceHandle; N] {
        voices.map(|(bus, group, priority)| {
            self.play(bus, group, priority, VoicePolicy::Reject)
                .unwrap()
        })
    }
}

fn active<const N: usize>(voices: &[VoiceHandle; N]) -> [bool; N] {
    voices.each_ref().map(VoiceHandle::is_active)
}

use VoicePolicy::{Reject, StealLowestPriority as Lowest, StealOldest as Oldest};

/// The limits, the voices that play, the new one (on the bus, in the group,
/// priority), its policy, and which go on, or `None` if it is refused.
type Case<const N: usize> = (
    [usize; 3],
    [(bool, bool, i32); N],
    (bool, bool, i32),
    VoicePolicy,
    Option<[bool; N]>,
);

fn check<const N: usize>(cases: &[Case<N>]) {
    for (number, case) in cases.iter().enumerate() {
        let ([all, bus, group], voices, new, policy, left) = *case;
        let mut test = Test::new(all, bus, group);
        let voices = test.start(voices);
        let result = test.play(new.0, new.1, new.2, policy);
        let now = active(&voices);
        let stolen = test.mixer.diagnostics().voices_stolen;
        match left {
            Some(left) => {
                assert!(result.unwrap().is_active(), "case {number}");
                assert_eq!(now, left, "case {number}");
                let stopped = left.iter().filter(|left| !**left).count();
                assert_eq!(stolen, stopped as u64, "case {number}");
            }
            None => {
                assert!(
                    matches!(result, Err(AudioError::VoiceLimit)),
                    "case {number}"
                );
                assert_eq!((now, stolen), ([true; N], 0), "case {number}");
                assert_eq!(test.mixer.active_voices(), N, "case {number}");
            }
        }
    }
}

#[test]
fn a_refused_voice_stops_no_other() {
    let (yes, no) = (true, false);
    check::<2>(&[
        // All full and the bus full of something more important.
        (
            [2, 1, 0],
            [(no, no, 0), (yes, no, 10)],
            (yes, no, 5),
            Lowest,
            None,
        ),
        // The same with a group.
        (
            [2, 0, 1],
            [(no, no, 0), (no, yes, 10)],
            (no, yes, 5),
            Lowest,
            None,
        ),
        // Bus and group: only one of them has room to make.
        (
            [9, 1, 1],
            [(yes, no, 0), (no, yes, 10)],
            (yes, yes, 5),
            Lowest,
            None,
        ),
        // A tie isn't enough.
        (
            [2, 1, 0],
            [(no, no, 0), (yes, no, 5)],
            (yes, no, 5),
            Lowest,
            None,
        ),
        (
            [2, 1, 1],
            [(no, no, 0), (yes, yes, 0)],
            (yes, yes, 5),
            Reject,
            None,
        ),
    ]);
}

#[test]
fn one_voice_that_counts_for_all_full_limits_is_enough() {
    let (yes, no) = (true, false);
    check::<3>(&[
        // All and the bus: the less important one elsewhere stays.
        (
            [3, 1, 0],
            [(no, no, 0), (yes, no, 3), (no, no, 1)],
            (yes, no, 5),
            Lowest,
            Some([yes, no, yes]),
        ),
        // All and the group.
        (
            [3, 0, 1],
            [(no, no, 0), (no, yes, 3), (no, no, 1)],
            (no, yes, 5),
            Oldest,
            Some([yes, no, yes]),
        ),
        // Bus and group, one voice in both, although others are older.
        (
            [9, 2, 2],
            [(yes, no, 0), (no, yes, 0), (yes, yes, 4)],
            (yes, yes, 5),
            Lowest,
            Some([yes, yes, no]),
        ),
        // All three.
        (
            [3, 2, 2],
            [(yes, no, 0), (no, yes, 0), (yes, yes, 9)],
            (yes, yes, 0),
            Oldest,
            Some([yes, yes, no]),
        ),
        // The voice in both is too important: one of each goes.
        (
            [3, 2, 2],
            [(yes, no, 0), (no, yes, 0), (yes, yes, 9)],
            (yes, yes, 5),
            Lowest,
            Some([no, no, yes]),
        ),
        // Only the mixer's own limit.
        (
            [3, 2, 2],
            [(yes, no, 4), (no, yes, 2), (no, no, 2)],
            (no, no, 5),
            Lowest,
            Some([yes, no, yes]),
        ),
    ]);
}

#[test]
fn a_lowered_limit_holds_from_the_next_voice_on() {
    let mut test = Test::new(9, 0, 0);
    let voices = test.start([(true, false, 3), (true, false, 1), (true, false, 2)]);
    test.mixer.set_bus_max_voices(test.bus, 2).unwrap();
    assert_eq!(active(&voices), [true; 3]);
    // Two have to go, and only one may.
    let refused = test.play(true, false, 2, Lowest);
    assert!(matches!(refused, Err(AudioError::VoiceLimit)));
    assert_eq!(active(&voices), [true; 3]);
    test.play(true, false, 3, Lowest).unwrap();
    assert_eq!(active(&voices), [true, false, false]);
    assert_eq!(test.mixer.active_voices(), 2);
}

/// Compares with trying every set of voices.
#[test]
fn as_few_voices_as_possible_stop() {
    let mut rng = quasar_core::Rng::seed_from_u64(5);
    let mut pick = |n: u32| (rng.next_f32() * n as f32) as u32;
    let (mut refused, mut admitted) = (0, 0);
    for _ in 0..3000 {
        let count = 1 + pick(7) as usize;
        let mut test = Test::new(count + pick(2) as usize, 0, 0);
        let kinds: Vec<_> = (0..count)
            .map(|_| (pick(2) == 1, pick(2) == 1, pick(4) as i32))
            .collect();
        let voices: Vec<_> = kinds
            .iter()
            .map(|&(bus, group, priority)| test.play(bus, group, priority, Reject).unwrap())
            .collect();
        let (bus_limit, group_limit) = (pick(4) as usize, pick(4) as usize);
        test.mixer.set_bus_max_voices(test.bus, bus_limit).unwrap();
        test.mixer.set_group_limit(GROUP, group_limit).unwrap();
        let all = test.mixer.config().max_voices;
        let policy = [Reject, Oldest, Lowest][pick(3) as usize];
        let new = (pick(2) == 1, pick(2) == 1, pick(5) as i32);

        let fits = |stopped: u32| {
            let left = |matches: &dyn Fn(&(bool, bool, i32)) -> bool| {
                (0..count)
                    .filter(|&i| stopped & (1 << i) == 0 && matches(&kinds[i]))
                    .count()
            };
            let allowed = (0..count)
                .filter(|&i| stopped & (1 << i) != 0)
                .all(|i| policy == Oldest || (policy == Lowest && kinds[i].2 < new.2));
            allowed
                && left(&|_| true) < all
                && (!new.0 || bus_limit == 0 || left(&|kind| kind.0) < bus_limit)
                && (!new.1 || group_limit == 0 || left(&|kind| kind.1) < group_limit)
        };
        let fewest = (0..1u32 << count)
            .filter(|&set| fits(set))
            .map(u32::count_ones)
            .min();
        let result = test.play(new.0, new.1, new.2, policy);
        let stopped = (0..count)
            .filter(|&i| !voices[i].is_active())
            .fold(0, |set, i| set | 1 << i);
        match fewest {
            Some(fewest) => {
                admitted += 1;
                assert!(result.is_ok() && fits(stopped));
                assert_eq!(stopped.count_ones(), fewest);
            }
            None => {
                refused += 1;
                assert!(matches!(result, Err(AudioError::VoiceLimit)));
                assert_eq!(stopped, 0);
            }
        }
    }
    assert!(refused > 300 && admitted > 300, "{refused} {admitted}");
}

#[test]
fn the_engine_refuses_without_stopping_others() {
    let engine = AudioEngine::silent(EngineConfig {
        max_voices: 2,
        ..Default::default()
    })
    .unwrap();
    let bus = engine.create_bus("bus", 1.0, 1).unwrap();
    let play = |bus, priority| {
        let config = PlaybackConfig {
            bus,
            priority,
            ..Default::default()
        };
        engine.play(clip(), config).unwrap()
    };
    let other = play(BusId::MASTER, 0);
    let important = play(bus, 10);
    let refused = play(bus, 5);
    let start = Instant::now();
    while refused.is_active() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(refused.status(), VoiceStatus::Stopped);
    assert!(other.is_active() && important.is_active());
}
