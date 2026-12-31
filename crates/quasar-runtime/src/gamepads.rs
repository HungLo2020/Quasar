//! Controllers in a game that `run_windowed` runs.

use quasar_ecs::prelude::*;
use quasar_input::Vibration;

/// The controller the player used last (a resource every [`crate::App`]
/// has). What its sticks and buttons do is in [`crate::Input`], with the
/// keyboard and mouse.
///
/// The windowed runner connects it with the `gamepads` feature. Without the
/// feature or a window, and in the editor's play mode, asking it to vibrate
/// does nothing.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct Gamepads {
    vibration: Option<Vibration>,
    can_vibrate: bool,
}

impl Gamepads {
    /// Shakes the controller after this frame, unless the player has gone
    /// over to the keyboard or mouse, or to another window. The latest one
    /// asked for replaces the one that runs; [`Vibration::STOP`] ends it.
    pub fn vibrate(&mut self, vibration: Vibration) {
        self.vibration = Some(vibration);
    }

    /// Whether a controller is connected that can vibrate, for a settings
    /// screen. [`Self::vibrate`] needs no check.
    pub fn can_vibrate(&self) -> bool {
        self.can_vibrate
    }

    /// Takes what was asked for since the last call, as the windowed runner
    /// does after each frame. For hosts with their own loop, and tests.
    pub fn take_vibration(&mut self) -> Option<Vibration> {
        self.vibration.take()
    }
}

#[cfg(all(feature = "gamepads", feature = "desktop"))]
pub(crate) use native::NativeGamepads;

#[cfg(all(feature = "gamepads", feature = "desktop"))]
mod native {
    use super::*;
    use crate::input::{ActionBindings, Input};
    use crate::window::WindowState;
    use quasar_input::{
        Bindings, FrameInput, GamepadHub, GamepadId, GilrsGamepads, InputDevice, PlayerId,
    };

    /// The connected controllers, on their way into [`Input`].
    pub(crate) struct NativeGamepads {
        native: GilrsGamepads,
        pads: Pads,
    }

    impl NativeGamepads {
        /// `None`, with a line on stderr, where the system has no controllers
        /// to offer.
        pub(crate) fn open() -> Option<Self> {
            match GilrsGamepads::new() {
                Ok(native) => Some(Self {
                    native,
                    pads: Pads::default(),
                }),
                Err(error) => {
                    eprintln!("quasar-runtime: controllers unavailable: {error}");
                    None
                }
            }
        }

        /// Adds the controllers to this frame's [`Input`].
        pub(crate) fn read(&mut self, world: &mut World) {
            // Those that were just plugged in need a player before their
            // events are read.
            self.native.connected(&mut self.pads.hub);
            self.pads.seat(world);
            if let Err(error) = self.native.poll(&mut self.pads.hub) {
                eprintln!("quasar-runtime: controllers: {error}");
            }
            let before = self.pads.latest;
            self.pads.merge(world);
            if self.pads.latest != before {
                let latest = self.pads.latest;
                world.resource_mut::<Gamepads>().can_vibrate =
                    latest.is_some_and(|id| self.native.can_vibrate(id));
            }
        }

        /// Plays the vibration the frame's systems asked for.
        pub(crate) fn vibrate(&mut self, world: &mut World) {
            (self.pads).vibrate(world, |id, vibration| self.native.vibrate(id, vibration));
        }
    }

    /// Every controller plays the one [`Input`]: each has a player of its own
    /// in the hub, and what they do is added together.
    #[derive(Default)]
    struct Pads {
        hub: GamepadHub,
        frame: FrameInput,
        frames: u64,
        bindings_generation: u64,
        /// The controller used last, or the first while none was used.
        latest: Option<GamepadId>,
        /// The player's hands are on it, and the window has focus.
        in_use: bool,
        /// The controller that was last made to vibrate, which is not always
        /// `latest`. It may have ended by itself.
        shaking: Option<GamepadId>,
    }

    impl Pads {
        /// Gives every controller a player with the app's bindings.
        fn seat(&mut self, world: &World) {
            let bindings = world.get_resource::<ActionBindings>();
            if let Some(bindings) = bindings
                && bindings.generation != self.bindings_generation
            {
                self.bindings_generation = bindings.generation;
                for player in self.hub.players_mut() {
                    bind(&mut player.input, &bindings.bindings);
                }
            }
            let taken = |hub: &GamepadHub, id| hub.players().any(|p| p.gamepad() == Some(id));
            let new: Vec<GamepadId> = (self.hub.devices().iter().map(|info| info.id))
                .filter(|id| !taken(&self.hub, *id))
                .collect();
            for id in new {
                let free = self.hub.players().find(|p| p.gamepad().is_none());
                let free = free.map(|p| p.id).or_else(|| {
                    let next = PlayerId::new(u8::try_from(self.hub.players().count()).ok()?);
                    self.hub.add_player(next).ok()?;
                    if let Some(bindings) = bindings {
                        bind(&mut self.hub.player_mut(next)?.input, &bindings.bindings);
                    }
                    Some(next)
                });
                if let Some(player) = free {
                    let _ = self.hub.assign(player, id);
                }
            }
        }

