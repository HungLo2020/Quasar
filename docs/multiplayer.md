# Multiplayer

One player hosts the game and friends join over the network. The host's game
runs the rules and everyone else's follows it. You write one game: the same
scenes and systems work for playing alone, hosting and joining.

Try it with one of the examples. Start it twice, host in one window (Escape,
"Let friends join") and choose "Join" in the other:

```sh
cargo run -p cellar-key       # small, read this one first
cargo run -p voxel-blocks     # a block world to build in together
```

For lockstep, rollback, or a server without components, see
[Networking](networking.md).

## Setup

Turn on the feature `multiplayer` and add the plugin:

```rust
app.add_plugins(MultiplayerPlugin::default());
```

Open your scenes with [`Scenes`](whole-games.md#changing-scenes), so that players
who join load the same ones as the host. Then make four changes to a
single-player game.

**1. Mark what is shared.** Put `EachPlayer` on the player; everyone who joins
gets a copy of that entity and its children. Put `Shared` on everything that
moves or changes, such as creatures, doors and items. Static scenery needs
nothing, because every computer loads it from the scene.

```json
{ "id": "player", "components": { "EachPlayer": {}, "Steering": {}, "Character": {}, "Transform": {} } },
{ "id": "cat", "components": { "Shared": {}, "Character": {}, "Transform": {} } }
```

**2. Put the player's input into a component.** `add_player_input` sends it to the
host. To use it in a scene file as above, also [register
it](components.md#your-own-components) like any other component. Fill it only for the local player,
which is marked `Mine`:

```rust
use serde::{Deserialize, Serialize};

#[derive(Component, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Steering { x: f32, z: f32 }

fn steer(input: Res<Input>, mut mine: Query<&mut Steering, With<Mine>>) {
    let held = |key| f32::from(input.0.held(key));
    for mut steering in &mut mine {
        steering.x = held(Key::KeyD) - held(Key::KeyA);
        steering.z = held(Key::KeyS) - held(Key::KeyW);
    }
}
```

**3. Move players from that component.** Skip entities with `Replica`: they are
copies of something another computer controls. This way the host moves everyone,
and each player also moves themselves without waiting for the host.

<!-- sample: #[derive(Component)] struct Steering { x: f32, z: f32 } -->
```rust
fn walk(mut players: Query<(&Steering, &mut Character), Without<Replica>>) {
    for (steering, mut character) in &mut players {
        character.walk = 5.0 * Vec3::new(steering.x, 0.0, steering.z);
    }
}
```

**4. Run the rules only on the host.** Add `run_if(decides)` to systems that
decide something, such as opening doors, moving creatures or winning. When playing
alone, `decides` is always true.

<!-- sample:
use serde::{Deserialize, Serialize};
#[derive(Component, Clone, Default, Serialize, Deserialize)] struct Steering { x: f32, z: f32 }
fn steer() {} fn walk() {} fn open_doors() {} -->
```rust
app.register_component::<Steering>()
    .add_player_input::<Steering>()
    .add_systems(FixedTick, (steer, walk, open_doors.run_if(decides)).chain());
```

## Hosting and joining

Use the `Multiplayer` resource, for example from the buttons of your menu:

```rust
fn host(mut multiplayer: ResMut<Multiplayer>) {
    multiplayer.name = "Ann".into();
    if let Err(problem) = multiplayer.host_on_port(7600) {
        println!("{problem}");
    }
    println!("friends join at {:?}", multiplayer.address());
}

fn join(mut multiplayer: ResMut<Multiplayer>) {
    if multiplayer.join("192.168.1.5:7600").is_ok() {
        // Go to the loading screen.
    }
}
```

[`LoadingState`](whole-games.md) waits until the game has been received and
returns to the menu if joining fails. `problem()` then has a message you can
show. `leave()` ends the session.

When the host leaves, players get a `MultiplayerEnded` message. The host gets
`PlayerJoined` and `PlayerLeft`, and can remove someone with `kick`.

On the joining computer everything stays as it was when the session ends, so you can
show the last moment behind a message. To go back to the menu, close the scene. If
your shared entities come from code and not from `Scenes`, call `clear_last_game`:

<!-- sample: app.add_systems(FixedTick, back_to_the_menu); -->
```rust
fn back_to_the_menu(
    mut ended: MessageReader<MultiplayerEnded>,
    mut multiplayer: ResMut<Multiplayer>,
) {
    if ended.read().count() > 0 {
        multiplayer.clear_last_game();
    }
}
```

It removes what the host had put there, including the local player, and leaves your
own entities alone. Shared resources keep their last value; reset them yourself if
the menu needs that. To keep one of the host's entities, remove its `NetworkId` and
`Replica` first. When you join another game, the entities of the last one are removed
as soon as the new host lets you in. Hosting removes nothing, so call
`clear_last_game` before you host a new game.

By default up to 8 can play, including the host. Change
`MultiplayerSettings::most`.

## What is synchronized

- **Joining:** new players receive the open scenes, the current state of
  everything `Shared` and all changes to the ground before they start.
- **Movement:** your own player moves at once and is corrected in small steps if
  the host disagrees. Everything else is shown slightly in the past, so it moves
  smoothly even when packets are lost.
- **Components** of shared entities are sent when they change. Your own
  components must be [registered](components.md#your-own-components), as for scene files.
- **Block worlds, tile worlds and terrain** with `Shared` are generated on every
  computer from the same seed. Only changes are sent.
- **Scenes and levels:** when the host opens a scene, everyone goes there. Players
  can be in different [levels](whole-games.md#levels) of it, and each is sent what is
  in levels of that name.
- **Physics** bodies are simulated by the host.
- **Saves** are made by the host and include all players. Someone who returns
  under the same name gets their old player back; turn that off with
  `"remember": false` on `EachPlayer`. If a name is already taken, the newcomer
  gets a number: the second "Player" is "Player 2".
- **Pausing** stops time only when you play alone.

To share a resource, such as the score, call `app.share_resource::<Score>()`.

## Requests and notices

For anything that isn't continuous movement, such as buying an item or sending a
chat line, players send a request and the host answers with a notice. Both arrive
reliably and in order.

```rust
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Buy { item: u32 }
#[derive(Message, Serialize, Deserialize)]
struct Sold { item: u32 }

// On any computer:
fn shop(mut ask: Ask<Buy>) {
    ask.send(Buy { item: 3 });
}

// On the host, with run_if(decides):
fn sell(mut asked: MessageReader<Asked<Buy>>, mut tell: Tell<Sold>) {
    for Asked { by, what } in asked.read() {
        println!("{by:?} wants {}", what.item);
        // Check that they can pay, then answer everyone, or one player with tell.player.
        tell.everyone(Sold { item: what.item });
    }
}

app.add_request::<Buy>().add_notice::<Sold>();
```

Everyone, including the host, reads `Sold` with a `MessageReader<Sold>`.

Players who join later don't get old notices. If something lasts, like an open
door, store it in a component of a `Shared` entity.

Always check requests on the host. A modified game can send anything.

## Common tasks

| To | Do |
|---|---|
| Hide a first-person player's body from that player only | `"SeenByOthers": null` on the mesh |
| Keep a component from being sent | `"Shared": { "except": ["Loot"] }` |
| Send only what is near each player | `MultiplayerSettings::reach`, or `"reach": 40` on one entity |
| Send something at any distance | `"Shared": { "everywhere": true }`. Block worlds need it if you set a reach |
| Give a player control of a car | Set its `Owner` |
| Find the local player | `With<Mine>` |
| Find the local camera | `Without<Elsewhere>`. The host has a camera for every player, so a query for a single camera fails without it |
| Reject players with an older version of the game | Raise `MultiplayerPlugin::version` |

Corrections can push your player slightly into the ground or a wall. `Character`
and `Body` handle that. If you wrote your own collision, move the player out
before each step, as `walk` in
[voxel-blocks](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/world.rs)
does.

### Ships, lifts and moving platforms

A player who stands on a moving body keeps their place on it, also while they jump and
however slow the connection is. This needs a `Shared` body and works by itself with
`Character`. If you wrote your own movement, add `CharacterState` to the player and set `on`
to the body they stand on, on the host.

A player who steps off a fast ship lands a little further along on the host, because the
ship moved on before the host heard of the step. Their position is then corrected over about
half a second.

### Vehicles with less delay { #vehicles-without-delay }

The host simulates vehicles, so everyone else sees them slightly in the past. In the one
you steer yourself, that feels like slow controls. Give your copy of it `LeastDelay` while
you steer, and it is shown as soon as its news arrive:

<!-- sample:
let mut world = World::new(); let (ship, docked) = (Entity::PLACEHOLDER, Entity::PLACEHOLDER);
let mut commands = world.commands(); -->
```rust
commands.entity(ship).insert(LeastDelay);
// Joined with a Tie, so it has to be shown at the same moment.
commands.entity(docked).insert(LeastDelay);
```

Everything below it in the hierarchy comes along. Independently replicated connected
bodies, such as trailers, docked ships and other players on board, need the component too:
a physics tie does not automatically propagate the marker. Remove it when the player lets go. Both transitions
blend over at least ten client ticks; larger clock differences can take longer.

This reduces interpolation delay, not network latency or input round-trip time. It is
not client-side vehicle prediction. When packets are later than those observed over the
recent 60 client ticks, a replica can briefly stop while waiting for news. After a single
stall, such as a host that saves for a moment, it catches up 1.4 times as fast and is on
time again. Only when that happens again within 60 ticks is it shown later for a while.
For a small vehicle, you can set its `Owner` instead: then the player's computer moves it
at once, and the host corrects it.

Without the ECS, `HostClock` and `Following` in `quasar-replicate` do the same. If your
game moves the vehicle on by its own guess while news are missing, read the clock with
`HostClock::due`: it doesn't stop during a stall, so your guess and the news after it meet.

## Shots

Players see others slightly in the past. To test a shot against what the shooter
saw, record hitboxes each tick and look them up with `Multiplayer::seen_by`:

```rust
use quasar::replicate::{Hitbox, HitboxHistory};

#[derive(Component)]
struct Shoots { direction: Vec3 }
#[derive(Resource)]
struct Boxes(HitboxHistory<Entity>);

// On the host, with run_if(decides):
fn shoot(
    mut boxes: ResMut<Boxes>,
    multiplayer: Res<Multiplayer>,
    players: Query<(Entity, &Owner, &GlobalTransform, Option<&Shoots>)>,
) {
    for (shooter, owner, at, shoots) in &players {
        let Some(shoots) = shoots else { continue };
        let seen = multiplayer.seen_by(owner.0);
        let hit = boxes.0.raycast(seen, at.translation(), shoots.direction, 100.0, Some(shooter));
        if let Some(hit) = hit {
            println!("{shooter} hit {}", hit.key);
        }
    }
    let half = Vec3::new(0.4, 0.9, 0.4);
    let now = players.iter().map(|(e, _, at, _)| Hitbox::centered(e, at.translation(), half));
    boxes.0.record(multiplayer.tick(), now.collect());
}

app.insert_resource(Boxes(HitboxHistory::new(30))); // ticks
```

For the host's own player `seen_by` returns the current tick.

## Dedicated servers

Call `without_me` after hosting, and nobody plays on that computer. Such a game
can run [without a window](runtime.md). Voxel Blocks has command-line options for
it:

```sh
cargo run -p voxel-blocks -- --headless --host 7600 --ticks 100000
cargo run -p voxel-blocks -- --join 127.0.0.1:7600 --name Ann
```

## Using a connection you already have

A game with its own connection to each player, for example one with a login and
encryption, can send the multiplayer packets through it instead of opening a second
port. Implement `Transport` for it and pass that to `host_on` and `join_on`:

```rust
use quasar::net::{AnyAddr, Transport};
use quasar::systems::multiplayer::{AnyTransport, Multiplayer};

struct OurConnections { /* .. */ }

impl Transport for OurConnections {
    // Your own number for each connection.
    type Addr = usize;
    fn send(&mut self, to: &usize, packet: &[u8]) -> std::io::Result<()> {
        // Queue it on that connection.
        Ok(())
    }
    fn recv(&mut self) -> std::io::Result<Option<(usize, Vec<u8>)>> {
        // The next packet that arrived, and from whom.
        Ok(None)
    }
    fn is_reliable(&self) -> bool {
        true // everything arrives, once and in order
    }
}

fn host(mut multiplayer: ResMut<Multiplayer>) {
    multiplayer.host_on(AnyTransport::new(OurConnections {}));
}

fn connection_closed(mut multiplayer: ResMut<Multiplayer>) {
    if let Some(player) = multiplayer.player_at(AnyAddr::Number(7)) {
        multiplayer.kick(player);
    }
}
```

With `is_reliable`, Quasar never resends anything, even if your queue is slow.

Players choose their own names, so don't use a name to find out whose connection it is.
Compare the `address` in `PlayerJoined` and `PlayerLeft`, or ask `address_of` and
`player_at`. Players who drop out are noticed after 10 seconds; `kick` them when your
connection closes and they leave at once.

## Testing

Everything is fast on your own network. Simulate a slow connection with
`bad_line`:

```rust
use quasar::systems::multiplayer::BadLine;
use std::time::Duration;

app.add_plugins(MultiplayerPlugin {
    settings: MultiplayerSettings {
        bad_line: Some(BadLine {
            delay: Duration::from_millis(80),
            jitter: Duration::from_millis(20),
            lost: 0.05,
        }),
        ..Default::default()
    },
    ..Default::default()
});
```

For an automated test, run two games in one process: `host_on` and `join_on` take
the ends of a `MemoryNetwork`, which loses the same packets in every run. See the
[test of Cellar Key](https://github.com/HungLo2020/Quasar/blob/main/examples/cellar-key/tests/play.rs).

The [console](tools.md) has `multiplayer host 7600`, `multiplayer join <address>`,
`multiplayer leave` and `multiplayer kick <number>`. The remote control query
`multiplayer` returns the players, their latency and the traffic.

## Friends lists

Quasar can invite and join friends through a game store, but no store is supported
yet. `FriendsPlugin` and the `Friends` resource are ready for one: implement
the `Platform` trait to connect it. `PretendStore` is an in-memory store for
building the menus:

```rust
use quasar::systems::multiplayer::friends::{Friends, FriendsPlugin, PretendStore, WantsToJoin};

app.add_plugins(FriendsPlugin::new(PretendStore::new().player("Ada")));

fn host_for_friends(mut friends: ResMut<Friends>, mut multiplayer: ResMut<Multiplayer>) {
    friends.host(&mut multiplayer);
    for friend in friends.list().iter().filter(|f| f.online) {
        friends.invite(Some(friend.id));
    }
}

// Sent when the player accepts an invitation outside the game.
fn invited(mut wishes: MessageReader<WantsToJoin>, mut friends: ResMut<Friends>) {
    for wish in wishes.read() {
        friends.join(wish.game);
    }
}
```

## Limits

- To play over the internet, the host must forward the UDP port in their router.
  There is no relay server or list of public games.
- Traffic is not encrypted, and anyone who can reach the address can join.
- A shared `TileWorld`, `Terrain` or `Foliage` can't have a `saves` folder of its
  own. Its changes are kept in the game's saves.

To write messages in a format of your own, see
[Replacing engine parts](exact-games.md).
