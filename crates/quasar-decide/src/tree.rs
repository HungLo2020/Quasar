//! Running trees.
use crate::node::{Check, Choice, Node, Problem};
use crate::score::{Combine, Consideration, Pick, combine, pick};
use crate::{Mind, Outcome, Step};
use serde::{Deserialize, Serialize};

/// How deep nodes can lie in each other.
const DEEPEST: usize = 60;

/// A behaviour tree that is ready to run. All who behave the same share one, and
/// each has a [`Memory`].
#[derive(Clone, Debug)]
pub struct Tree<A, F> {
    /// Each node before what is in it.
    nodes: Vec<Flat<A, F>>,
    /// Tells trees apart that have other nodes.
    shape: u32,
}

#[derive(Clone, Debug)]
struct Flat<A, F> {
    what: What<A, F>,
    /// The number after the last node that is in it.
    end: u32,
    depth: u16,
    /// It takes over from later ones in a selector.
    watches: bool,
}

#[derive(Clone, Debug)]
enum What<A, F> {
    Do(A),
    Sequence,
    Selector,
    Parallel(u32),
    When(Vec<Check<F>>, bool),
    Utility(Pick, f32),
    Choice(Vec<Consideration<F>>, Combine, f32),
    Not,
    Try,
    Repeat(u32),
    Wait(f64),
    TimeLimit(f64),
    Cooldown(f64),
}

impl<A, F> What<A, F> {
    fn kind(&self) -> &'static str {
        match self {
            Self::Do(_) => "do",
            Self::Sequence => "sequence",
            Self::Selector => "selector",
            Self::Parallel(_) => "parallel",
            Self::When(..) => "when",
            Self::Utility(..) => "utility",
            Self::Choice(..) => "choice",
            Self::Not => "not",
            Self::Try => "try",
            Self::Repeat(_) => "repeat",
            Self::Wait(_) => "wait",
            Self::TimeLimit(_) => "time_limit",
            Self::Cooldown(_) => "cooldown",
        }
    }
}

/// What one who follows a [`Tree`] is doing. Save it with them, and they go on
/// where they were. A new one, or one from another tree, starts at the top.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    shape: u32,
    ticks: u32,
    clock: f64,
    nodes: Vec<Slot>,
    /// Room for the scores of a utility node, so that it needs no new one in
    /// each tick.
    #[serde(skip)]
    scores: Vec<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Slot {
    /// When it began, or until when it cools down. The score of a choice.
    #[serde(rename = "t")]
    time: f64,
    /// The tick in which it ran last.
    #[serde(rename = "k")]
    tick: u32,
    /// Which one in it runs, or how often it ran.
    #[serde(rename = "n")]
    count: u32,
    /// How it ended or stands.
    #[serde(rename = "s")]
    status: Status,
    /// In a selector: it could have run already. In a parallel node: it has
    /// ended. In a utility node: it failed.
    #[serde(rename = "f")]
    flag: bool,
}

/// How a node stood in the last tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// It wasn't its turn, or it was stopped.
    #[default]
    Idle,
    Running,
    Done,
    Failed,
}

impl From<Outcome> for Status {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Running => Self::Running,
            Outcome::Done => Self::Done,
            Outcome::Failed => Self::Failed,
        }
    }
}

impl Memory {
    /// How the node with this number ([`NodeInfo::number`]) stood in the last
    /// tick.
    pub fn status(&self, node: usize) -> Status {
        match self.nodes.get(node) {
            Some(slot) if slot.tick == self.ticks => slot.status,
            _ => Status::Idle,
        }
    }

    /// The last score of the [`Choice`] with this number. For other nodes it
    /// means nothing.
    pub fn score(&self, node: usize) -> Option<f32> {
        self.nodes.get(node).map(|slot| slot.time as f32)
    }

    /// Whether it is from a tree with the same nodes.
    pub fn fits<A, F>(&self, tree: &Tree<A, F>) -> bool {
        self.shape == tree.shape && self.nodes.len() == tree.nodes.len()
    }
}

