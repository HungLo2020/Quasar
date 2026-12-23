# Your first 2D game

In this tutorial you make a platform game with your own level, art, an enemy and
a title screen, and build it into a program you can give to someone. You work in
the [editor](editor.md) and write about 40 lines of code. It takes about an
hour.

The editor saves text files in a normal Cargo project. Each step names the files
it changed, so you can also do the same in a text editor.

The pictures on this page show a version with art of its own; yours starts with
the art of the project template.

![A platform game with its own art, open in the editor](assets/first-2d-game-editor.png)

## 1. Start a project

[Install the editor](getting-started.md#install), run `quasar-editor`, choose
**2D game**, enter a name and press **Create and open**. Or use the command
line:

```sh
quasar-editor new ~/games/lantern-run --name "Lantern Run" --kind 2d
quasar-editor open ~/games/lantern-run
```

The first build takes a few minutes. The new project is already a small game,
with a player, a level, coins and a door into a cave.

Press **F5** to play. A and D walk, Space jumps, and W climbs a ladder. **F8**
stops the game and puts the scene back as it was.

## 2. Change the level

Click the ground in the scene, then **Edit tiles** in the inspector. The
**Tiles** panel opens.

- Click a tile in the panel, then drag in the scene to paint with it.
- Hold Shift to erase, or Ctrl to fill a rectangle.
- The map grows when you paint outside it.

To set which tiles the player can stand on, choose **Solid**, **Platform** or
**Ladder** above the tiles and click the ones it applies to. Press F5 to try the
level.

Changed: `assets/maps/main.tilemap.json`, with one line per row of tiles. More
about [tile maps](editor.md#tile-maps).

## 3. Use your own art

Copy your images into the project's `assets` folder. They appear in the
**Assets** panel right away. The template draws 16 pixels as one unit, the width
of a tile. If your art uses another size, change `pixels_per_unit` in
`quasar.toml`.

- For a still image, drag it from Assets into the scene.
- For an animated one, right-click it and choose **Cut into frames…**. Enter the
  size of a frame, create a clip, click its frames and set the speed. With a
  node selected, **Show on** assigns the sheet to it.
- For tiles, right-click in Assets, choose **New tile map…** and select the
  image.

The player plays the clips `idle`, `run`, `jump` and `climb`, chosen in
`game/src/systems/walk.rs`. Give the clips of your own character the same names.

Changed: a `.sprites.json` file next to each image you cut. More about [sprite
sheets](editor.md#sprite-sheets).

## 4. Add an enemy

Start with a component for its settings. Choose **Code > New component…**, name
it `Beetle`, and add the fields `speed: f32 = 2` and `reach: f32 = 3`. The
editor writes `game/src/components/beetle.rs` and rebuilds the game.

Then add its behavior. Choose **Code > New system…**, name it `crawl`, and
replace the contents of `game/src/systems/crawl.rs` with:

<!-- sample: skip, uses the components of the tutorial's project -->
```rust
//! The `crawl` system.
use crate::components::*;
use quasar::math::Vec3;
use quasar::prelude::*;

/// Where a beetle or the player started.
#[derive(Component)]
pub struct Start(Vec3);

/// The direction a beetle walks in: 1 is right, -1 is left.
#[derive(Component)]
pub struct Heading(f32);

/// Moves beetles back and forth. Touching one sends the player to the start.
pub fn crawl(
    clock: Res<Clock>,
    new: Query<(Entity, &Transform), (Or<(With<Beetle>, With<Player>)>, Without<Start>)>,
    mut beetles: Query<
        (&Beetle, &Start, &mut Heading, &mut Transform, &mut Sprite, &Touching),
        Without<Player>,
    >,
    mut players: Query<(&mut Transform, &mut Motion, &Start), With<Player>>,
    mut commands: Commands,
) {
    for (entity, transform) in &new {
        commands.entity(entity).insert((Start(transform.translation), Heading(1.0)));
    }
    let dt = clock.step_duration().as_secs_f32();
    for (beetle, start, mut heading, mut transform, mut sprite, touching) in &mut beetles {
        transform.translation.x += beetle.speed * heading.0 * dt;
        if (transform.translation.x - start.0.x).abs() > beetle.reach {
            transform.translation.x = start.0.x + beetle.reach * heading.0;
            heading.0 = -heading.0;
        }
        sprite.flip_x = heading.0 < 0.0;
        for entity in touching.iter() {
            if let Ok((mut player, mut motion, start)) = players.get_mut(*entity) {
                player.translation = start.0;
                motion.jump(); // appear there, instead of sliding
            }
        }
    }
}

/// Adds [`crawl()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(FixedTick, crawl);
}
```

Put a beetle in the level:

1. Drag its image or sprite sheet into the scene, onto the ground. If you have
   no art yet, use `sprites/hero.sprites.json`.
2. In the inspector, choose **Add component** and add `Beetle`.
3. Add a `Collider` and turn on `trigger`, so that it detects the player without
   blocking them.

The beetle ignores walls and gaps, so place it where the ground is flat for
`reach` units to both sides.

Press F5; the editor rebuilds the game first because the code has changed.
Adjust `speed` in the inspector until it feels right. Ctrl+D duplicates the
beetle. To change all copies at once later, right-click it and choose **Save as
prefab** ([Prefabs](editor.md#prefabs)).

Changed: files in `game/src/`, and `scenes/main.scene.json`.

## 5. Light and sound

Open `scenes/cave.scene.json` from Assets or with Ctrl+O. The cave is dark
because the scene has a `Lighting2d` component, and the player carries a
`Light2d`. Add torches with **Add > 2D light** and flames with **Add >
Particles**.

Double-click a sound in Assets to hear it. The coins play theirs from code:

```rust
commands.spawn(Sound::once("sounds/coin.wav"));
```

More about [2D light](tile-worlds.md#light-and-darkness),
[particles](particles.md) and [audio](audio.md).

## 6. A title screen

1. Choose **File > New scene** and save it as `title` with Ctrl+S.
2. Choose **Add > 2D camera**, and drag in an image for the background.
3. Choose **Add > Label** and enter the name of your game as its `text`. Set its
   `size` and position.
4. Choose **Add > Menu**. With the menu selected, choose **Add > Button** twice.
   A menu works with the mouse and the arrow keys, and with a gamepad if you
   turn on the [`gamepads` feature](input.md#gamepads).
5. Set the first button's text to `Play` and its action to `open:main`. Set the
   second one's to `Quit` and `quit`.

The code for these actions is in `game/src/systems/menu.rs`: `open:` followed by
the name of a scene opens it, and `quit` ends the game. Add your own actions
there.

**File > Start the game with this scene** makes the title screen the first scene
(`main_scene` in `quasar.toml`).

![The title screen](assets/first-2d-game-title.png)

[Scenes, levels and saves](whole-games.md) explains pause menus, loading screens
and saved games.

## 7. More levels

Open the first level and choose **File > Save as…** to start another one from
it. Give the new level its own map: right-click in Assets, choose **New tile
map…**, and select the map in the inspector.

To connect the levels, set the `to` field of a `Door` to the name of the scene
it leads to.

The camera follows the player through its `FollowCamera` component and stays
inside the map. For a scene without one, use **Add > 2D follow camera**
([Following the player](rendering-2d.md#following-the-player)).

## 8. Build it

Choose **File > Build finished game**, or run `cargo editor build`. The `dist`
folder then contains the program, its scenes and its assets, without the editor.
You can move the folder anywhere.

![A finished level with a beetle, spikes and torches](assets/first-2d-game-level.png)

## Next steps

- `cargo test` plays the template's game without a window. Extend
  `game/tests/play.rs` to test your own levels.
- [Game components](components.md) lists everything you can add to a node.
- [Tile worlds](tile-worlds.md) covers automatic edges, water, digging and large
  worlds.
- The [examples](examples.md) `delve` and `island-chase` are larger 2D games.
- [Scripting the editor](editor-automation.md) does all of these steps from a
  script.
