//! Prediction and lag compensation over the simulated network.
use quasar_math::Vec3;
use quasar_replicate::{
    Channel, Client, EndpointConfig, Event, Hitbox, HitboxHistory, InputLine, Inputs,
    LinkConditions, MAX_PACKET, MemoryNetwork, Prediction, PredictionModel, Reader, Reconcile,
    Server, Writer,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Default)]
struct Body {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Move {
    dx: i8,
    dy: i8,
}

/// Movement with a wind that only the server changes.
struct Walk {
    wind: i32,
}

impl PredictionModel for Walk {
    type State = Body;
    type Input = Move;
    fn step(&mut self, s: &mut Body, i: &Move) {
        s.x += i.dx as i32 * 4 + self.wind;
        s.y += i.dy as i32 * 4;
    }
}

fn input_for(tick: u32) -> Move {
    Move {
        dx: [1, 1, 0, -1, 1][(tick / 7 % 5) as usize],
        dy: [0, 1, -1][(tick / 11 % 3) as usize],
    }
}

const DELAY: u32 = 8;
const LAST_INPUT: u32 = 300;
const WIND_AT: u32 = 60;
const KNOCK_AT: u32 = 120;

#[test]
fn mispredictions_are_corrected_by_rewind_and_replay() {
    let network = MemoryNetwork::new(
        LinkConditions {
            latency: 3,
            jitter: 2,
            loss: 0.1,
            duplicate: 0.02,
        },
        11,
    );
    let server_end = network.endpoint();
    let address = server_end.address();
    let mut server = Server::new(server_end, EndpointConfig::default());
    let mut client = Client::new(network.endpoint(), address, "p1", EndpointConfig::default());

    let mut prediction = Prediction::new(Walk { wind: 0 }, Body::default(), 64);
    let mut server_model = Walk { wind: 0 };
    let mut server_body = Body::default();
    // Each input is run again exactly, so none may be left out.
    let mut line = InputLine::new(64);
    let (mut wind, mut knock) = (false, false);
    let mut lost = 0;
    let mut conn = None;
    let mut client_tick = 0u32;
    let mut server_tick = 0u32;
    let mut processed = 0u32;
    let mut corrections = Vec::new();
    let mut now = 0;

    for _ in 0..2000 {
        now += 16;
        server.update(now).unwrap();
        client.update(now).unwrap();
        network.step();

        for event in server.take_events() {
            match event {
                Event::Connected(id) => conn = Some(id),
                Event::Message { payload, .. } => {
                    line.hear(Inputs::read(&payload).unwrap());
                }
                _ => {}
            }
        }
        for event in client.take_events() {
            if let Event::Message {
                payload, channel, ..
            } = event
            {
                let mut r = Reader(&payload);
                if channel == Channel::Reliable {
                    prediction.model_mut().wind = r.u32().unwrap() as i32;
                    continue;
                }
                let tick = r.u32().unwrap();
                let body = Body {
                    x: r.u32().unwrap() as i32,
                    y: r.u32().unwrap() as i32,
                };
                if let Reconcile::Corrected { replayed, .. } = prediction.reconcile(tick, body) {
                    corrections.push((tick, replayed));
                }
            }
        }
        let Some(id) = conn.filter(|_| client.is_connected()) else {
            continue;
        };

        // Client: predict this tick and send the newest unconfirmed inputs.
        if client_tick < LAST_INPUT {
            client_tick += 1;
            prediction.predict(client_tick, input_for(client_tick));
        }
        let waiting = prediction.unconfirmed().count();
        let mut recent = prediction.unconfirmed().skip(waiting.saturating_sub(8));
        if let Some((first, input)) = recent.next() {
            let ticks = std::iter::once(input).chain(recent.map(|(_, i)| i));
            let inputs = Inputs {
                round: 0,
                seen: 0.0,
                first,
                ticks: ticks.copied().collect(),
            };
            client.send(Channel::Unreliable, &inputs.write(MAX_PACKET));
        }

        // Server: process client input DELAY ticks behind, as a jitter buffer.
        server_tick += 1;
        if server_tick > DELAY
            && let Some((tick, input)) = line.take()
        {
            lost += tick - processed - 1;
            processed = tick;
            if processed >= WIND_AT && !std::mem::replace(&mut wind, true) {
                server_model.wind = 1;
                let mut buf = Vec::new();
                let mut w = Writer(&mut buf);
                w.u32(1);
                server.send(id, Channel::Reliable, &buf);
            }
            if processed >= KNOCK_AT && !std::mem::replace(&mut knock, true) {
                server_body.x -= 50; // knockback the client cannot predict
            }
            server_model.step(&mut server_body, &input);
        }
        if processed > 0 {
            let mut buf = Vec::new();
            let mut w = Writer(&mut buf);
            w.u32(processed);
            w.u32(server_body.x as u32);
            w.u32(server_body.y as u32);
            server.send(id, Channel::Unreliable, &buf);
        }
        if processed == LAST_INPUT && prediction.last_reconciled() == Some(LAST_INPUT) {
            break;
        }
    }

    assert_eq!(processed, LAST_INPUT, "server processed every tick");
    assert_eq!(prediction.last_reconciled(), Some(LAST_INPUT));
    assert_eq!(
        *prediction.state(),
        server_body,
        "client ends where the server is"
    );
    let stats = prediction.stats();
    assert!(stats.confirmed > 100, "{stats:?}");
    assert!(stats.replayed > 0, "{stats:?}");
    // The wind change and the knockback each force a rewind that replays
    // the inputs still in flight.
    assert!(
        corrections
            .iter()
            .any(|(t, r)| (WIND_AT..WIND_AT + 20).contains(t) && *r > 0),
        "{corrections:?}"
    );
    assert!(
        corrections
            .iter()
            .any(|(t, r)| (KNOCK_AT..KNOCK_AT + 20).contains(t) && *r > 0),
        "{corrections:?}"
    );
    // Once the wind is known, the only mispredictions left are inputs the
    // server never received (sending them again makes those rare despite 10%
    // loss).
    let late = corrections
        .iter()
        .filter(|(t, _)| *t > KNOCK_AT + 20)
        .count() as u32;
    assert!(late <= lost && lost < 5, "{corrections:?} {lost}");
}

#[test]
fn prediction_without_errors_never_rewinds() {
    let mut client = Prediction::new(Walk { wind: 2 }, Body::default(), 64);
    let mut server = Walk { wind: 2 };
    let mut truth = Body::default();
    let mut history = Vec::new();
    for t in 1..=40 {
        client.predict(t, input_for(t));
        server.step(&mut truth, &input_for(t));
        history.push((t, truth.clone()));
    }
    for (t, s) in history.into_iter().step_by(3) {
        assert_eq!(client.reconcile(t, s), Reconcile::Confirmed);
    }
    assert_eq!(client.reconcile(5, Body::default()), Reconcile::Stale);
    assert_eq!(client.stats().corrections, 0);
}

// Lag compensation -----------------------------------------------------------

const SPEED: f32 = 0.5;
const INTERP: f64 = 2.0;

fn target_x(tick: u32) -> f32 {
    tick as f32 * SPEED
}

#[test]
fn shots_hit_where_the_shooter_saw_the_target() {
    let network = MemoryNetwork::new(
        LinkConditions {
            latency: 4,
            jitter: 1,
            loss: 0.05,
            duplicate: 0.0,
        },
        5,
    );
    let server_end = network.endpoint();
    let address = server_end.address();
    let mut server = Server::new(server_end, EndpointConfig::default());
    let mut client = Client::new(
        network.endpoint(),
        address,
        "shooter",
        EndpointConfig::default(),
    );
    let mut history = HitboxHistory::new(32);
    let half = Vec3::splat(0.5);
    let mut conn = None;
    let mut tick = 0u32;
    let mut seen: Vec<(u32, f32)> = Vec::new();
    let mut shots_sent = 0;
    let mut results = Vec::new();
    let mut now = 0;

    for _ in 0..1000 {
        now += 16;
        server.update(now).unwrap();
        client.update(now).unwrap();
        network.step();
        for event in server.take_events() {
            match event {
                Event::Connected(id) => conn = Some(id),
                Event::Message { payload, .. } => {
                    let mut r = Reader(&payload);
                    let view =
                        f64::from_bits(u64::from_le_bytes(r.take(8).unwrap().try_into().unwrap()));
                    let ox = f32::from_bits(r.u32().unwrap());
                    let origin = Vec3::new(ox, 0.0, 10.0);
                    let dir = Vec3::NEG_Z;
                    let rewound = history.raycast(view, origin, dir, 100.0, None);
                    let current = history.raycast(tick as f64, origin, dir, 100.0, None);
                    results.push((view, rewound, current));
                }
                _ => {}
            }
        }
        for event in client.take_events() {
            if let Event::Message { payload, .. } = event {
                let mut r = Reader(&payload);
                let t = r.u32().unwrap();
                let x = f32::from_bits(r.u32().unwrap());
                seen.push((t, x));
                seen.sort_by_key(|s| s.0);
                seen.dedup_by_key(|s| s.0);
            }
        }
        let Some(id) = conn.filter(|_| client.is_connected()) else {
            continue;
        };
        tick += 1;
        history.record(
            tick,
            vec![Hitbox::centered(
                1u8,
                Vec3::new(target_x(tick), 0.0, 0.0),
                half,
            )],
        );
        let mut buf = Vec::new();
        let mut w = Writer(&mut buf);
        w.u32(tick);
        w.u32(target_x(tick).to_bits());
        server.send(id, Channel::Unreliable, &buf);

        // The client renders the target INTERP ticks behind the newest
        // snapshot and fires at what it sees every 20 ticks.
        if let Some(&(latest, _)) = seen.last()
            && seen.len() > 4
            && tick.is_multiple_of(20)
        {
            let view = latest as f64 - INTERP;
            let i = seen.partition_point(|s| (s.0 as f64) <= view);
            let (t0, x0) = seen[i - 1];
            let (t1, x1) = seen[i];
            let f = ((view - t0 as f64) / (t1 - t0) as f64) as f32;
            let x = x0 + (x1 - x0) * f;
            let mut buf = Vec::new();
            let mut w = Writer(&mut buf);
            w.bytes(&view.to_bits().to_le_bytes());
            w.u32(x.to_bits());
            client.send(Channel::Reliable, &buf);
            shots_sent += 1;
        }
        if shots_sent >= 10 && results.len() == shots_sent {
            break;
        }
    }

    assert_eq!(results.len(), 10, "every shot checked");
    for (view, rewound, current) in &results {
        let hit = rewound.expect("rewound check hits what the shooter saw");
        assert_eq!(hit.key, 1);
        assert!((hit.time - view).abs() < 1e-9, "no clamping needed");
        assert!((hit.distance - 9.5).abs() < 1e-3, "{hit:?}");
        assert!(current.is_none(), "without rewind the target has moved on");
    }
}

#[test]
fn rewind_interpolates_and_clamps_to_the_window() {
    let mut h = HitboxHistory::new(4);
    for t in 1..=6 {
        h.record(
            t,
            vec![Hitbox::centered(
                'a',
                Vec3::new(t as f32, 0.0, 0.0),
                Vec3::splat(0.1),
            )],
        );
    }
    assert_eq!(h.window(), Some((3, 6)));
    let mid = h.at(4.5).unwrap();
    assert!((mid[0].min.x - 4.4).abs() < 1e-5);
    // A shot claiming to look far into the past is checked at the oldest
    // recorded tick, never earlier.
    let hit = h
        .raycast(
            0.0,
            Vec3::new(3.0, 0.0, 5.0),
            Vec3::new(0.0, 0.0, -2.0),
            10.0,
            None,
        )
        .unwrap();
    assert_eq!(hit.time, 3.0);
    assert!(
        h.raycast(0.0, Vec3::new(3.0, 0.0, 5.0), Vec3::NEG_Z, 10.0, Some('a'))
            .is_none(),
        "ignored key"
    );
    // What a client says may be no number: that hits nothing.
    let away = Vec3::Y;
    for (time, from) in [(f64::NAN, Vec3::ZERO), (4.0, Vec3::splat(f32::NAN))] {
        assert_eq!(h.raycast(time, from, away, 10.0, None), None);
    }
    assert!(h.at(f64::NAN).is_none());
}

#[test]
fn boxes_are_found_in_any_order() {
    let mut h = HitboxHistory::new(4);
    let at = |key, x| Hitbox::centered(key, Vec3::X * x, Vec3::ONE);
    h.record(1, vec![at('a', 0.0), at('b', 10.0)]);
    h.record(2, vec![at('b', 20.0), at('c', 5.0), at('a', 1.0)]);
    let x = |time| -> Vec<(char, f32)> {
        let boxes = h.at(time).unwrap();
        boxes.iter().map(|b| (b.key, b.min.x + 1.0)).collect()
    };
    assert_eq!(x(1.25), [('a', 0.25), ('b', 12.5)]);
    assert_eq!(x(1.75), [('b', 17.5), ('c', 5.0), ('a', 0.75)]);
}
