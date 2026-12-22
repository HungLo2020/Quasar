# Content in files

A game with fifty kinds of objects and a hundred blocks shouldn't have them in its code.
Put them into small text files instead: you, a script or an AI agent can change
them, and players can add their own without touching yours.

It needs the feature `content` of the `quasar` crate.
[Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks/assets/content/base)
has all its blocks, pictures and animals in files like these.

## A pack

A pack is a folder. The lowest one is your game itself:

```text
assets/content/base/
  pack.toml                    name = "base"
  data/blocks.toml             a list of blocks
  data/kinds/door.json         a kind of object, one file for each
  data/items.toml              any list of your own
  tags/kinds/indoor.toml       values = ["door", "lamp"]
```

```rust
app.add_plugins(ContentPlugin::new().with_folder("content/base").watched());
```

A list is either one file (`data/blocks.toml`) or a folder with a file for
each entry (`data/blocks/stone.toml`), in TOML or JSON. Both can be there at once.

## Objects

A record in `kinds` describes one kind of object: a door, a chest, a turret, an animal. It
is like a prefab in Unity or a saved scene in Godot, and names components, just like a scene does:

```json
{
  "components": {
    "Mesh": {"color": [0.5, 0.35, 0.2, 1]},
    "OpensWhenNear": {"distance": 2}
  },
  "children": {
    "handle": {"components": {"Mesh": {}, "Transform": {"translation": [0.4, 0, 0.1]}}}
  }
}
```

Give an entity the component `Kind` and it gets all of that. What it already has
stays:

```rust
commands.spawn((Kind::new("door"), Transform::from_xyz(3.0, 0.0, 2.0)));
```

In a scene file it is `"Kind": "door"`. What objects *do* is in your
systems, or in small [behaviours](behaviours.md).

**A heavy door is a door that opens late.** With `like` a record starts from another one and says only
what is different. `without` takes something away:

```json
{"like": "door", "components": {"OpensWhenNear": {"distance": 0.5}}, "without": ["children.handle"]}
```

## Blocks

A `VoxelWorld` that names no block file uses the list `blocks`. Its entries are those of
a [block file](block-worlds.md#a-first-world), with `id` for the name. `./` before a picture means: in this pack.

```toml
[[blocks]]
id = "lamp"
texture = "./blocks/lamp.png"
light = 14
own = { hums = true }
```

`own` is for whatever only your game knows about a block.

## Lists of your own

```rust
#[derive(Deserialize)]
struct Item { id: String, price: u32 }
impl ContentRecord for Item {
    fn id(&self) -> &str { &self.id }
}

ContentPlugin::new().with_folder("content/base").with_table::<Item>("items");

fn shop(content: Res<Content>) {
    let price = content.get::<Item>("items", "rope").map(|i| i.price);
    let cheap = content.tag("items", "cheap"); // the ids in tags/items/cheap.toml
}
```

With a `validate` in there, a record that names one that doesn't exist is
reported when the game starts ([Content tables](configuration.md)).

## Packs on top

```rust
ContentPlugin::new()
    .with_folder("content/base")
    .with_folders_in("packs"); // every folder in it, by name
```

Folders are in the game's own files. For a pack elsewhere on the disk, add it to them first:
`files.add_folder("packs/mine", Arc::new(FileSource::new(path)?))`, then `with_folder("packs/mine")`
([asset management](asset-management.md)).

A pack on top has the same shape. It

* **adds** with an id that is new;
* **changes** with an id that is there. `{"like": "door", …}` in its `door.json` means the
  door of the pack below, so it says only what is different;
* **removes** with `remove = ["door"]` in a list;
* **adds to tags** with a tag file of the same name, or replaces it with `replace = true`.

If there is a mistake in a pack, the game says which file it is in and goes on as
before.

## While the game runs

With `watched()` the files are read again when they change. Blocks, and the objects
that are there, change with them. `reload(world)` does it at once.
A game that makes something of its own from the lists does it in an observer:

```rust
app.add_observer(|_: On<ContentLoaded>, content: Res<Content>| { /* … */ });
```

## Saved games

Saves have the names of blocks and kinds, never numbers. You can add,
reorder and change content, and old saves still load. A saved door has only what
is different from the file, so it gets what doors have today.

## In the editor

The panel **Content** has all lists, with every pack on top of each other. A click
shows an entry and the files it comes from; **Place** puts an object
into the scene, and **Open file** its file into the code panel. The inspector has a
dropdown with all kinds. A file that changes on the disk changes the lists and the view at once.

Scripts and AI agents have the same as actions: `content.list`, `content.get` and
`content.place` ([editor](editor.md)). In a running game the
[remote](tools.md) query `content` tells what was loaded, and `content.reload` loads it
again.

The loader below all this, without entities, is in [Content registries, data packs and
resource packs](content-packs.md).