/// A node of a [`Tree`], to show it.
#[derive(Debug)]
pub struct NodeInfo<'a, A> {
    /// Nodes are counted from the top down, each before what is in it.
    pub number: usize,
    pub depth: usize,
    /// As in a file: `sequence`. A [`Choice`] is `choice`.
    pub kind: &'static str,
    pub action: Option<&'a A>,
}

impl<A, F> Tree<A, F> {
    pub fn new(node: Node<A, F>) -> Result<Self, Problem> {
        let mut nodes = Vec::new();
        add(&mut nodes, node, 0)?;
        // FNV-1a over the kinds and depths.
        let shape = nodes.iter().fold(0x811c_9dc5_u32, |hash, node| {
            let kind = node.what.kind().bytes();
            kind.chain([node.depth as u8])
                .fold(hash, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
        });
        Ok(Self { nodes, shape })
    }

    /// All nodes from the top down.
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = NodeInfo<'_, A>> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(number, node)| NodeInfo {
                number,
                depth: usize::from(node.depth),
                kind: node.what.kind(),
                action: match &node.what {
                    What::Do(action) => Some(action),
                    _ => None,
                },
            })
    }

    /// The actions that run, from the top down.
    pub fn running<'a>(&'a self, memory: &'a Memory) -> impl Iterator<Item = &'a A> {
        let fits = memory.fits(self);
        self.nodes().filter_map(move |node| {
            let runs = fits && memory.nodes[node.number].status == Status::Running;
            node.action.filter(|_| runs)
        })
    }

    /// Decides and acts, `delta` seconds after the last time. When the whole tree
    /// is done or fails, it starts at the top in the next tick.
    pub fn tick(&self, memory: &mut Memory, mind: &mut impl Mind<A, F>, delta: f32) -> Outcome {
        if !memory.fits(self) {
            *memory = Memory {
                shape: self.shape,
                nodes: vec![Slot::default(); self.nodes.len()],
                ..Memory::default()
            };
        }
        memory.clock += f64::from(delta);
        memory.ticks = memory.ticks.wrapping_add(1);
        Run {
            tree: self,
            memory,
            mind,
            delta,
        }
        .run(0)
    }

    /// Stops what runs, such as when the character dies.
    pub fn stop(&self, memory: &mut Memory, mind: &mut impl Mind<A, F>) {
        if memory.fits(self) {
            Run {
                tree: self,
                memory,
                mind,
                delta: 0.0,
            }
            .stop(0);
        }
    }
}

/// Puts `node` and what is in it behind `nodes`.
fn add<A, F>(nodes: &mut Vec<Flat<A, F>>, node: Node<A, F>, depth: usize) -> Result<(), Problem> {
    let number = nodes.len();
    let bad = |what: &str| Problem {
        node: number,
        what: what.to_owned(),
    };
    if depth > DEEPEST {
        return Err(bad(&format!("it is more than {DEEPEST} nodes deep")));
    }
    let time = |seconds: f32| {
        let ok = seconds.is_finite() && seconds >= 0.0;
        ok.then_some(f64::from(seconds))
            .ok_or(bad("its seconds must be 0 or more"))
    };
    let interrupts = !matches!(
        node,
        Node::When {
            interrupt: false,
            ..
        }
    );
    let mut choices = Vec::new();
    let (what, inside) = match node {
        Node::Do { action } => (What::Do(action), Vec::new()),
        Node::Sequence { of } => (What::Sequence, of),
        Node::Selector { of } => (What::Selector, of),
        Node::Parallel { of, needs } => {
            let all = of.len() as u32;
            let needs = needs.unwrap_or(all);
            if needs > all || (needs == 0 && all > 0) {
                return Err(bad(&format!("it can need 1 to {all}, not {needs}")));
            }
            (What::Parallel(needs), of)
        }
        Node::When {
            conditions,
            then,
            keep,
            ..
        } => {
            let mut limits = conditions.iter().flat_map(|c| [c.above, c.below]);
            if limits.any(|limit| limit.is_some_and(f32::is_nan)) {
                return Err(bad("a limit is not a number"));
            }
            (
                What::When(conditions, keep),
                then.into_iter().map(|n| *n).collect(),
            )
        }
        Node::Utility { of, pick, sticks } => {
            if !(sticks.is_finite() && sticks >= 0.0) {
                return Err(bad("'sticks' must be 0 or more"));
            }
            choices = of;
            (What::Utility(pick, sticks), Vec::new())
        }
        Node::Not { of } => (What::Not, vec![*of]),
        Node::Try { of } => (What::Try, vec![*of]),
        Node::Repeat { of, times } => {
            if times == Some(0) {
                return Err(bad("it repeats 0 times"));
            }
            (What::Repeat(times.unwrap_or(0)), vec![*of])
        }
        Node::Wait { seconds } => (What::Wait(time(seconds)?), Vec::new()),
        Node::TimeLimit { of, seconds } => (What::TimeLimit(time(seconds)?), vec![*of]),
        Node::Cooldown { of, seconds } => (What::Cooldown(time(seconds)?), vec![*of]),
    };
    nodes.push(Flat {
        what,
        end: 0,
        depth: depth as u16,
        watches: false,
    });
    for node in inside {
        add(nodes, node, depth + 1)?;
    }
    for choice in choices {
        add_choice(nodes, choice, depth + 1)?;
    }
    let first = nodes.get(number + 1).map(|node| {
        let is_when = matches!(node.what, What::When(..));
        (is_when, node.watches)
    });
    let end = nodes.len() as u32;
    let node = &mut nodes[number];
    node.end = end;
    node.watches = match node.what {
        What::When(..) => interrupts,
        What::Cooldown(_) => first.is_none_or(|(is_when, watches)| !is_when || watches),
        What::Sequence => first.is_some_and(|(_, watches)| watches),
        _ => false,
    };
    Ok(())
}

