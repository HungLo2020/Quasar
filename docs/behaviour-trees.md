# Behaviour trees

A `BehaviourTree` decides what a computer-controlled character does next:
greet the player, fetch ammunition, go back to the patrol. The tree is a
readable `.tree.json` file. What the character *can* do and knows comes from
your game, as Rust functions.

![The tree of a guard next to the running game. What runs is green, and each choice shows its score](assets/editor-behaviour-tree.jpg)

This guard waves when the player comes close, and otherwise walks to a post:

```json
{"kind": "selector", "of": [
  {"kind": "when", "if": [{"fact": "HeroDistance", "below": 3.5}],
   "then": {"kind": "do", "action": "Greet"}},
  {"kind": "do", "action": {"GoTo": {"place": "terrace"}}}
]}
```

Each tick, the `selector` looks for the first part that doesn't fail. While the
hero is far away the `when` fails, so the guard walks. As soon as the hero is
within 3.5 meters, `Greet` takes over and `GoTo` is stopped.

Put the file into your assets and name it on the entity:

```json
"BehaviourTree": { "file": "guard.tree.json" }
```

[Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard)
has the whole guard: [`guard.tree.json`](https://github.com/HungLo2020/Quasar/blob/main/examples/courtyard/assets/figures/guard.tree.json)
and the code for it in [`guard.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/courtyard/src/guard.rs).

## Actions and facts

An action is a type with fields, and a system that does one tick of it. A fact
is the same, with a system that returns a number or a `bool`. Turn on the
feature `behaviour-trees`, and add them to your app:

```rust
use serde::{Deserialize, Serialize};

/// Walks to a place.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GoTo { place: [f32; 3] }

fn go_to(In(go): In<Act<GoTo>>, mut agents: Query<(&mut Agent, &AgentState)>) -> Outcome {
    let Ok((mut agent, state)) = agents.get_mut(go.me) else { return Outcome::Failed };
    agent.go_to(go.place);
    match state.status {
        // From an earlier walk.
        _ if go.step.is_new => Outcome::Running,
        AgentStatus::Arrived => Outcome::Done,
        AgentStatus::Unreachable => Outcome::Failed,
        _ => Outcome::Running,
    }
}

fn stand_still(In(go): In<Act<GoTo>>, mut agents: Query<&mut Agent>) {
    if let Ok(mut agent) = agents.get_mut(go.me) {
        agent.stop();
    }
}

/// How high up someone is.
#[derive(Default, Serialize, Deserialize)]
struct Height;

fn height(In(fact): In<Fact<Height>>, all: Query<&Transform>) -> f32 {
    all.get(fact.me).map_or(0.0, |place| place.translation.y)
}

app.add_plugins(BehaviourTreePlugin)
    .add_action::<GoTo, _, _>(go_to)
    .on_stop::<GoTo, _>(stand_still)
    .add_fact::<Height, _, _>(height);
```

- `me` is the entity, and the fields of the type can be read directly:
  `go.place`.
- An action returns `Outcome::Running` as long as it wants to go on. It is
  `Done` or `Failed` at the end. A system that returns nothing is done after one
  tick, and a `bool` says whether it worked.
- `step` tells whether this is its first tick, how long it has been running, and
  the time since the last tick.
- `on_stop` runs when something else takes over before the action ended. Undo
  there what the action started.
- In the file, an action without fields is just its name. Fields you leave out
  have their default values.

The systems can take any parameters, including `Commands`. If a tree names
something the game doesn't have, or a field is misspelled, the log says so, and
the character does nothing until the file is right. Files are read again when
they change.

A `BehaviourTree` is a [behaviour](behaviours.md), so characters decide one after
the other in the order of their turns, and on the host in multiplayer.
What each one is doing is in `BehaviourTreeState`. It is saved with the game, and
`running()` lists the names of the actions that run.

## The nodes

| Kind | What it does | Fields |
|---|---|---|
| `do` | An action | `action` |
| `sequence` | One part after the other. Fails when one fails | `of` |
| `selector` | The first part that doesn't fail | `of` |
| `when` | Runs `then` if all conditions hold, or else fails | `if`, `then`, `keep`, `interrupt` |
| `utility` | The [choice with the best score](#choosing-by-score) | `of`, `pick`, `sticks` |
| `parallel` | All parts at once. Done when all are, or when `needs` of them are | `of`, `needs` |
| `wait` | Nothing, for some `seconds` | `seconds` |
| `cooldown` | Fails for some `seconds` after `of` has ended | `of`, `seconds` |
| `time_limit` | Fails if `of` takes longer | `of`, `seconds` |
| `repeat` | `of` again and again until it fails, or so many `times` | `of`, `times` |
| `try` | Done when `of` ends, also when it failed | `of` |
| `not` | Done when `of` fails, and the other way round | `of` |

When the whole tree has ended, it starts again in the next tick.

### Conditions

A condition of a `when` names a fact and can have a limit:

```json
{"fact": "Health", "below": 20}
{"fact": {"Sees": {"who": "player"}}}
{"fact": "Alarm", "not": true}
```

Without `above` and `below`, the fact must be true, or not 0. `not` turns the
condition around.

While `then` runs, the conditions are still checked, and it stops when one no
longer holds. Set `"keep": false` to let it finish once it has begun.

In a `selector`, a `when` that comes earlier takes over the moment its
conditions begin to hold. Put what is most important first. Set `"interrupt":
false` for something that can wait until the rest has ended.

## Choosing by score

Fixed priorities don't fit every decision. Should someone eat, sleep or work? It
depends on how hungry and how tired they are, and on how far away the kitchen
is. A `utility` node gives each choice a score and runs the best one:

```json
{"kind": "utility", "of": [
  {"score": [
      {"fact": "Hunger", "from": 20, "to": 100, "curve": {"kind": "power", "exponent": 2}},
      {"fact": {"Distance": {"to": "kitchen"}}, "from": 50, "to": 0}
    ],
    "then": {"kind": "do", "action": "Eat"}},
  {"weight": 0.2,
    "then": {"kind": "do", "action": "Work"}}
]}
```

Each entry of `score` turns a fact into a number from 0 to 1. It is 0 at `from`
and 1 at `to`; `from` can be the larger one, as with the distance here. A
`curve` bends the way in between:

| Curve | |
|---|---|
| `linear` | A straight line, if you don't set one |
| `power` | With an `exponent` above 1 only high values count, below 1 low ones do already |
| `smooth` | Starts and ends gently |
| `logistic` | Changes mostly around `middle`, faster with more `steepness` |
| `step` | 0 below `at`, 1 above |
| `points` | Straight lines through a list of `points` |

Then the numbers become one score for the choice, by its `combine`:

- `product`: all of them matter, and a 0 rules the choice out. The score doesn't
  drop because a choice has more entries than another. This is the default.
- `average`: one can make up for another. Entries can have a `weight`.
- `least`: the lowest number counts.

The score is multiplied by the `weight` of the choice. One without entries scores
its weight, which makes a good fallback.

Choices are scored again every tick, and a better one takes over if it is ahead
by at least `sticks` (0.1 if you don't set it). Raise it for characters who can't
make up their minds. If a choice fails, the next best is tried.

`"pick": {"kind": "weighted", "among": 3}` picks one of the three best at random,
the better ones more often, so that characters in the same place don't all do the
same. The random numbers come from the entity's
[`Dice`](behaviours.md#random-numbers).

## In the editor

Double-click a `.tree.json`, or select an entity with a `BehaviourTree` and
press **Edit tree**. The **Behaviour** panel shows the tree:

- **Add…** puts an action or another node into the selected one. The dialog lists
  the actions of your game.
- **Wrap in…** puts a node around the selected one, for example a `when`, and
  **Unwrap** takes it away again.
- Drag a node to move it.
- To the right are the fields of the selected node, with the actions and facts of
  your game to choose from.

Press **Play**, and the panel shows what the character is doing: the parts that
run are green, those that failed are red, and choices show their scores. If
several entities use the same tree, select the one you want to look at.

Scripts and AI agents can do all of this with the `tree.*`
[actions](editor.md), and `tree.describe` lists the actions and facts of the game.

## How much it costs

On one core of a cloud server, 10,000 guards with a tree of 22 nodes take 0.6 ms
a tick, without the actions and facts of the game. Scoring costs more: 10,000
characters who each weigh 8 choices by 3 facts take 5 ms.

Most characters don't need to decide 20 times a second. With `"every_ticks": 4`,
an entity decides in every fourth tick, and the work is spread over the ticks.
Actions then also run only in those ticks; `step.delta` is the time in between.

## Without components

The `quasar-decide` library, `quasar::decide` with the feature `decide`, has the
same trees without the ECS. Actions and facts can be any types, such as your own
enums, and you implement `Mind` to carry them out:

```rust
use quasar::decide::{Memory, Mind, Node, Outcome, Step, Tree};

enum Action { Open, Shut }
enum Fact { SomeoneNear }

struct Door { open: bool, near: bool }

impl Mind<Action, Fact> for Door {
    fn act(&mut self, action: &Action, _step: Step) -> Outcome {
        self.open = matches!(action, Action::Open);
        Outcome::Running
    }

    fn measure(&mut self, fact: &Fact) -> f32 {
        match fact {
            Fact::SomeoneNear => f32::from(u8::from(self.near)),
        }
    }
}

use quasar::decide::Check;
let tree = Tree::new(Node::Selector { of: vec![
    Node::When {
        conditions: vec![Check::new(Fact::SomeoneNear)],
        then: Some(Box::new(Node::action(Action::Open))),
        keep: true,
        interrupt: true,
    },
    Node::action(Action::Shut),
]})?;

// One tree for all doors, and a memory for each.
let mut memory = Memory::default();
let mut door = Door { open: false, near: true };
tree.tick(&mut memory, &mut door, 0.05);
assert!(door.open);
```

`Node` can be read and written with serde, in the format of the files above.

To score choices without a tree, use `quasar::decide::score`: `Consideration`,
`Curve`, `combine` and `pick`.
