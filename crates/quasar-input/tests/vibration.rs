#![cfg(all(feature = "gilrs", target_os = "linux"))]
//! Vibration through the kernel and `gilrs`, on a controller made with uinput.
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, EventSummary, FFEffectCode, FFEffectKind,
    FFStatusCode, InputId, KeyCode, KeyEvent, UInputCode, UinputAbsSetup, uinput::VirtualDevice,
};
use quasar_input::{GamepadButton, GamepadHub, GamepadId, GilrsGamepads, PlayerId, Vibration};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle, sleep},
    time::{Duration, Instant},
};

type Shakes = Arc<Mutex<Vec<(Instant, u16, u16)>>>;

/// An Xbox controller that writes down each change of its two motors.
struct Pad {
    shakes: Shakes,
    unplug: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Pad {
    fn plug_in(motors: bool) -> Self {
        let keys = [
            KeyCode::BTN_SOUTH,
            KeyCode::BTN_EAST,
            KeyCode::BTN_NORTH,
            KeyCode::BTN_WEST,
            KeyCode::BTN_TL,
            KeyCode::BTN_TR,
            KeyCode::BTN_SELECT,
            KeyCode::BTN_START,
            KeyCode::BTN_MODE,
            KeyCode::BTN_THUMBL,
            KeyCode::BTN_THUMBR,
        ];
        let stick = AbsInfo::new(0, -32768, 32767, 16, 128, 0);
        let mut pad = VirtualDevice::builder()
            .expect("open /dev/uinput for writing")
            .name("Quasar test pad")
            .input_id(InputId::new(evdev::BusType::BUS_USB, 0x045e, 0x028e, 0x110))
            .with_keys(&AttributeSet::from_iter(keys))
            .unwrap();
        for axis in [
            AbsoluteAxisCode::ABS_X,
            AbsoluteAxisCode::ABS_Y,
            AbsoluteAxisCode::ABS_RX,
            AbsoluteAxisCode::ABS_RY,
        ] {
            pad = pad
                .with_absolute_axis(&UinputAbsSetup::new(axis, stick))
                .unwrap();
        }
        if motors {
            let kinds = [
                FFEffectCode::FF_RUMBLE,
                FFEffectCode::FF_PERIODIC,
                FFEffectCode::FF_SQUARE,
                FFEffectCode::FF_TRIANGLE,
                FFEffectCode::FF_SINE,
                FFEffectCode::FF_GAIN,
            ];
            pad = pad
                .with_ff(&AttributeSet::from_iter(kinds))
                .unwrap()
                .with_ff_effects_max(16);
        }
        let mut device = pad.build().unwrap();
        let shakes = Shakes::default();
        let unplug = Arc::new(AtomicBool::new(false));
        let thread = {
            let (shakes, unplug) = (shakes.clone(), unplug.clone());
            thread::spawn(move || {
                // Without motors nothing is ever sent to it, and reading waits.
                let mut uploaded = (0, 0);
                let mut now = (0, 0);
                let mut pressed = false;
                while !unplug.load(Ordering::Relaxed) {
                    pressed = !pressed;
                    let press = KeyEvent::new(KeyCode::BTN_EAST, pressed.into());
                    device.emit(&[*press]).unwrap();
                    if !motors {
                        sleep(Duration::from_millis(20));
                        continue;
                    }
                    let events: Vec<_> = device.fetch_events().unwrap().collect();
                    for event in events {
                        match event.destructure() {
                            EventSummary::UInput(event, UInputCode::UI_FF_UPLOAD, ..) => {
                                let mut upload = device.process_ff_upload(event).unwrap();
                                if let FFEffectKind::Rumble {
                                    strong_magnitude,
                                    weak_magnitude,
                                } = upload.effect().kind
                                {
                                    uploaded = (strong_magnitude, weak_magnitude);
                                }
                                upload.set_effect_id(0);
                                upload.set_retval(0);
                            }
                            EventSummary::UInput(event, UInputCode::UI_FF_ERASE, ..) => {
                                device.process_ff_erase(event).unwrap();
                            }
                            EventSummary::ForceFeedback(_, FFEffectCode(0), value)
                                if value == FFStatusCode::FF_STATUS_PLAYING.0.into()
                                    && uploaded != now =>
                            {
                                now = uploaded;
                                let shake = (Instant::now(), now.0, now.1);
                                shakes.lock().unwrap().push(shake);
                            }
                            _ => {}
                        }
                    }
                }
            })
        };
        Self {
            shakes,
            unplug,
            thread: Some(thread),
        }
    }

    /// The changes since the last call.
    fn take(&self) -> Vec<(Instant, u16, u16)> {
        std::mem::take(&mut self.shakes.lock().unwrap())
    }

    fn strengths(&self) -> Vec<(u16, u16)> {
        self.take().iter().map(|(_, s, w)| (*s, *w)).collect()
    }

    fn unplug(&mut self) {
        self.unplug.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

struct Player {
    native: GilrsGamepads,
    hub: GamepadHub,
}

impl Player {
    fn play(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.native.poll(&mut self.hub).unwrap();
            sleep(Duration::from_millis(5));
        }
    }

    /// Waits until `count` controllers are connected.
    fn wait_for(&mut self, count: usize) {
        let start = Instant::now();
        while self.hub.devices().len() != count {
            assert!(start.elapsed() < Duration::from_secs(20), "{:?}", self.hub);
            self.play(Duration::from_millis(20));
        }
    }

    fn newest(&self) -> GamepadId {
        self.hub.devices().iter().last().unwrap().id
    }
}

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

#[test]
#[ignore = "needs udev, and access to /dev/uinput and /dev/input"]
fn a_controller_shakes_as_asked_and_stops() {
    let mut player = Player {
        native: GilrsGamepads::new().unwrap(),
        hub: GamepadHub::new(),
    };
    player.play(ms(100));
    let others = player.hub.devices().len();

    let mut one = Pad::plug_in(true);
    player.wait_for(others + 1);
    let first = player.newest();
    let id = PlayerId::new(0);
    player.hub.add_player(id).unwrap();
    player.hub.assign(id, first).unwrap();
    assert!(player.native.can_vibrate(first));
    player.play(ms(200));
    let input = &player.hub.player(id).unwrap().input;
    let east = quasar_input::Button::Gamepad(GamepadButton::East);
    assert!(input.press_count(east) > 0 || input.button_pressed(east));
    assert_eq!(one.strengths(), [], "still until asked");

    // The right strength on each motor, for the right time, and once.
    let both = Vibration {
        strong: 1.0,
        weak: 0.25,
        duration: ms(400),
    };
    let asked = Instant::now();
    assert!(player.native.vibrate(first, both));
    player.play(ms(2000));
    let shakes = one.take();
    let strengths: Vec<_> = shakes.iter().map(|(_, s, w)| (*s, *w)).collect();
    assert_eq!(strengths, [(65535, 16383), (0, 0)]);
    let (delay, lasted) = (shakes[0].0 - asked, shakes[1].0 - shakes[0].0);
    println!("started after {delay:?}, lasted {lasted:?}");
    assert!(delay < ms(200) && lasted > ms(300) && lasted < ms(500));

    // A new one replaces it, and it can be ended.
    assert!(player.native.vibrate(first, Vibration::new(1.0, ms(5000))));
    player.play(ms(300));
    assert!(player.native.vibrate(first, Vibration::new(0.5, ms(5000))));
    player.play(ms(300));
    assert!(player.native.vibrate(first, Vibration::STOP));
    player.play(ms(300));
    assert_eq!(one.strengths(), [(65535, 65535), (32767, 32767), (0, 0)]);

    // Values out of range are full strength or none.
    assert!(player.native.vibrate(
        first,
        Vibration {
            strong: 7.0,
            weak: f32::NAN,
            duration: Duration::MAX,
        }
    ));
    player.play(ms(200));
    assert_eq!(one.strengths(), [(65535, 0)]);
    assert!(player.native.vibrate(first, Vibration::STOP));

    // Each controller on its own, and one that cannot says so.
    let two = Pad::plug_in(true);
    player.wait_for(others + 2);
    let second = player.newest();
    let mut plain = Pad::plug_in(false);
    player.wait_for(others + 3);
    let third = player.newest();
    one.take();
    assert!(player.native.vibrate(second, Vibration::new(1.0, ms(100))));
    assert!(!player.native.can_vibrate(third));
    assert!(!player.native.vibrate(third, Vibration::new(1.0, ms(100))));
    player.play(ms(400));
    assert_eq!(one.strengths(), []);
    assert_eq!(two.strengths(), [(65535, 65535), (0, 0)]);

    // Unplugged while it shakes.
    assert!(
        player
            .native
            .vibrate(first, Vibration::new(1.0, ms(60_000)))
    );
    player.play(ms(200));
    one.unplug();
    player.wait_for(others + 2);
    assert!(!player.native.can_vibrate(first));
    assert!(!player.native.vibrate(first, Vibration::new(1.0, ms(100))));
    assert!(player.native.vibrate(second, Vibration::new(1.0, ms(100))));
    player.play(ms(300));
    assert_eq!(two.strengths(), [(65535, 65535), (0, 0)]);

    // Dropping the connection ends what runs.
    assert!(
        player
            .native
            .vibrate(second, Vibration::new(1.0, ms(60_000)))
    );
    player.play(ms(200));
    drop(player);
    sleep(ms(300));
    assert_eq!(two.strengths(), [(65535, 65535), (0, 0)]);
    plain.unplug();
}
