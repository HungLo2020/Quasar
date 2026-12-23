# Playing together

One player's computer runs the game, and friends join it. You write the game
once: the same scenes and the same systems play alone, host, and join.

```sh
cargo run -p cellar-key       # the small sample. Start it twice: Escape, "Let friends join", then "Join"
cargo run -p voxel-blocks     # a block world that friends can build in
```

It needs the feature `multiplayer` of the `quasar` crate.
`use quasar::prelude::*` has everything named here.

## Four steps

**1. Add the plugin.**

```rust
app.add_plugins(MultiplayerPlugin::default());
```

**2. Mark what everyone sees**, in the scene file or in code. `EachPlayer` goes
on the player: everyone who joins gets one like it. `Shared` goes on what
changes: creatures, doors, things to pick up.

```json
{"id": "player", "components": {"EachPlayer": {}, "Steering": {}, "Character": {}, "Transform": {}}},
{"id": "cat", "components": {"Shared": {}, "Character": {}, "Transform": {}}}
```

Walls and lamps that never change need nothing. Every computer has them from
the scene.

**3. Split "what do I want" from "what happens".** What a player wants to do is
a component:

```rust
#[derive(Component, Clone, Default, Serialize, Deserialize)]
struct Steering { x: f32, z: f32 }

app.add_player_input::<Steering>()
    .add_systems(FixedTick, (steer, walk, open_doors.run_if(decides)).chain());

// Every computer, for its own player.
fn steer(input: Res<Input>, mut mine: Query<&mut Steering, With<Mine>>) { /* the keys */ }

// The host for everyone, and you for yourself, so that you don't wait.
fn walk(mut players: Query<(&Steering, &mut Character), Without<Replica>>) { /* as always */ }
```

**4. Give the rules `run_if(decides)`.** Who gets the key, what a creature does,
when the game is won: that happens at the host. For who plays alone `decides`
is always true.

Then a button hosts, and another one joins:

```rust
multiplayer.host_on_port(7600)?;          // multiplayer.address() is what friends type
multiplayer.join("192.168.1.5:7600")?;    // and go to your loading screen
```

