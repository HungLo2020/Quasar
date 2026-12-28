//! How long it takes to read graphs and turn them into WGSL.
use quasar_shader_graph::{Node, ShaderGraph};
use std::hint::black_box;
use std::time::Instant;

/// A chain of so many noises, each at a place that the one before moved.
fn chain(nodes: usize) -> ShaderGraph {
    let mut graph = ShaderGraph::default();
    let mut last = "in.position".to_owned();
    for i in 0..nodes {
        let node = match i % 2 {
            0 => Node::new("noise").with("at", &*last),
            _ => Node::new("add").with("a", "in.position").with("b", &*last),
        };
        last = format!("n{i}");
        graph.nodes.insert(last.clone(), node);
    }
    let end = Node::new("length").with("value", "in.position");
    graph.nodes.insert("end".into(), end);
    graph.surface.insert("metal".into(), "end".into());
    graph.surface.insert("color".into(), (&*last).into());
    graph
}

fn main() {
    for nodes in [10, 100, 1000] {
        let text = chain(nodes).text();
        let rounds = 10_000 / nodes;
        let start = Instant::now();
        for _ in 0..rounds {
            black_box(ShaderGraph::parse(black_box(&text)).unwrap());
        }
        let read = start.elapsed().as_secs_f64() * 1e6 / rounds as f64;
        let graph = chain(nodes);
        let start = Instant::now();
        for _ in 0..rounds {
            let shader = graph.compile(&mut |path| Err(path.to_owned()));
            black_box(shader.unwrap());
        }
        let compiled = start.elapsed().as_secs_f64() * 1e6 / rounds as f64;
        println!("{nodes:5} nodes: read in {read:.0} us, to WGSL in {compiled:.0} us");
    }
}
