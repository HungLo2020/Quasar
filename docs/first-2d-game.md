# Your first 2D game

A platform game with your own levels, art, an enemy and a title screen, made in
the [editor](editor.md) and then built into a program you can give to someone.
It takes about an hour. You write around 40 lines of code.

The editor saves plain text files and a normal Cargo project. Each step says
which files it changed, so you can also do it in a text editor.

![The finished game in the editor](assets/first-2d-game-editor.png)

## 1. Start a project

[Install the editor](editor.md#starting-a-project-the-launcher-and-new), run
`quasar-editor`, choose a 2D game, give it a name and press **Create and open**. Or:

```sh
quasar-editor new ~/games/lantern-run --name "Lantern Run" --kind 2d
quasar-editor open ~/games/lantern-run
```

The first build takes a few minutes. After it you have a small game that works:
a player, a level, coins, and a door into a cave.

Press **F5** to play. A and D walk, Space jumps, W climbs a ladder. **F8**
stops, and everything is as it was before.

## 2. Change the level

Click the ground in the scene, then **Edit tiles** in the inspector. The
**Tiles** panel opens with the brush in your hand.

- Click a tile in the panel, then drag in the scene to paint with it.
- Hold Shift to erase, and Ctrl to fill a rectangle.
- The map grows as far as you paint.

Press F5 to try it. What you stand on is up to the tile: choose **Solid**,
**Platform** or **Ladder** above the tiles, and click the ones that are.

*Changed: `assets/maps/main.tilemap.json`, which has a line for each row of tiles.*
More: [Tile maps](editor.md#tile-maps).

## 3. Use your own art

Copy your pictures into the project's `assets` folder. They show up in
**Assets** at once. This project draws 16 pixels as one tile. Change
`pixels_per_unit` in `quasar.toml` if your art has another size.

- **A picture that doesn't move**: drag it from Assets into the scene.
- **One that moves**: right-click it and choose **Cut into frames…**. Say how
  large a frame is, make a clip, click its frames, and give it a speed. With a
  node selected, **Show on** puts it there.
- **Tiles**: right-click in Assets, choose **New tile map…** and give it the picture.

The player shows the clips `idle`, `run`, `jump` and `climb` of its sheet
(`game/src/systems/walk.rs` picks them), so give yours the same names.

*Changed: a `.sprites.json` beside each picture.*
More: [Sprite sheets](editor.md#sprite-sheets).

## 4. Add an enemy

First the values it has. Choose **Code > New component…**, name it `Beetle`, and
give it the fields `speed: f32 = 2` and `reach: f32 = 3`. The editor writes
`game/src/components/beetle.rs`, builds, and comes back knowing the component.

Then what it does. Choose **Code > New system…**, name it `crawl`, and
replace what is in `game/src/systems/crawl.rs`:

```rust
//! The `crawl` system.
use crate::components::*;
use quasar::math::Vec3;
use quasar::prelude::*;

/// Where something was at first, and which way it goes.
#[derive(Component)]
pub struct Start(Vec3, f32);

/// Moves beetles to and fro. Who touches one starts over.
pub fn crawl(
    clock: Res<Clock>,
    new: Query<(Entity, &Transform), (Or<(With<Beetle>, With<Player>)>, Without<Start>)>,
    mut beetles: Query<
        (&Beetle, &mut Transform, &mut Start, &mut Sprite, &Touching),
        Without<Player>,
    >,
    mut players: Query<(&mut Transform, &Start), With<Player>>,
    mut commands: Commands,
) {
    for (entity, place) in &new {
        commands.entity(entity).insert(Start(place.translation, 1.0));
    }
    let dt = clock.step_duration().as_secs_f32();
    for (beetle, mut place, mut start, mut sprite, touching) in &mut beetles {
        place.translation.x += beetle.speed * start.1 * dt;
        if (place.translation.x - start.0.x).abs() > beetle.reach {
            place.translation.x = start.0.x + beetle.reach * start.1;
            start.1 = -start.1;
        }
        sprite.flip_x = start.1 < 0.0;
        for other in touching.iter() {
            if let Ok((mut player, start)) = players.get_mut(*other) {
                player.translation = start.0;
            }
        }
    }
}

/// Adds [`crawl()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(FixedTick, crawl);
}
```

Now put one in the level:

1. Drag its picture, or the sheet you cut from it, into the scene onto the ground.
2. In the inspector, choose **Add component** and add `Beetle`.
3. Add a `Collider`, and turn on its `trigger`. It then notices what touches it
   without being in the way.

Press F5. The editor sees that the code changed and builds it first. Change
`speed` in the inspector until it feels right. For more beetles, select it and
press Ctrl+D, or right-click it and choose **Save as prefab** to change
[all of them at once](editor.md#prefabs).

*Changed: `game/src/`, and the beetle in `scenes/main.scene.json`.*

## 5. Light and sound

Open `scenes/cave.scene.json` from Assets or with Ctrl+O. It is dark because of
its `Lighting2d`, and a `Light2d` goes with the player. **Add > 2D light** puts a torch
where you want one, and **Add > Particles** gives it a flame.

Double-click a sound in Assets to hear it. To play one from code, as the coins do:

```rust
commands.spawn(Sound::once("sounds/coin.wav"));
```

More: [Particle effects](editor.md#particle-effects),
[Sounds](editor.md#sounds).

## 6. A title screen

1. **File > New scene**, and save it as `title` with Ctrl+S.
2. **Add > 2D camera**. Drag a picture in for the background.
3. **Add > Label**, and type the name of your game in its `text`. Set its
   `size` and its place on the screen.
4. **Add > Menu**, and with it selected **Add > Button**, twice. A menu can be used with the
   mouse, the arrow keys and a gamepad (which needs a
   [feature](controller-input.md#in-a-game-made-of-components)).
5. Give the first button the text `Play` and the action `open:main`. Give the
   other the text `Quit` and the action `quit`.

`game/src/systems/menu.rs` does what the actions say: `open:` and the name of a
scene opens it, and `quit` ends the game. Add your own there.

**File > Start the game with this scene** makes it the first thing a player
sees (`main_scene` in `quasar.toml`).

![The title screen](assets/first-2d-game-title.png)

More: [Menus, scenes, levels and saves](whole-games.md) has pausing, loading
screens and saved games.

## 7. More levels

Open the level you have, and use **File > Save as…** to make another from it.
Give the new one its own map: right-click in Assets, **New tile map…**, and
choose it in the inspector. The map's solid tiles stay solid.

A door goes to the scene that its `to` says.

The camera follows the player with a `FollowCamera`. It stays inside the map,
and `open_sky` lets it look above it. **Add > 2D follow camera** makes one for
[any scene](components.md#a-camera-for-2d).

## 8. Build it

**File > Build finished game**, or `cargo editor build`. The folder `dist` has the
program with its scenes and assets. It runs from anywhere, and there is no
editor in it.

![The finished game](assets/first-2d-game-level.png)

## Without the editor

All of this is files: `cargo run` plays the game, `cargo test` plays it with
its keys and no window, and a scene is readable JSON. A script or an AI can do every
step with [the editor's actions](editor.md#one-command-list-three-front-ends),
such as `tilemap.fill`, `sprites.clip.add` and `node.create`.

## See also

- [Game components](components.md): everything you can add to a node.
- [Tile worlds](tile-worlds.md): edges that fit, big worlds, water and digging.
- [Examples](examples.md): `delve` and `gearworks` are larger 2D games.