`Multiplayer` is a resource. [`LoadingState`](whole-games.md#going-from-scene-to-scene)
waits until you are in the game, and goes back to the menu if that fails;
`multiplayer.problem()` says why, in words you can show. When the host leaves,
everyone gets a `MultiplayerEnded` message. `multiplayer.leave()` ends it from
your side.

## What the engine does

* **New players** get the scenes that are open, everything `Shared` as it is
  now, and all ground that was changed. Nobody plays before it is all
  there.
* **Your own player** moves at once. If the host saw it otherwise, it is put
  right in small steps. Others and creatures are drawn a moment late, and
  smoothly, even if some news is lost.
* **Components** of what is shared go along when they change. They have to be
  [registered](scenes.md), as for scene files.
* **Block and tile worlds and landscapes** with a `Shared` are made by every
  computer from the same seed and files. Only what someone changed is sent: what
  was built, dug and painted, and which plants were felled and planted.
* **Scenes:** when the host opens the next one, all go there. Each player can be
  in a different [level](whole-games.md#several-places-at-once), and is sent what
  is in levels of that name.
* **Physics:** the host moves bodies, the others see it.
* **Saves:** the host saves the game, with everyone in it. Who comes back under
  the same name has what they had, where they were. `"remember": false` on
  `EachPlayer` turns that off. Two who play never have the same name: the second
  "Player" becomes "Player 2". A name proves nothing, though: whoever joins with
  the name of somebody who left gets their things.
* **The pause menu** stops time only for who plays alone.

## Asking and telling

For what is no movement, such as buying something or a line of chat, ask the host:

```rust
app.add_request::<Buy>().add_notice::<Sold>();

fn shop(mut ask: Ask<Buy>) { ask.send(Buy { item: 3 }); }

// With run_if(decides).
fn sell(mut asked: MessageReader<Asked<Buy>>, mut tell: Tell<Sold>) {
    for Asked { by, what } in asked.read() {
        // Look whether they can pay. Then tell everyone, or only one: tell.player(*by, ..)
        tell.everyone(Sold { item: what.item });
    }
}
```

Both always arrive, in order, also while the host opens another scene. Something that lasts, like a door that is open, is
better a component of a `Shared` entity, because who joins later gets that too.
A resource such as the score or the time of day goes to everyone with
`app.share_resource::<Score>()`.

Never believe what a player sends. It may come from a changed game. Check it at
the host, as `sell` does. A number in it can also be none: `Steering { x: NaN }` would put
the player nowhere, so look with `is_finite()` before you calculate with it.

## Things to know

| You want | Do |
|---|---|
| A body that only others see, because you look out of its eyes | `SeenByOthers` on the mesh |
| To keep something secret, or at home | `"Shared": {"except": ["Loot"]}` |
| Only what is near to be sent | `MultiplayerSettings::reach`, or `"reach": 40` on one thing |
| Something for all, however far away | `"Shared": {"everywhere": true}`. Block worlds need it if you set a reach |
| To know whose something is | `Owner`. Set it to hand over a car |
| Your own camera or player in a system | `With<Mine>`, or `Without<Elsewhere>` for a camera below the player |
| Someone to leave | `multiplayer.kick(player)` |
| Who comes and goes | `PlayerJoined` and `PlayerLeft`, at the host |

`cameras.single()` finds more than one when friends are there, at the host. Ask
for `Without<Elsewhere>`.

Being put right can push your player a little into the ground. `Character` and
`Body` get out by themselves. If your game has collisions of its own, lift the
player out before moving it; `walk` in
[voxel-blocks](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/world.rs)
does it in a few lines.

## A server without a player

```rust
multiplayer.host_on_port(7600)?;
multiplayer.without_me();
```

Nobody plays at that computer then, so one more can join, and it needs no window:

```sh
voxel-blocks --headless --host 7600 --ticks 100000
voxel-blocks --join 127.0.0.1:7600 --name Ann
voxel-blocks --headless --join 127.0.0.1:7600 --name Robot --autoplay --ticks 600
```

## Joining by name instead of address

Players expect to click a friend, not to type an address. Stores where they have an
account can do that, and `FriendsPlugin` connects the game to one:

```rust
app.add_plugins(FriendsPlugin::new(store));

// In the menu.
friends.host(&mut multiplayer);     // friends can join from now on
friends.invite(Some(friend.id));    // `None` opens the store's own window
for friend in friends.list() { /* friend.name, friend.online, friend.game */ }
friends.join(friend.game.unwrap());
```

Somebody who accepts an invitation outside of your game sends a `WantsToJoin`. Ask
whether to leave the game that is on, and then call `friends.join(wish.game)`.
`friends.problem()` says what didn't work.

A store is a `Platform`, a trait with nine small functions. **None is built in yet**;
Steam is planned ([#247](https://github.com/HungLo2020/Quasar/issues/247)). Until then
`PretendStore` lets you build and test the menus: everyone who is signed in to it is
friends with everyone else, inside one program.

```rust
let store = PretendStore::new();
app.add_plugins(FriendsPlugin::new(store.player("Ada")));
```

All of it is in `quasar::systems::multiplayer::friends`.

## Trying a bad line

At home everything is fast. Try it as if your friend lived far away:

```rust
MultiplayerSettings {
    bad_line: Some(BadLine {
        delay: Duration::from_millis(80),
        jitter: Duration::from_millis(20),
        lost: 0.05,
    }),
    ..Default::default()
}
```

In a test, `host_on` and `join_on` take the ends of a `MemoryNetwork`. Two whole
games then run in one test, with the same losses every time. See
[`tests/play.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/cellar-key/tests/play.rs)
of Cellar Key.

A script or AI agent can host, join and look on: the console has
`multiplayer host 7600`, `multiplayer join <address>`, `multiplayer leave` and
`multiplayer kick <number>`, and [remote control](tools.md) the query
`multiplayer`, with who plays, the delay and the traffic.

## Shots

Everyone sees the others a little in the past: that long a word from the host takes. A shot
that hits on the player's screen would miss at the host, where the target has moved on. So the
host checks it where the target *was*: `Multiplayer::seen_by(player)` is the tick that the player
saw when giving the input that is used now, `Multiplayer::tick()` the one that runs, and
`HitboxHistory` (`quasar::replicate`) keeps where everyone was.

```rust
fn shoot(mut boxes: ResMut<Boxes>, multiplayer: Res<Multiplayer>, players: Query<...>) {
    for (me, owner, from, towards) in /* who shoots in this tick */ {
        let seen = multiplayer.seen_by(owner.0);
        if let Some(hit) = boxes.0.raycast(seen, from, towards, 100.0, Some(me)) { /* ... */ }
    }
    boxes.0.record(multiplayer.tick(), /* a Hitbox for every player */);
}
```

It runs at the host only (`run_if(decides)`). For the host's own player, and in a game played
alone, `seen_by` is simply now. The whole system is in the documentation of `seen_by`.

## What it costs

Measured with 4 friends, 4,000 shared things and 1,000 of them always moving: about
3 ms of each tick at the host, 2 ms at a friend, and 390 kB a second to
each. With a `reach` it is only what is near them. (`a_crowd` in
`crates/quasar-systems/tests/multiplayer.rs`.)

## What it doesn't do

* Friends outside your home network need the host's port opened in the router.
  There is no meeting place on the internet and no list of games, unless
  you connect [a store](#joining-by-name-instead-of-address).
* What is sent is not encrypted, and anyone who knows the address can join.
* A shared `TileWorld` can't have a `folder` of its own, nor a shared `Terrain` or
  `Foliage` a `saves`; their changes belong in the game's saves.
* All need the same version of the game. Change `MultiplayerPlugin::version`
  when an older one would not understand; it is turned away then.

Messages can be written [in a format of your own](exact-games.md#a-network-format).

For fighting games and others where every frame has to be the same everywhere, and
for protocols of your own, see [Networking](networking.md).
