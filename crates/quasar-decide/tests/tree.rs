//! What each node does, and what is stopped when.
use quasar_decide::{Memory, Mind, Node, Outcome, Status, Step, Tree};
use std::collections::BTreeMap;

/// Actions end as `ends` says, and run without it. Everything is written down.
#[derive(Default)]
struct Game {
    facts: BTreeMap<String, f32>,
    ends: BTreeMap<String, bool>,
    log: Vec<String>,
    chance: f32,
}

impl Mind<String, String> for Game {
    fn act(&mut self, action: &String, step: Step) -> Outcome {
        if step.is_new {
            assert_eq!(step.seconds, 0.0);
            self.log.push(action.clone());
        }
        match self.ends.get(action) {
            Some(done) => (*done).into(),
            None => Outcome::Running,
        }
    }
    fn stop(&mut self, action: &String) {
        self.log.push(format!("-{action}"));
    }
    fn measure(&mut self, fact: &String) -> f32 {
        self.facts.get(fact).copied().unwrap_or(0.0)
    }
    fn chance(&mut self) -> f32 {
        self.chance
    }
}

struct Run {
    tree: Tree<String, String>,
    memory: Memory,
    game: Game,
}

impl Run {
    fn new(json: &str) -> Self {
        Self {
            tree: Tree::new(serde_json::from_str(json).unwrap()).unwrap(),
            memory: Memory::default(),
            game: Game::default(),
        }
    }
    fn fact(&mut self, name: &str, value: f32) -> &mut Self {
        self.game.facts.insert(name.into(), value);
        self
    }
    fn end(&mut self, action: &str, done: bool) -> &mut Self {
        self.game.ends.insert(action.into(), done);
        self
    }
    fn go_on(&mut self, action: &str) -> &mut Self {
        self.game.ends.remove(action);
        self
    }
    /// What began and was stopped in a tick of a second.
    fn tick(&mut self) -> (Outcome, String) {
        self.game.log.clear();
        let outcome = self.tree.tick(&mut self.memory, &mut self.game, 1.0);
        (outcome, self.game.log.join(" "))
    }
    #[track_caller]
    fn expect(&mut self, outcome: Outcome, log: &str) -> &mut Self {
        assert_eq!(self.tick(), (outcome, log.to_owned()));
        self
    }
    fn running(&self) -> String {
        let all: Vec<_> = self
            .tree
            .running(&self.memory)
            .map(String::as_str)
            .collect();
        all.join(" ")
    }
}

use Outcome::{Done, Failed, Running};

