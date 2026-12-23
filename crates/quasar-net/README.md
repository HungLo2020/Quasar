# quasar-net

Lockstep and rollback multiplayer for deterministic games, part of
[Quasar](../../README.md). Every machine runs the same
[`quasar-sim`](../quasar-sim/README.md) simulation and only inputs are sent.
Machines that disagree are detected.

```rust
use quasar_net::{Session, SessionConfig, SyncMode, UdpTransport};
use quasar_sim::{Simulation, SimulationConfig, StateHash, Tick};

struct Sum(u64);

impl Simulation for Sum {
    type Input = Vec<u8>; // one entry per player
    type Snapshot = u64;
    type Error = std::convert::Infallible;

    fn update(&mut self, _: Tick, inputs: &Vec<u8>) -> Result<(), Self::Error> {
        self.0 += inputs.iter().map(|i| u64::from(*i)).sum::<u64>();
        Ok(())
    }
    fn state_hash(&self) -> StateHash { StateHash::new(self.0) }
    fn snapshot(&self) -> u64 { self.0 }
    fn restore(&mut self, state: &u64) -> Result<(), Self::Error> {
        self.0 = *state;
        Ok(())
    }
}

let mode = SyncMode::Rollback { max_prediction: 8 };
let config = SessionConfig::new(2, 0, mode, SimulationConfig::new(1, 42, "duel"));
let peers = vec![(1, "192.168.1.5:7700".parse()?)];
let mut session = Session::new(config, Sum(0), UdpTransport::bind("0.0.0.0:7700")?, peers)?;
session.advance(3)?; // once per tick
```

```toml
quasar-net = { git = "https://github.com/HungLo2020/Quasar" }
```

`cargo run -p quasar-net --example net_duel` plays a duel over UDP. For a game
with a server, use [`quasar-replicate`](../quasar-replicate/README.md).

Guide: [Networking](../../docs/networking.md)