fn add_choice<A, F>(
    nodes: &mut Vec<Flat<A, F>>,
    choice: Choice<A, F>,
    depth: usize,
) -> Result<(), Problem> {
    let number = nodes.len();
    let bad = |what: &str| Problem {
        node: number,
        what: what.to_owned(),
    };
    if !(choice.weight.is_finite() && choice.weight >= 0.0) {
        return Err(bad("its weight must be 0 or more"));
    }
    for c in &choice.score {
        if !(c.weight.is_finite() && c.weight >= 0.0) {
            return Err(bad("the weight of a consideration must be 0 or more"));
        }
        if !(c.from.is_finite() && c.to.is_finite() && c.from != c.to) {
            return Err(bad("'from' and 'to' must be two different numbers"));
        }
        if let Some(problem) = c.curve.problem() {
            return Err(bad(problem));
        }
    }
    nodes.push(Flat {
        what: What::Choice(choice.score, choice.combine, choice.weight),
        end: 0,
        depth: depth as u16,
        watches: false,
    });
    add(nodes, choice.then, depth + 1)?;
    nodes[number].end = nodes.len() as u32;
    Ok(())
}

/// One tick.
struct Run<'a, A, F, M> {
    tree: &'a Tree<A, F>,
    memory: &'a mut Memory,
    mind: &'a mut M,
    delta: f32,
}

