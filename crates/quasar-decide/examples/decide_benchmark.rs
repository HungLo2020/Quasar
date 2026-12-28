//! What deciding costs for many who share a tree:
//! `cargo run --release -p quasar-decide --example decide_benchmark`.
use quasar_decide::{Memory, Mind, Outcome, Step, Tree};
use std::hint::black_box;
use std::time::Instant;

const AGENTS: usize = 10_000;
const TICKS: usize = 200;

/// Facts and actions are numbers. Facts change slowly, each in its own time.
struct Someone {
    number: usize,
    tick: usize,
}

impl Mind<u8, u8> for Someone {
    fn act(&mut self, action: &u8, step: Step) -> Outcome {
        if step.seconds < 0.5 + f32::from(*action) * 0.3 {
            Outcome::Running
        } else {
            Outcome::Done
        }
    }
    fn measure(&mut self, fact: &u8) -> f32 {
        let time = self.tick * (usize::from(*fact) + 1) + self.number * 37;
        (time % 1000) as f32 / 1000.0
    }
}

/// A guard: four conditions in front, and a round of four places.
fn guard() -> String {
    let when = |fact: u8| {
        format!(
            r#"{{"kind": "when", "if": [{{"fact": {fact}, "above": 0.9}}], "then":
                {{"kind": "cooldown", "seconds": 2, "of": {{"kind": "do", "action": {fact}}}}}}}"#
        )
    };
    let place = |action: u8| {
        format!(r#"{{"kind": "do", "action": {action}}}, {{"kind": "wait", "seconds": 1}}"#)
    };
    let (when, round) = ([0, 1, 2, 3].map(when), [4, 5, 6, 7].map(place));
    format!(
        r#"{{"kind": "selector", "of": [{}, {{"kind": "sequence", "of": [{}]}}]}}"#,
        when.join(", "),
        round.join(", ")
    )
}

/// Eight choices with three considerations each.
fn needs() -> String {
    let choice = |i: u8| {
        format!(
            r#"{{"then": {{"kind": "do", "action": {i}}}, "score": [
                {{"fact": {i}}},
                {{"fact": {}, "from": 1, "to": 0, "curve": {{"kind": "power", "exponent": 2}}}},
                {{"fact": {}, "curve": {{"kind": "smooth"}}}}]}}"#,
            i + 1,
            i + 2
        )
    };
    let choices = [0, 1, 2, 3, 4, 5, 6, 7].map(choice).join(", ");
    format!(r#"{{"kind": "utility", "of": [{choices}]}}"#)
}

fn main() {
    println!("{AGENTS} agents, {TICKS} ticks");
    for (name, json) in [("guard", guard()), ("needs", needs())] {
        let node = serde_json::from_str(&json).expect("it is a tree");
        let tree = Tree::<u8, u8>::new(node).expect("it is right");
        let mut memories = vec![Memory::default(); AGENTS];
        let run = |memories: &mut [Memory], tick| {
            for (number, memory) in memories.iter_mut().enumerate() {
                let mut mind = Someone { number, tick };
                black_box(tree.tick(memory, &mut mind, 1.0 / 60.0));
            }
        };
        (0..TICKS).for_each(|tick| run(&mut memories, tick));
        let start = Instant::now();
        (0..TICKS).for_each(|tick| run(&mut memories, TICKS + tick));
        let each = start.elapsed().as_secs_f64() / (AGENTS * TICKS) as f64;
        println!(
            "{name}: {} nodes, {:.0} ns an agent, {:.2} ms a tick",
            tree.nodes().len(),
            each * 1e9,
            each * AGENTS as f64 * 1e3
        );
    }
}
