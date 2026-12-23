# quasar-reflect

Opt-in type registration for the engine layer.

Register a component or resource once and tools can see it without
knowing its Rust type: inspectors list it, scenes and saves serialize it,
remote control reads and writes single fields by path.

Registered types are reflected through `serde`: a value is read as a
`serde_json::Value` and written back by deserializing the edited value.
Any type that derives `Serialize` and `Deserialize` qualifies, which is
how game types already persist, so no extra derive is needed and games
never see `bevy_reflect` (its derive cannot be re-exported behind the
facade, and the tools only need values, not dynamic method calls).

Two types with the same name can't both be registered under it: give one of
them another with `register_component_as`. A type without fields is `null` or
`{}`.

Paths are `Type` or `Type.field.0.inner`: a registered name, then object
keys and array indices separated by dots.

```rust
use quasar_ecs::prelude::*;
use quasar_reflect::{TypeRegistry, reflect_get, reflect_set};
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, Default)]
struct Health { current: i32, max: i32 }

let mut world = World::new();
world.init_resource::<TypeRegistry>();
world.resource_mut::<TypeRegistry>().register_component::<Health>();
let e = world.spawn(Health { current: 5, max: 10 }).id();
reflect_set(&mut world, e, "Health.current", 9.into()).unwrap();
assert_eq!(reflect_get(&world, e, "Health.current").unwrap(), 9);
```

`Registration::check` says whether a value fits a type, and `normalize` fills
in every field the value leaves out. `unknown_fields` lists the fields of a
value that the type doesn't have. `field_order` lists a value's fields as the
Rust type declares them, which a JSON object does not keep.

## Using it

```toml
[dependencies]
quasar-reflect = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `reflect` feature (`quasar::reflect`).

All crates: [docs/crates.md](../../docs/crates.md).
