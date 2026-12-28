# quasar-decide

Decisions of computer-controlled characters for [Quasar](../../README.md):
behaviour trees, and choosing by score. It works without the rest of the engine.

```rust
use quasar_decide::score::{Combine, Consideration, Pick, combine, pick};

// Eating is for the hungry, the more so the nearer the food is.
let hunger = Consideration::new("hunger", 0.0, 100.0);
let near = Consideration::new("way to food", 30.0, 0.0);
let eat = combine(Combine::Product, [(hunger.score(90.0), 1.0), (near.score(3.0), 1.0)]);
let sleep = 0.3;
assert_eq!(pick(&[sleep, eat], Pick::Best, None, 0.0, || 0.0), Some(1));
```

```toml
quasar-decide = { git = "https://github.com/HungLo2020/Quasar" }
```

A `Tree` is made of `Node`s, which are plain data and can be read from JSON. The
actions and facts in it are types of your own; you implement `Mind` to carry
them out. One tree serves any number of characters, each with a `Memory`.

In the `quasar` crate, `decide` is this library and `behaviour-trees` adds the
`BehaviourTree` component.

```sh
cargo run --release -p quasar-decide --example decide_benchmark
```

Guide: [Behaviour trees](../../docs/behaviour-trees.md)
