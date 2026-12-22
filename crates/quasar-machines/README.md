# quasar-machines

Machines, belts, power and pipes that work whether or not somebody looks: for
factories, and for bases that go on while the player is far away. It knows no
entities, places or pictures.

```toml
[dependencies]
quasar-machines = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `machines` feature (`quasar::machines`), with the `Factory` and `Machine`
components.

```rust
use quasar_machines::{BeltKind, MachineRules, Machines};

let rules = MachineRules::from_json(&std::fs::read_to_string("machines.json")?)?;
let mut machines = Machines::new(&rules)?;
let drill = machines.add("drill")?;
let chest = machines.add("chest")?;
machines.belt(drill, chest, BeltKind::default())?;
machines.tick();                    // one tick
machines.run(72_000, 1_000_000);    // an hour at once, or a part of it
println!("{} ore", machines.has(chest, "ore"));
```

* A tick costs what happens in it, not how many machines there are.
* The same calls give the same result everywhere, also after `to_json` and
  `from_json`. `fingerprint` compares two.
* Building or removing something looks only at the wires and pipes it touches.

Guide: [Machines](../../docs/machines.md). All crates: [docs/crates.md](../../docs/crates.md).
