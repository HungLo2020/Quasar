# Content files

With the `content` feature, a game reads its objects, blocks, items and other
definitions from small TOML or JSON files instead of code. Designers and scripts
can change them without recompiling, the running game picks up the changes, and
players can add packs of their own.

[Voxel
Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks/assets/content/base)
defines all its blocks and animals this way.

## Setup

Content comes in packs. A pack is a folder, and the first one is the game
itself:

```text
assets/content/base/
  pack.toml                 name = "base"
  data/blocks.toml          a table of blocks
  data/kinds/door.json      one kind of object
  data/items.toml           a table of your own
  tags/kinds/indoor.toml    values = ["door", "lamp"]
```

```rust
app.add_plugins(ContentPlugin::new().with_folder("content/base").watched());
```

A table is either one file (`data/items.toml`) or a folder with a file per
record (`data/items/rope.toml`), or both. The tables `kinds` and `blocks` have a
meaning in the engine; you can add any others. `watched()` reloads files when
they change.

## Object kinds

A record in `kinds` is a template for an entity. It lists components as a scene
file does, and can have children:

```json
{
  "components": {
    "Mesh": { "color": [0.5, 0.35, 0.2, 1] },
    "OpensWhenNear": { "distance": 2 }
  },
  "children": {
    "handle": {
      "components": {
        "Mesh": { "shape": "sphere" },
        "Transform": { "translation": [0.4, 0, 0.1] }
      }
    }
  }
}
```

An entity with the `Kind` component gets everything in the record. Components
that it already has are kept, so they work as overrides:

```rust
commands.spawn((Kind::new("door"), Transform::from_xyz(3.0, 0.0, 2.0)));
```

In a scene file, write `"Kind": "door"`. `OpensWhenNear` in this example is a
component of the game, which can be a [behaviour](behaviours.md).

### Variants

`like` copies another record of the same table and changes only what you list.
`without` removes fields:

```json
{
  "like": "door",
  "components": { "OpensWhenNear": { "distance": 0.5 } },
  "without": ["children.handle"]
}
```

Objects are merged field by field. Lists and other values are replaced.

## Blocks

A `VoxelWorld` that doesn't name a block file uses the table `blocks`. The
records have the same fields as in a [block file](block-worlds.md), with `id` as
the name. A path that starts with `./` is relative to the pack:

```toml
[[blocks]]
id = "lamp"
texture = "./blocks/lamp.png"
light = 14
own = { hums = true }
```

`own` holds data that only your game reads.

## Your own tables

Implement `ContentRecord` for the record type and register the table. The type
must implement `Deserialize`:

```rust
use quasar::config::content::{ContentRecord, Validator};

#[derive(serde::Deserialize)]
struct Item {
    id: String,
    price: u32,
    crafted_from: Option<String>,
}

impl ContentRecord for Item {
    fn id(&self) -> &str {
        &self.id
    }

    fn validate(&self, check: &mut Validator) {
        check
            .range("price", self.price, 1, 10_000)
            .optional_reference("crafted_from", "items", self.crafted_from.as_deref());
    }
}

fn shop(content: Res<Content>) {
    if let Some(rope) = content.get::<Item>("items", "rope") {
        println!("Rope costs {}", rope.price);
    }
    for id in content.tag("items", "cheap") {
        println!("On sale: {id}");
    }
}

app.add_plugins(ContentPlugin::new().with_folder("content/base").with_table::<Item>("items"));
```

`validate` is optional. A reference to a record that doesn't exist is reported
when the content loads, together with every other mistake.

A tag is a named list of records. The tag `cheap` is the file
`tags/items/cheap.toml`; an entry like `"#other"` includes another tag.

## Mods and other packs

Packs are applied in the order you add them, and later ones override earlier
ones. `with_folders_in` adds every pack in a folder, sorted by name, and the
folder may be missing:

```rust
app.add_plugins(ContentPlugin::new().with_folder("content/base").with_folders_in("packs"));
```

A pack that sits on top of another one can:

- add a record, with a new `id`
- replace a record, with an existing `id`
- change part of a record, with an existing `id` that is `like` itself: a
  `door.json` with `"like": "door"`
- remove records, with `remove = ["door"]` at the top of a table file
- add to a tag, with a tag file of the same name, or replace it with
  `replace = true`

If a pack contains a mistake, the error names the file and the content that was
loaded before stays in use.

Folders are looked up in the game's assets. To load a pack from elsewhere, such
as the player's data folder, add that folder to the
[assets](asset-management.md) first. Packs that replace textures or sounds
rather than data are covered on that page too.

## Reloading

When a watched file changes, blocks and existing objects are updated in place.
`quasar::systems::content::reload(world)` reloads at once. If you derive
something from the content, rebuild it in an observer:

```rust
use quasar::systems::content::ContentLoaded;

app.add_observer(|_: On<ContentLoaded>, content: Res<Content>| {
    println!("{} items", content.ids("items").len());
});
```

[Saved games](saves.md) refer to blocks and kinds by name, so
you can add and reorder them freely. Of an object with a `Kind`, only the
differences from its record are saved; when you improve the record, objects in
old saves improve too.

## Tools

The editor's **Content** panel shows every table and which files a record comes
from, and places objects in the scene. **Edit** opens a record, so you can change
its fields there. Only that field changes in the file; its comments and layout
stay. If the game doesn't accept a value, nothing changes and the editor says
why. Undo works as usual, and saving writes the file.

When several packs change a record, your change goes into the highest one. New
records are written in the file.

Scripts use the actions `content.list`, `content.get`, `content.set` and
`content.place` ([Scripting the editor](editor-automation.md)). A running game answers the [remote
control](tools.md) query `content` and reloads on `content.reload`.

## Without components

The loader is part of `quasar-config` (feature `content`) and doesn't need the
ECS:

```rust
use quasar::config::content::{ContentRecord, ContentRegistry};
use quasar::config::packs::{Pack, PackStack};

#[derive(serde::Deserialize)]
struct Item {
    id: String,
}

impl ContentRecord for Item {
    fn id(&self) -> &str {
        &self.id
    }
}

let mut registry = ContentRegistry::new();
registry.register::<Item>("items");

let mut packs = PackStack::new();
packs.push(Pack::dir("content/base")).push(Pack::dir("packs/winter"));
let loaded = packs.load(&registry)?;

let snapshot = registry.snapshot();
let items = snapshot.table::<Item>("items").expect("registered above");
let rope = items.get("rope");
let number = loaded.ids["items"].number("rope");
```

Every record also gets a number, for storing it compactly. The numbers of the
base pack don't change when another pack only adds or changes records. They are
valid until the next load, so save the names. `PackLoad` also has the resolved
tags and tells which pack each record came from.
