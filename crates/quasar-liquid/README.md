# quasar-liquid

Water, lava and other liquids for worlds made of cells, part of
[Quasar](../../README.md). Liquids fall, spread and level out in any grid: tiles seen
from the side, voxels or your own. You say how much liquid a cell holds and whether
it is open; the crate moves it.

```rust
use quasar_liquid::{Cell, FULL, Flow, Layout, Liquid, LiquidSpace, Liquids};
use std::collections::HashMap;

/// A pit, 4 cells wide. Y counts downwards.
#[derive(Default)]
struct Pit(HashMap<Cell, Liquid>);

impl LiquidSpace for Pit {
    fn liquid(&self, at: Cell) -> Liquid {
        self.0.get(&at).copied().unwrap_or_default()
    }
    fn set_liquid(&mut self, at: Cell, liquid: Liquid) {
        self.0.insert(at, liquid);
    }
    fn open(&self, [x, y, _]: Cell) -> bool {
        (0..4).contains(&x) && y < 10
    }
}

let water = 1;
let mut pit = Pit::default();
let mut liquids = Liquids::new(Layout::Tiles, vec![Flow::default()]);
liquids.pour(&mut pit, [1, 0, 0], water, 2 * FULL);
while liquids.awake() > 0 {
    liquids.tick(&mut pit, 1000); // move at most 1000 cells
}
```

```toml
quasar-liquid = { git = "https://github.com/HungLo2020/Quasar" }
```

Call `wake` when a cell next to liquid changes. Cells at rest cost nothing.
`take_meetings` returns where two kinds touched, and `LiquidRules` reads the kinds from
a JSON file. There is no pressure: liquid doesn't rise on the far side of a U-shaped
pipe.

In the `quasar` crate, the feature `liquid` adds it to tile maps and block worlds.

Guide: [Tile worlds](../../docs/tile-worlds.md#water-lava-and-honey)