impl<'a, A, F, M: Mind<A, F>> Run<'a, A, F, M> {
    /// The nodes that are directly in `node`.
    fn inside(&self, node: usize) -> impl Iterator<Item = usize> + use<'a, A, F, M> {
        let nodes = &self.tree.nodes;
        let end = nodes[node].end as usize;
        let mut next = node + 1;
        std::iter::from_fn(move || {
            let now = next;
            (now < end).then(|| {
                next = nodes[now].end as usize;
                now
            })
        })
    }

    fn slot(&mut self, node: usize) -> &mut Slot {
        &mut self.memory.nodes[node]
    }

    fn holds(&mut self, conditions: &[Check<F>]) -> bool {
        conditions
            .iter()
            .all(|c| c.holds(self.mind.measure(&c.fact)))
    }

    /// Whether `node` could begin now, as far as conditions and cooldowns tell.
    fn ready(&mut self, node: usize) -> bool {
        let first = node + 1;
        let flat = &self.tree.nodes[node];
        match &flat.what {
            What::When(conditions, _) => {
                self.holds(conditions) && (first == flat.end as usize || self.ready(first))
            }
            What::Cooldown(_) => self.is_cool(node) && self.ready(first),
            What::Sequence if first == flat.end as usize => true,
            What::Sequence | What::Try | What::Repeat(_) | What::TimeLimit(_) => self.ready(first),
            _ => true,
        }
    }

    fn is_cool(&self, node: usize) -> bool {
        let slot = &self.memory.nodes[node];
        slot.status == Status::Running || self.memory.clock >= slot.time
    }

    fn run(&mut self, node: usize) -> Outcome {
        let tree = self.tree;
        let (clock, tick) = (self.memory.clock, self.memory.ticks);
        let what = &tree.nodes[node].what;
        let slot = self.slot(node);
        let is_new = slot.status != Status::Running;
        slot.tick = tick;
        if is_new {
            slot.status = Status::Running;
            slot.count = 0;
            if !matches!(what, What::Cooldown(_) | What::Choice(..)) {
                slot.time = clock;
            }
        }
        let seconds = clock - slot.time;
        let first = node + 1;
        let outcome = match what {
            What::Do(action) => {
                let step = Step {
                    is_new,
                    seconds: seconds as f32,
                    delta: self.delta,
                };
                self.mind.act(action, step)
            }
            What::Sequence => self.sequence(node),
            What::Selector => self.selector(node, is_new),
            What::Parallel(needs) => self.parallel(node, *needs, is_new),
            What::When(conditions, keep) => {
                if (is_new || *keep) && !self.holds(conditions) {
                    self.stop_inside(node);
                    Outcome::Failed
                } else if first == tree.nodes[node].end as usize {
                    Outcome::Done
                } else {
                    self.run(first)
                }
            }
            What::Utility(pick, sticks) => self.utility(node, *pick, *sticks, is_new),
            What::Choice(..) => self.run(first),
            What::Not => match self.run(first) {
                Outcome::Running => Outcome::Running,
                Outcome::Done => Outcome::Failed,
                Outcome::Failed => Outcome::Done,
            },
            What::Try => match self.run(first) {
                Outcome::Running => Outcome::Running,
                _ => Outcome::Done,
            },
            What::Repeat(times) => match self.run(first) {
                Outcome::Done => {
                    let slot = self.slot(node);
                    slot.count = slot.count.wrapping_add(1);
                    // Once in a tick, so that it can't go on forever.
                    if slot.count == *times {
                        Outcome::Done
                    } else {
                        Outcome::Running
                    }
                }
                other => other,
            },
            What::Wait(wait) => {
                if seconds >= *wait {
                    Outcome::Done
                } else {
                    Outcome::Running
                }
            }
            What::TimeLimit(limit) => {
                if seconds >= *limit && !is_new {
                    self.stop_inside(node);
                    Outcome::Failed
                } else {
                    self.run(first)
                }
            }
            What::Cooldown(wait) => {
                if is_new && clock < self.slot(node).time {
                    Outcome::Failed
                } else {
                    let outcome = self.run(first);
                    if outcome != Outcome::Running {
                        self.slot(node).time = clock + wait;
                    }
                    outcome
                }
            }
        };
        self.slot(node).status = outcome.into();
        outcome
    }

    fn sequence(&mut self, node: usize) -> Outcome {
        let from = self.slot(node).count;
        for (i, child) in (0..).zip(self.inside(node)).skip(from as usize) {
            match self.run(child) {
                Outcome::Done => {}
                Outcome::Running => {
                    self.slot(node).count = i;
                    return Outcome::Running;
                }
                Outcome::Failed => return Outcome::Failed,
            }
        }
        Outcome::Done
    }

    fn selector(&mut self, node: usize, is_new: bool) -> Outcome {
        let mut from = self.slot(node).count;
        if !is_new {
            let before = (0..from).zip(self.inside(node));
            let took_over = before.into_iter().find(|(_, child)| {
                if !self.tree.nodes[*child].watches {
                    return false;
                }
                let ready = self.ready(*child);
                let was = std::mem::replace(&mut self.slot(*child).flag, ready);
                ready && !was
            });
            if let Some((i, _)) = took_over {
                self.stop_inside(node);
                from = i;
            }
        }
        for (i, child) in (0..).zip(self.inside(node)).skip(from as usize) {
            match self.run(child) {
                Outcome::Failed => {
                    // If it can already run and fails, it has to become ready
                    // again to be tried again.
                    if self.tree.nodes[child].watches {
                        let ready = self.ready(child);
                        self.slot(child).flag = ready;
                    }
                }
                Outcome::Running => {
                    self.slot(node).count = i;
                    return Outcome::Running;
                }
                Outcome::Done => return Outcome::Done,
            }
        }
        Outcome::Failed
    }

    fn parallel(&mut self, node: usize, needs: u32, is_new: bool) -> Outcome {
        let (mut all, mut done, mut failed) = (0, 0, 0);
        for child in self.inside(node) {
            all += 1;
            if is_new {
                self.slot(child).flag = false;
            }
            let ended = if self.slot(child).flag {
                self.slot(child).status == Status::Done
            } else {
                match self.run(child) {
                    Outcome::Running => continue,
                    outcome => {
                        self.slot(child).flag = true;
                        outcome == Outcome::Done
                    }
                }
            };
            if ended {
                done += 1;
            } else {
                failed += 1;
            }
        }
        if done >= needs {
            self.stop_inside(node);
            Outcome::Done
        } else if all - failed < needs {
            self.stop_inside(node);
            Outcome::Failed
        } else {
            Outcome::Running
        }
    }

    fn utility(&mut self, node: usize, how: Pick, sticks: f32, is_new: bool) -> Outcome {
        let mut scores = std::mem::take(&mut self.memory.scores);
        scores.clear();
        for choice in self.inside(node) {
            let mut score = self.score(choice);
            self.slot(choice).time = f64::from(score);
            if is_new {
                self.slot(choice).flag = false;
            } else if self.slot(choice).flag {
                score = 0.0;
            }
            scores.push(score);
        }
        let outcome = loop {
            let runs = |c: usize| self.memory.nodes[c].status == Status::Running;
            let running = self.inside(node).position(runs);
            let keeps = how != Pick::Best && running.is_some_and(|i| scores[i] > 0.0);
            let next = if keeps {
                running
            } else {
                pick(&scores, how, running, sticks, || self.mind.chance())
            };
            if next != running {
                self.stop_inside(node);
            }
            let Some(next) = next else {
                break Outcome::Failed;
            };
            let choice = self.inside(node).nth(next).expect("it was scored");
            match self.run(choice) {
                Outcome::Failed => {
                    self.slot(choice).flag = true;
                    scores[next] = 0.0;
                }
                outcome => break outcome,
            }
        };
        self.memory.scores = scores;
        outcome
    }

    /// The score of a choice; 0 when it can't begin.
    fn score(&mut self, choice: usize) -> f32 {
        let tree = self.tree;
        let What::Choice(considerations, how, weight) = &tree.nodes[choice].what else {
            return 0.0;
        };
        // What runs sees to its own conditions.
        let runs = self.slot(choice).status == Status::Running;
        if !runs && !self.ready(choice + 1) {
            return 0.0;
        }
        let mind = &mut *self.mind;
        let scores = considerations
            .iter()
            .map(|c| (c.score(mind.measure(&c.fact)), c.weight));
        combine(*how, scores) * weight
    }

    /// Stops what runs in `node`, the last first.
    fn stop_inside(&mut self, node: usize) {
        let inside = self.inside(node);
        let running: Vec<usize> = inside
            .filter(|c| self.memory.nodes[*c].status == Status::Running)
            .collect();
        for child in running.into_iter().rev() {
            self.stop(child);
        }
    }

    fn stop(&mut self, node: usize) {
        if self.slot(node).status != Status::Running {
            return;
        }
        let tree = self.tree;
        self.stop_inside(node);
        let clock = self.memory.clock;
        let slot = self.slot(node);
        slot.status = Status::Idle;
        match &tree.nodes[node].what {
            What::Do(action) => self.mind.stop(action),
            What::Cooldown(wait) => slot.time = clock + wait,
            _ => {}
        }
    }
}