fn act(name: &str) -> String {
    format!(r#"{{"kind": "do", "action": "{name}"}}"#)
}

#[test]
fn a_sequence_goes_on_where_it_was_and_ends_with_the_first_failure() {
    let (a, b, c) = (act("a"), act("b"), act("c"));
    let mut run = Run::new(&format!(r#"{{"kind": "sequence", "of": [{a}, {b}, {c}]}}"#));
    run.expect(Running, "a").expect(Running, "");
    run.end("a", true).expect(Running, "b");
    assert_eq!(run.running(), "b");
    run.end("b", true).end("c", true).expect(Done, "c");
    assert_eq!(run.running(), "");
    run.end("b", false).expect(Failed, "a b");
}

#[test]
fn a_selector_takes_the_first_that_does_not_fail() {
    let (a, b, c) = (act("a"), act("b"), act("c"));
    let mut run = Run::new(&format!(r#"{{"kind": "selector", "of": [{a}, {b}, {c}]}}"#));
    run.end("a", false).expect(Running, "a b");
    // Without a condition, what failed is not tried again meanwhile.
    run.end("a", true).expect(Running, "");
    run.end("b", false).end("c", false).expect(Failed, "c");
    run.expect(Done, "a");
}

const GUARD: &str = r#"{"kind": "selector", "of": [
    {"kind": "when", "if": [{"fact": "enemy", "below": 5}, {"fact": "tired", "not": true}],
     "then": {"kind": "do", "action": "fight"}},
    {"kind": "when", "if": [{"fact": "noise"}], "interrupt": false, "keep": false,
     "then": {"kind": "do", "action": "listen"}},
    {"kind": "sequence", "of": [
        {"kind": "do", "action": "walk"}, {"kind": "do", "action": "look"}]}]}"#;

#[test]
fn conditions_take_over_and_let_go() {
    let mut run = Run::new(GUARD);
    run.fact("enemy", 20.0).end("walk", true);
    run.expect(Running, "walk look").expect(Running, "");
    run.fact("enemy", 3.0).expect(Running, "-look fight");
    run.expect(Running, "");
    run.fact("tired", 1.0).expect(Running, "-fight walk look");
    run.fact("tired", 0.0).expect(Running, "-look fight");
    // This one waits until there is nothing better, and stays then.
    run.fact("noise", 1.0).expect(Running, "");
    run.fact("enemy", 9.0).expect(Running, "-fight listen");
    run.fact("noise", 0.0).expect(Running, "");
    run.end("listen", true).expect(Done, "");
}

#[test]
fn who_fails_must_become_ready_again() {
    let mut run = Run::new(GUARD);
    run.end("fight", false).expect(Running, "fight walk");
    run.expect(Running, "").expect(Running, "");
    run.fact("enemy", 9.0).expect(Running, "");
    run.fact("enemy", 1.0).expect(Running, "-walk fight walk");
}

#[test]
fn a_cooldown_takes_over_when_it_is_over() {
    let (hit, circle) = (act("hit"), act("circle"));
    let mut run = Run::new(&format!(
        r#"{{"kind": "selector", "of": [
            {{"kind": "when", "if": [{{"fact": "near"}}],
              "then": {{"kind": "cooldown", "seconds": 3, "of": {hit}}}}},
            {circle}]}}"#
    ));
    run.fact("near", 1.0).end("hit", true).expect(Done, "hit");
    run.expect(Running, "circle").expect(Running, "");
    run.go_on("hit").expect(Running, "-circle hit");
    // It also counts from when it was stopped.
    run.fact("near", 0.0).expect(Running, "-hit circle");
    run.fact("near", 1.0)
        .expect(Running, "")
        .expect(Running, "");
    run.expect(Running, "-circle hit");
}

#[test]
fn parallel_nodes_run_together() {
    let all = [act("a"), act("b"), act("c")].join(", ");
    let mut run = Run::new(&format!(r#"{{"kind": "parallel", "of": [{all}]}}"#));
    run.expect(Running, "a b c");
    run.end("b", true).expect(Running, "").end("b", false);
    assert_eq!(run.running(), "a c");
    run.end("a", true).end("c", true).expect(Done, "");
    run.expect(Failed, "a b c");
    let mut any = Run::new(&format!(
        r#"{{"kind": "parallel", "needs": 1, "of": [{all}]}}"#
    ));
    any.end("a", false).expect(Running, "a b c");
    any.end("b", true).expect(Done, "-c");
    any.end("b", false).end("c", false).expect(Failed, "a b c");
}

#[test]
fn stopping_ends_the_last_first() {
    let all = [act("a"), act("b")].join(", ");
    let mut run = Run::new(&format!(
        r#"{{"kind": "time_limit", "seconds": 2, "of":
            {{"kind": "not", "of": {{"kind": "parallel", "of": [{all}]}}}}}}"#
    ));
    run.expect(Running, "a b").expect(Running, "");
    run.expect(Failed, "-b -a");
    run.expect(Running, "a b");
    run.game.log.clear();
    run.tree.stop(&mut run.memory, &mut run.game);
    run.tree.stop(&mut run.memory, &mut run.game);
    assert_eq!(run.game.log.join(" "), "-b -a");
}

