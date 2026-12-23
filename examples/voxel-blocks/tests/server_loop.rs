//! The voxel server under `quasar-runtime`'s server loop: a listen server on
//! its own thread keeps 20 ticks per second while the client renders
//! slowly (#123), and between-ticks background work keeps making progress
//! when ticks overrun (#124).

use quasar_replicate::{
    Channel, Client, EndpointConfig, Event, ListenLink, MemoryTransport, Server,
};
use quasar_runtime::prelude::*;
use quasar_systems::voxel::Voxels;
use std::collections::VecDeque;
use std::thread;
use std::time::{Duration, Instant};
use voxel_blocks::server::{ServerSettings, server_app};

fn settings() -> ServerSettings {
    ServerSettings {
        radius: 2,
        workers: 2,
        ..ServerSettings::default()
    }
}

/// Milliseconds since the side's own start (each side keeps its own clock).
#[derive(Resource)]
struct Since(Instant);

impl Since {
    fn ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

#[derive(Resource)]
struct ServerEnd(Server<MemoryTransport>);

#[derive(Resource)]
struct ClientEnd(Client<MemoryTransport>);

/// Server ticks the client heard about, in order.
#[derive(Resource, Default)]
struct Heard(Vec<u64>);

fn server_receive(mut end: ResMut<ServerEnd>, since: Res<Since>) {
    end.0.update(since.ms()).expect("server endpoint");
    end.0.take_events();
}

fn server_send_tick(mut end: ResMut<ServerEnd>, clock: Res<Clock>) {
    end.0
        .broadcast(Channel::Reliable, &clock.tick().to_le_bytes());
}

fn client_receive(mut end: ResMut<ClientEnd>, since: Res<Since>, mut heard: ResMut<Heard>) {
    end.0.update(since.ms()).expect("client endpoint");
    for event in end.0.take_events() {
        if let Event::Message { payload, .. } = event {
            heard
                .0
                .push(u64::from_le_bytes(payload[..8].try_into().unwrap()));
        }
    }
}

#[test]
fn listen_server_ticks_at_20_hz_while_the_client_renders_at_4_fps() {
    let (server_end, client_end) = ListenLink::threaded("player", EndpointConfig::default());
    let server = ListenServer::spawn(
        move || {
            // The same app a dedicated server runs.
            let mut app = server_app(ServerSettings {
                autoplay: true,
                ..settings()
            });
            app.set_role(Role::Server)
                .insert_resource(Since(Instant::now()))
                .insert_resource(ServerEnd(server_end))
                .add_systems(InputSchedule, server_receive)
                .add_systems(PostTick, server_send_tick)
                .add_systems(BetweenTicks, server_receive);
            app
        },
        ServerRun::default(),
    )
    .unwrap();
    let handle = server.handle().clone();
    while handle.status() == ServerStatus::Starting {
        thread::sleep(Duration::from_millis(5));
    }
    let start_tick = handle.tick();
    let start = Instant::now();

    let mut client = App::new();
    client
        .set_role(Role::Client)
        .add_plugins(ListenServerPlugin::new(server))
        .insert_resource(Since(Instant::now()))
        .insert_resource(ClientEnd(client_end))
        .init_resource::<Heard>()
        .add_systems(InputSchedule, client_receive);
    // A slow client: 250 ms frames.
    for _ in 0..6 {
        client.update();
        thread::sleep(Duration::from_millis(250));
    }
    client.update();
    let elapsed = start.elapsed().as_secs_f64();
    let ticks = (handle.tick() - start_tick) as f64;
    assert!(
        ticks >= elapsed * 20.0 * 0.8 && ticks <= elapsed * 20.0 + 2.0,
        "{ticks} server ticks in {elapsed:.2} s"
    );
    // The client heard every tick, several per frame, in order. Connecting
    // takes an answer from its first two frames, which are 10 ticks.
    let heard = client.world().resource::<Heard>().0.clone();
    assert!(heard.windows(2).all(|w| w[1] == w[0] + 1), "{heard:?}");
    assert!(
        heard.len() as f64 >= (ticks - 10.0) * 0.9,
        "{} of {ticks}",
        heard.len()
    );

    // Pausing stops the world; resuming does not replay the pause.
    let server_tick = |client: &App| client.world().resource::<ListenServer>().handle().tick();
    handle.pause();
    thread::sleep(Duration::from_millis(100));
    let paused = server_tick(&client);
    thread::sleep(Duration::from_millis(400));
    assert_eq!(server_tick(&client), paused);
    handle.resume();
    thread::sleep(Duration::from_millis(150));
    assert!(server_tick(&client) - paused <= 5);

    client.shutdown();
    assert_eq!(handle.status(), ServerStatus::Stopped(0));
}

/// Column requests the background work serves (stand-in for chunk
/// generation and sending): each takes about 1 ms.
#[derive(Resource)]
struct Requests {
    queue: VecDeque<(i32, i32)>,
    served: u64,
}

fn serve_requests(
    mut requests: ResMut<Requests>,
    blocks: Query<&Voxels>,
    mut work: ResMut<BetweenTicksWork>,
) {
    if let Some((x, z)) = requests.queue.pop_front() {
        let _ = blocks.iter().any(|b| b.has_column(x, z));
        thread::sleep(Duration::from_millis(1));
        requests.served += 1;
        requests.queue.push_back((x, z));
        work.more();
    }
}

fn overloaded_server(policy: FixedRate) -> App {
    let mut app = server_app(settings());
    // One tick per iteration; a tick takes 70 ms of a 50 ms step.
    app.set_clock(Clock::new(20.0, 1))
        .insert_resource(ServerPacing::new(policy))
        .insert_resource(Requests {
            queue: (0..64).map(|i| (i % 8, i / 8)).collect(),
            served: 0,
        })
        .add_systems(FixedTick, || thread::sleep(Duration::from_millis(70)))
        .add_systems(BetweenTicks, serve_requests);
    app
}

fn served_per_tick(policy: FixedRate) -> (f64, u64) {
    let out = std::sync::Arc::new(std::sync::Mutex::new((0u64, 0u64, 0u64)));
    let slot = out.clone();
    let mut server = ListenServer::spawn(
        move || {
            let mut app = overloaded_server(policy);
            app.add_systems(Shutdown, move |world: &mut World| {
                let stats = *world.resource::<ServerLoopStats>();
                *slot.lock().unwrap() = (
                    world.resource::<Requests>().served,
                    stats.ticks,
                    stats.skips,
                );
            });
            app
        },
        ServerRun::default(),
    )
    .unwrap();
    while server.status() == ServerStatus::Starting {
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(1200));
    assert_eq!(server.stop(|_, _| {}), ServerStatus::Stopped(0));
    let (served, ticks, skips) = *out.lock().unwrap();
    assert!(ticks >= 5, "{ticks} ticks");
    (served as f64 / ticks as f64, skips)
}

#[test]
fn background_work_keeps_progressing_when_ticks_overrun() {
    // Default deadline (the next tick, already past): one pass per tick.
    let (starved, skips) = served_per_tick(FixedRate::default());
    assert!(starved <= 2.0, "{starved:.1} requests per tick");
    // The policy reset the overdue deadline instead of replaying ticks.
    assert!(skips >= 3, "{skips} skips");
    // A full step of background work after every tick.
    let (fed, _) = served_per_tick(FixedRate {
        min_background: Duration::from_millis(50),
    });
    assert!(fed >= 20.0, "{fed:.1} requests per tick");
}