        /// Adds what the controllers did to the app's [`Input`].
        fn merge(&mut self, world: &mut World) {
            let focused = world
                .get_resource::<WindowState>()
                .is_some_and(|w| w.focused);
            if !focused {
                self.hub.release_all();
            }
            self.frames += 1;
            let mut input = world.resource_mut::<Input>();
            for player in self.hub.players_mut() {
                self.frame.capture(&player.input, self.frames);
                input.0.merge(&self.frame);
                player.input.consume_edges();
            }
            self.in_use = focused && input.0.last_active_device() == Some(InputDevice::Gamepad);
            let last = self.hub.last_active_player();
            let last = last.and_then(|player| self.hub.assignment(player));
            self.latest = last.or_else(|| self.hub.devices().iter().next().map(|info| info.id));
        }

        /// Plays the vibration asked for with `play`, which says whether the
        /// controller can. At most one controller vibrates.
        fn vibrate(
            &mut self,
            world: &mut World,
            mut play: impl FnMut(GamepadId, Vibration) -> bool,
        ) {
            // An unplugged one has stopped, and may come back as the same.
            let connected = |id: &GamepadId| self.hub.devices().iter().any(|info| info.id == *id);
            self.shaking = self.shaking.filter(connected);
            let Some(vibration) = world.resource_mut::<Gamepads>().take_vibration() else {
                return;
            };
            // One that runs can always be ended.
            if vibration == Vibration::STOP {
                if let Some(id) = self.shaking.take() {
                    play(id, Vibration::STOP);
                }
                return;
            }
            let Some(id) = self.latest.filter(|_| self.in_use) else {
                return;
            };
            if let Some(other) = self.shaking.take().filter(|other| *other != id) {
                play(other, Vibration::STOP);
            }
            self.shaking = play(id, vibration).then_some(id);
        }
    }