#[test]
fn nodes_around_others_change_how_they_end() {
    let a = act("a");
    let mut not = Run::new(&format!(r#"{{"kind": "not", "of": {a}}}"#));
    not.end("a", true).expect(Failed, "a");
    not.end("a", false).expect(Done, "a");
    let mut try_it = Run::new(&format!(r#"{{"kind": "try", "of": {a}}}"#));
    try_it.end("a", false).expect(Done, "a");
    let mut twice = Run::new(&format!(r#"{{"kind": "repeat", "times": 2, "of": {a}}}"#));
    twice.end("a", true).expect(Running, "a").expect(Done, "a");
    let mut ever = Run::new(&format!(r#"{{"kind": "repeat", "of": {a}}}"#));
    ever.end("a", true);
    (0..9).for_each(|_| assert_eq!(ever.tick().0, Running));
    ever.end("a", false).expect(Failed, "a");
    let mut wait = Run::new(r#"{"kind": "wait", "seconds": 2}"#);
    wait.expect(Running, "")
        .expect(Running, "")
        .expect(Done, "");
}

const NEEDS: &str = r#"{"kind": "utility", "of": [
    {"then": {"kind": "do", "action": "eat"}, "score": [{"fact": "hunger"}]},
    {"then": {"kind": "do", "action": "sleep"}, "score": [{"fact": "awake", "to": 10}]},
    {"then": {"kind": "do", "action": "stroll"}, "weight": 0.2}]}"#;

#[test]
fn the_best_choice_runs_until_another_is_clearly_better() {
    let mut run = Run::new(NEEDS);
    run.expect(Running, "stroll");
    run.fact("hunger", 0.25).expect(Running, "");
    run.fact("hunger", 0.5).expect(Running, "-stroll eat");
    run.fact("awake", 5.5).expect(Running, "");
    run.fact("awake", 7.0).expect(Running, "-eat sleep");
    let scores = [1, 3, 5].map(|n| run.memory.score(n).unwrap());
    assert_eq!(scores, [0.5, 0.7, 0.2]);
    assert_eq!(run.memory.score(99), None);
    // The next best is for when it fails, and it isn't tried again.
    run.end("sleep", false).expect(Running, "eat");
    run.fact("awake", 10.0).expect(Running, "");
    run.end("eat", false)
        .end("stroll", false)
        .expect(Failed, "stroll");
    run.end("sleep", true).expect(Done, "sleep");
}

#[test]
fn chance_chooses_once_and_not_in_each_tick() {
    let json = NEEDS.replacen(
        r#""of""#,
        r#""pick": {"kind": "weighted", "among": 2}, "of""#,
        1,
    );
    let mut run = Run::new(&json);
    run.fact("hunger", 0.6).fact("awake", 4.0);
    run.game.chance = 0.7;
    run.expect(Running, "sleep");
    run.game.chance = 0.1;
    run.expect(Running, "");
    run.end("sleep", true).expect(Done, "");
    run.expect(Running, "eat");
    run.fact("hunger", 0.0).expect(Done, "-eat sleep");
}

#[test]
fn a_choice_that_can_not_begin_scores_nothing() {
    let (hit, stand) = (act("hit"), act("stand"));
    let mut run = Run::new(&format!(
        r#"{{"kind": "utility", "of": [
            {{"then": {{"kind": "cooldown", "seconds": 2, "of":
                {{"kind": "when", "if": [{{"fact": "near"}}], "then": {hit}}}}}}},
            {{"then": {stand}, "weight": 0.5}}]}}"#
    ));
    run.expect(Running, "stand");
    run.fact("near", 1.0).expect(Running, "-stand hit");
    run.end("hit", true).expect(Done, "");
    run.expect(Running, "stand").expect(Done, "-stand hit");
}

#[test]
fn memory_is_saved_in_the_middle_of_it() {
    let mut run = Run::new(GUARD);
    run.end("walk", true).fact("enemy", 20.0);
    run.expect(Running, "walk look");
    let text = serde_json::to_string(&run.memory).unwrap();
    let mut memory: Memory = serde_json::from_str(&text).unwrap();
    assert!(memory.fits(&run.tree));
    run.game.log.clear();
    run.tree.tick(&mut memory, &mut run.game, 1.0);
    assert!(run.game.log.is_empty(), "{:?}", run.game.log);
    // Another tree starts at the top.
    let other = Run::new(NEEDS).tree;
    assert!(!memory.fits(&other));
    other.tick(&mut memory, &mut run.game, 1.0);
    assert_eq!(run.game.log.join(" "), "stroll");
}

#[test]
fn what_each_node_did_can_be_shown() {
    let mut run = Run::new(GUARD);
    run.fact("enemy", 9.0).expect(Running, "walk");
    let nodes: Vec<_> = run.tree.nodes().collect();
    let kinds: Vec<_> = nodes.iter().map(|n| (n.depth, n.kind)).collect();
    let when = [(1, "when"), (2, "do"), (1, "when"), (2, "do")];
    assert_eq!(kinds[1..5], when);
    assert_eq!(nodes[7].action.unwrap(), "look");
    let status = |n: usize| run.memory.status(n);
    assert_eq!(status(0), Status::Running);
    assert_eq!([1, 2, 5, 6, 7].map(status), {
        use Status::*;
        [Failed, Idle, Running, Running, Idle]
    });
}

#[test]
fn trees_are_written_as_they_are_read() {
    for json in [GUARD, NEEDS] {
        let node: Node<String, String> = serde_json::from_str(json).unwrap();
        let text = serde_json::to_string(&node).unwrap();
        assert_eq!(
            serde_json::from_str::<Node<String, String>>(&text).unwrap(),
            node
        );
        let same = node
            .clone()
            .try_map(&mut Ok::<_, ()>, &mut Ok::<_, ()>)
            .unwrap();
        assert_eq!(same, node);
    }
}

#[test]
fn lists_can_be_empty_while_a_tree_is_made() {
    for (kind, outcome) in [
        ("sequence", Done),
        ("parallel", Done),
        ("selector", Failed),
        ("utility", Failed),
    ] {
        let mut run = Run::new(&format!(r#"{{"kind": "{kind}", "of": []}}"#));
        run.expect(outcome, "");
    }
}

#[test]
fn mistakes_are_found_where_they_are() {
    let a = act("a");
    let deep = |n: usize| {
        let mut node = Node::<String, String>::action("a".into());
        for _ in 0..n {
            node = Node::Not { of: Box::new(node) };
        }
        Tree::new(node)
    };
    assert!(deep(60).is_ok());
    assert!(deep(5000).is_err());
    for (json, node, what) in [
        (
            format!(r#"{{"kind": "selector", "of": [{a}, {{"kind": "wait", "seconds": -2}}]}}"#),
            2,
            "seconds",
        ),
        (
            format!(r#"{{"kind": "parallel", "needs": 2, "of": [{a}]}}"#),
            0,
            "1 to 1, not 2",
        ),
        (
            r#"{"kind": "wait", "seconds": -1}"#.to_owned(),
            0,
            "seconds",
        ),
        (
            format!(r#"{{"kind": "repeat", "times": 0, "of": {a}}}"#),
            0,
            "0 times",
        ),
        (
            format!(
                r#"{{"kind": "utility", "of": [{{"then": {a}, "score": [{{"fact": "x", "from": 1}}]}}]}}"#
            ),
            1,
            "'from' and 'to'",
        ),
    ] {
        let problem =
            Tree::<String, String>::new(serde_json::from_str(&json).unwrap()).unwrap_err();
        assert_eq!(problem.node, node, "{problem}");
        assert!(problem.what.contains(what), "{problem}");
    }
    let unknown = serde_json::from_str::<Node<String, String>>(r#"{"kind": "jump"}"#);
    assert!(unknown.unwrap_err().to_string().contains("jump"));
}
