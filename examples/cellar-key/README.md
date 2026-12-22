# Cellar Key

A tiny game that is whole: a menu, a loading bar, a pause, two scenes, a cellar
that is a place of its own, and saved games. Find the key in the cellar, and get
out through the garden. Read it to see how the parts of a game on Quasar go together.

```sh
cargo run -p cellar-key
cargo run -p cellar-key -- --saves /tmp/cellar-key    # another folder for its saves
```

W, A, S, D or the arrows walk, and Escape pauses. Everything else is a button.

| File | What is in it |
|---|---|
| [scenes/menu](scenes/menu.scene.json), [loading](scenes/loading.scene.json), [hud](scenes/hud.scene.json), [paused](scenes/paused.scene.json), [won](scenes/won.scene.json) | one screen each, shown while the game is in the state of that name |
| [scenes/house](scenes/house.scene.json) | the house, and below the node `cellar` with its `Level` all that is down there |
| [scenes/garden](scenes/garden.scene.json) | where the door leads |
| [src/lib.rs](src/lib.rs) | the rules: walking, picking up, doorways, and what the buttons do |

To look for in the code:

* **States.** `Screen` has the five screens. `Paused` and `Won` lie on top of
  `Playing`. No system asks whether the game is paused.
* **Levels.** The cat walks down to the cellar and up again while you are
  elsewhere, and a wall in the house doesn't stop anyone in the cellar.
* **Scenes.** The player has a `Keep`, and goes on to the garden with the key in
  the pocket.
* **Saves.** The player, the key and the cat are `Persistent`. That is all it
  takes: load, and the cat is where it was.

```sh
cargo test -p cellar-key     # plays it from the menu to the end, saves and loads
```

Guide: [Menus, scenes, levels and saves](../../docs/whole-games.md). All examples:
[docs/examples.md](../../docs/examples.md).