    fn bind(input: &mut quasar_input::InputState, bindings: &Bindings) {
        if let Err(error) = input.set_bindings(bindings.clone()) {
            eprintln!("quasar-runtime: invalid action bindings: {error}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::App;
        use quasar_input::{
            Binding, Button, GamepadAxis, GamepadButton, GamepadFingerprint, InputState, Key,
        };
        use std::time::Duration;

        const SHAKE: Vibration = Vibration::new(0.5, Duration::from_millis(200));

        struct Game {
            app: App,
            window: InputState,
            pads: Pads,
        }

        impl Game {
            fn new() -> Self {
                let mut app = App::new();
                app.insert_resource(WindowState {
                    focused: true,
                    ..Default::default()
                });
                Self {
                    app,
                    window: InputState::default(),
                    pads: Pads::default(),
                }
            }

            fn plug_in(&mut self, name: &str) -> GamepadId {
                let id = self.pads.hub.connect(GamepadFingerprint::new(name));
                self.pads.seat(self.app.world());
                id
            }

            /// One frame, in which a system asks for `SHAKE`. Returns what
            /// would shake.
            fn frame(&mut self) -> Option<GamepadId> {
                let world = self.app.world_mut();
                world.resource_mut::<Input>().0.capture(&self.window, 0);
                self.window.consume_edges();
                self.pads.seat(world);
                self.pads.merge(world);
                world.resource_mut::<Gamepads>().vibrate(SHAKE);
                let played = self.vibrate(None);
                assert_eq!(self.gamepads().take_vibration(), None);
                let id = played.last()?.0;
                assert_eq!(played.last(), Some(&(id, SHAKE)));
                Some(id)
            }

            fn gamepads(&mut self) -> Mut<'_, Gamepads> {
                self.app.world_mut().resource_mut::<Gamepads>()
            }

            /// What the controllers are told; `broken` can't vibrate.
            fn vibrate(&mut self, broken: Option<GamepadId>) -> Vec<(GamepadId, Vibration)> {
                let mut played = Vec::new();
                self.pads.vibrate(self.app.world_mut(), |id, vibration| {
                    played.push((id, vibration));
                    Some(id) != broken
                });
                played
            }

            fn stop(&mut self) -> Vec<(GamepadId, Vibration)> {
                self.gamepads().vibrate(Vibration::STOP);
                self.vibrate(None)
            }

            /// One frame in which no system asks for anything.
            fn quiet_frame(&mut self) {
                let world = self.app.world_mut();
                world.resource_mut::<Input>().0.capture(&self.window, 0);
                self.window.consume_edges();
                self.pads.seat(world);
                self.pads.merge(world);
                assert_eq!(self.vibrate(None), []);
            }

            fn input(&self) -> &FrameInput {
                &self.app.world().resource::<Input>().0
            }
        }

        #[test]
        fn every_controller_plays_and_the_one_used_last_shakes() {
            let mut game = Game::new();
            let mut bindings = Bindings::default();
            bindings.bind("jump", Binding::gamepad_button(GamepadButton::South));
            game.app.insert_resource(ActionBindings::new(bindings));
            assert_eq!(game.frame(), None);

            let (one, two) = (game.plug_in("one"), game.plug_in("two"));
            assert_eq!(game.frame(), None, "nobody has touched them");

            let south = Button::Gamepad(GamepadButton::South);
            game.pads.hub.button(one, GamepadButton::South, true);
            assert_eq!(game.frame(), Some(one));
            assert!(game.input().button_pressed(south) && game.input().action("jump").pressed);
            assert_eq!(game.frame(), Some(one));
            assert!(game.input().button_held(south) && !game.input().button_pressed(south));

            game.pads.hub.axis(two, GamepadAxis::LeftStickX, 1.0);
            assert_eq!(game.frame(), Some(two));
            assert_eq!(game.input().gamepad_axis(GamepadAxis::LeftStickX), 1.0);
            assert!(game.input().button_held(south));

            // Unplugged: it lets go, and its place is free for the next one.
            game.pads.hub.disconnect(two);
            game.frame();
            assert_eq!(game.input().gamepad_axis(GamepadAxis::LeftStickX), 0.0);
            let three = game.plug_in("three");
            assert_eq!(game.pads.hub.players().count(), 2);
            game.pads.hub.button(three, GamepadButton::South, true);
            assert_eq!(game.frame(), Some(three));
        }

        #[test]
        fn only_the_controller_that_vibrates_is_stopped() {
            let mut game = Game::new();
            let (one, two) = (game.plug_in("one"), game.plug_in("two"));
            let stop = |id| (id, Vibration::STOP);
            let press = |game: &mut Game, id| {
                game.pads.hub.button(id, GamepadButton::South, false);
                game.pads.hub.button(id, GamepadButton::South, true);
            };
            press(&mut game, one);
            assert_eq!(game.frame(), Some(one));
            press(&mut game, two);
            game.quiet_frame();
            assert_eq!(game.stop(), [stop(one)]);

            // A new one elsewhere ends the old one first.
            press(&mut game, one);
            assert_eq!(game.frame(), Some(one));
            press(&mut game, two);
            game.quiet_frame();
            game.gamepads().vibrate(SHAKE);
            assert_eq!(game.vibrate(None), [stop(one), (two, SHAKE)]);
            assert_eq!(game.stop(), [stop(two)]);

            // Also where the new one can't vibrate.
            press(&mut game, one);
            assert_eq!(game.frame(), Some(one));
            press(&mut game, two);
            game.quiet_frame();
            game.gamepads().vibrate(SHAKE);
            assert_eq!(game.vibrate(Some(two)), [stop(one), (two, SHAKE)]);
            assert_eq!(game.stop(), []);
        }

        #[test]
        fn an_unplugged_controller_is_forgotten() {
            let mut game = Game::new();
            let (one, two) = (game.plug_in("one"), game.plug_in("two"));
            game.pads.hub.button(one, GamepadButton::South, true);
            assert_eq!(game.frame(), Some(one));
            game.pads.hub.disconnect(one);
            game.quiet_frame();
            let again = game.plug_in("one");
            game.quiet_frame();
            assert_eq!(game.stop(), [], "neither {again:?} nor {two:?} vibrates");
        }

        #[test]
        fn it_is_still_while_the_player_uses_the_keyboard_or_another_window() {
            let mut game = Game::new();
            let pad = game.plug_in("pad");
            game.pads.hub.button(pad, GamepadButton::East, true);
            assert_eq!(game.frame(), Some(pad));
            assert!(game.input().active_device_changed());
            assert_eq!(game.frame(), Some(pad));
            assert!(!game.input().active_device_changed());

            game.window.key(Key::KeyW, true);
            assert_eq!(game.frame(), None);
            assert!(game.input().active_device_changed());
            assert_eq!(game.stop(), [(pad, Vibration::STOP)]);
            assert_eq!(game.stop(), [], "it is still already");

            game.pads.hub.button(pad, GamepadButton::South, true);
            assert_eq!(game.frame(), Some(pad));
            game.app.world_mut().resource_mut::<WindowState>().focused = false;
            assert_eq!(game.frame(), None);
            let south = Button::Gamepad(GamepadButton::South);
            assert!(!game.input().button_held(south));
            game.pads.hub.button(pad, GamepadButton::West, true);
            game.frame();
            let west = Button::Gamepad(GamepadButton::West);
            assert!(!game.input().button_pressed(west), "not in the background");
        }
    }
}
