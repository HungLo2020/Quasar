# quasar-reflect

Reads and writes components by name, for the editor, scene files, saved games and
remote control. Any component or resource that implements serde's `Serialize`
and `Deserialize` can be registered; there is no extra derive.

```rust
use quasar_ecs::prelude::*;
use quasar_reflect::{TypeRegistry, reflect_get, reflect_set};
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize)]
struct Health {
    current: i32,
    max: i32,
}

let mut world = World::new();
world.init_resource::<TypeRegistry>();
world.resource_mut::<TypeRegistry>().register_component::<Health>();
let player = world.spawn(Health { current: 5, max: 10 }).id();

reflect_set(&mut world, player, "Health.current", 9.into())?;
assert_eq!(reflect_get(&world, player, "Health.current")?, 9);
```

A path is the registered name followed by fields and array indices, such as
`Inventory.items.0.count`. In an app, call `app.register_component::<Health>()`
instead.

`register_state` is for a component that others may read but not write, and that no
scene has, such as how far an agent has come. It only needs `Serialize`.

```toml
quasar-reflect = { git = "https://github.com/HungLo2020/Quasar" }
```

The feature `tools` adds the [remote control](../../docs/tools.md) queries that
read and change components in a running game.

Guide: [Your own components](../../docs/components.md#your-own-components)
