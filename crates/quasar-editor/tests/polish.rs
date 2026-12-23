//! E7: command palette, shortcuts, themes, the stats action and panels,
//! and drawing only when something changed.
use quasar_editor::stats::MemorySample;
use quasar_editor::workbench::{RedrawGate, THEMES, Workbench};
use quasar_editor::{ActionRequest, DataSchema, Editor, EditorAction};
use quasar_scene::Scene;
use quasar_ui::{MonospaceMeasure, Rect, UiInput, Vec2};
use serde_json::json;
use std::sync::Arc;

fn editor() -> Editor {
    let mut s = DataSchema::default();
    s.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    Editor::new(Scene::new("level"), Arc::new(s), ".").unwrap()
}

struct Person {
    bench: Workbench,
    editor: Editor,
}

impl Person {
    fn new() -> Self {
        let mut p = Self {
            bench: Workbench::default(),
            editor: editor(),
        };
        p.frame(UiInput::default());
        p
    }

    fn frame(&mut self, input: UiInput) {
        let out = self.bench.update(
            &mut self.editor,
            &input,
            Rect::new(0.0, 0.0, 1600.0, 960.0),
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    fn key(&mut self, chord: &str) {
        self.bench.shortcut(&mut self.editor, chord);
        self.frame(UiInput::default());
    }

    fn click(&mut self, part: &str) {
        let r = self.bench.part(part).unwrap_or_else(|| panic!("no {part}"));
        let at = Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0);
        for (pressed, released) in [(true, false), (false, true)] {
            self.frame(UiInput {
                pointer: Some(at),
                primary_down: pressed,
                primary_pressed: pressed,
                primary_released: released,
                ..UiInput::default()
            });
        }
        self.frame(UiInput {
            pointer: Some(at),
            ..UiInput::default()
        });
    }

    fn last_action(&self) -> &str {
        &self.editor.log().last().unwrap().action
    }
}

#[test]
fn the_command_palette_runs_an_action_with_arguments() {
    let mut p = Person::new();
    p.key("ctrl+shift+p");
    assert!(p.bench.palette_open());
    p.frame(UiInput {
        text: "camera.zoom factor=0.5".into(),
        ..UiInput::default()
    });
    p.frame(UiInput {
        activate: true,
        ..UiInput::default()
    });
    assert_eq!(p.last_action(), "camera.zoom");
    assert!(!p.bench.palette_open());
    // Escape closes it without doing anything.
    p.key("f1");
    assert!(p.bench.palette_open());
    let before = p.editor.log().len();
    p.key("escape");
    assert!(!p.bench.palette_open());
    assert_eq!(p.editor.log().len(), before);
}

#[test]
fn shortcuts_are_configurable_and_checked() {
    let mut p = Person::new();
    p.editor
        .act(EditorAction::ShortcutSet {
            chord: "Shift+Ctrl+K".into(),
            action: Some("select.all".into()),
        })
        .unwrap();
    assert_eq!(p.editor.state().shortcuts["ctrl+shift+k"], "select.all");
    p.key("ctrl+shift+k");
    assert_eq!(p.last_action(), "select.all");
    // Unknown actions and malformed chords are refused.
    for (chord, action) in [
        ("ctrl+j", "no.such.action"),
        ("ctrl+", "undo"),
        ("ctrl+spcae", "undo"),
        ("ctrl+f13", "undo"),
    ] {
        let refused = p.editor.act(EditorAction::ShortcutSet {
            chord: chord.into(),
            action: Some(action.into()),
        });
        assert!(refused.is_err(), "{chord} {action}");
    }
    for chord in ["ctrl+space", "ctrl+/", "home", "alt+left", "ctrl+num5"] {
        let set = p.editor.act(EditorAction::ShortcutSet {
            chord: chord.into(),
            action: Some("undo".into()),
        });
        assert!(set.is_ok(), "{chord}: {set:?}");
        let clear = EditorAction::ShortcutSet {
            chord: chord.into(),
            action: None,
        };
        p.editor.act(clear).unwrap();
    }
    // No action removes the binding.
    p.editor
        .act(EditorAction::ShortcutSet {
            chord: "ctrl+shift+k".into(),
            action: None,
        })
        .unwrap();
    assert!(p.editor.state().shortcuts.is_empty());
}

#[test]
fn themes_switch_and_unknown_ones_are_refused() {
    let mut p = Person::new();
    for name in THEMES {
        p.editor
            .act(EditorAction::ThemeSet {
                name: (*name).into(),
            })
            .unwrap();
        p.frame(UiInput::default());
    }
    assert_eq!(p.editor.state().theme, "midnight");
    assert!(
        p.editor
            .act(EditorAction::ThemeSet {
                name: "pink".into()
            })
            .is_err()
    );
}

#[test]
fn stats_report_action_times_and_memory() {
    let mut p = Person::new();
    for _ in 0..5 {
        p.editor
            .perform(ActionRequest::new("camera.zoom", json!({"factor": 1.1})))
            .unwrap();
    }
    let stats = p
        .editor
        .perform(ActionRequest::new("stats", json!({})))
        .unwrap();
    assert!(
        stats["actions"]["samples"].as_u64().unwrap() >= 5,
        "{stats}"
    );
    assert!(stats["memory"].is_null());
    p.editor.set_memory_probe(Some(Arc::new(|| MemorySample {
        live_bytes: 1 << 20,
        peak_bytes: 2 << 20,
        allocations: 7,
    })));
    let stats = p
        .editor
        .perform(ActionRequest::new("stats", json!({})))
        .unwrap();
    assert_eq!(stats["memory"]["live_bytes"], 1 << 20);
    // Both panels open and refresh.
    for tab in ["tab:Profiler", "tab:Memory"] {
        p.click(tab);
        for _ in 0..40 {
            p.frame(UiInput::default());
        }
        assert!(p.bench.part(&tab.replace("tab:", "panel:")).is_some());
    }
}

#[test]
fn an_idle_editor_draws_nothing() {
    let mut p = Person::new();
    let mut gate = RedrawGate::default();
    let idle = UiInput {
        pointer: Some(Vec2::new(800.0, 400.0)),
        ..UiInput::default()
    };
    let mut drawn = Vec::new();
    for _ in 0..10 {
        p.frame(idle.clone());
        drawn.push(gate.should_draw(&p.bench, &p.editor, &idle));
    }
    assert_eq!(
        drawn,
        [
            true, true, false, false, false, false, false, false, false, false
        ]
    );
    // An agent's action (no input at all) is drawn.
    p.editor
        .perform(ActionRequest::new("camera.zoom", json!({"factor": 0.5})))
        .unwrap();
    p.frame(idle.clone());
    assert!(gate.should_draw(&p.bench, &p.editor, &idle));
    // So is a click.
    let click = UiInput {
        primary_pressed: true,
        primary_down: true,
        ..idle.clone()
    };
    for _ in 0..3 {
        p.frame(idle.clone());
        gate.should_draw(&p.bench, &p.editor, &idle);
    }
    p.frame(click.clone());
    assert!(gate.should_draw(&p.bench, &p.editor, &click));
}
