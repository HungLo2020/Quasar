//! Screenshots of the workbench mid-interaction (an open menu, a tab being
//! dragged to a new place, a maximized panel, each theme), for reviewing
//! the look by eye. Writes PNGs to `$QUASAR_TOUR_DIR` (default: a temp
//! dir); needs a Vulkan device (`--include-ignored`).
#![cfg(feature = "gui")]
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::Scene;
use quasar_ui::{ButtonState, PointerButton, Rect, UiInput, Vec2};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: (u32, u32) = (1600, 960);

struct Tour {
    bench: Workbench,
    editor: Editor,
    measure: quasar_ui::ShapedTextMeasure,
    dir: PathBuf,
}

impl Tour {
    fn new() -> Self {
        let mut s = DataSchema::default();
        s.components.insert(
            "Transform".into(),
            json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
        );
        s.components.insert("Spin".into(), json!({"speed": 1.0}));
        s.components.insert(
            "Pickup".into(),
            json!({"points": 10, "color": [1.0, 0.85, 0.1]}),
        );
        let mut editor = Editor::new(
            Scene::new("level"),
            Arc::new(s),
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixture/assets"),
        )
        .unwrap();
        let script = r#"
{"action": "node.create", "args": {"id": "spinner", "components": {"Transform": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}, "Spin": {"speed": 1.5}}}}
{"action": "node.create", "args": {"id": "coin", "parent": "spinner", "components": {"Transform": {"translation": [2, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}, "Pickup": {"points": 25, "color": [1, 0.85, 0.1]}}}}
{"action": "select", "args": {"ids": ["coin"]}}
"#;
        for r in ActionRequest::parse_lines(script).unwrap() {
            editor.perform(r).unwrap();
        }
        let dir = std::env::var_os("QUASAR_TOUR_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("quasar-ui-tour"));
        std::fs::create_dir_all(&dir).unwrap();
        let (measure, _) = quasar_editor::gui::editor_text().unwrap();
        let mut t = Self {
            bench: Workbench::default(),
            editor,
            measure,
            dir,
        };
        t.frame(UiInput::default());
        t
    }

    fn frame(&mut self, input: UiInput) {
        let rect = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
        let out = self.bench.update(
            &mut self.editor,
            &input,
            rect,
            1.0,
            &self.measure,
            1.0 / 60.0,
        );
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    fn at(&self, part: &str) -> Vec2 {
        let r = self
            .bench
            .part(part)
            .unwrap_or_else(|| panic!("{part} is not on screen"));
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    fn pointer(&mut self, at: Vec2, down: bool, pressed: bool, released: bool) {
        self.frame(
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(
                PointerButton::Primary,
                ButtonState {
                    down,
                    pressed,
                    released,
                },
            ),
        );
    }

    fn click(&mut self, part: &str) {
        let at = self.at(part);
        self.pointer(at, false, false, false);
        self.pointer(at, true, true, false);
        self.pointer(at, false, false, true);
        self.pointer(at, false, false, false);
    }

    /// Lets a double click's time pass.
    fn wait(&mut self) {
        for _ in 0..60 {
            self.pointer(Vec2::new(1.0, 959.0), false, false, false);
        }
    }

    /// Presses on `part` and moves to `to` without releasing.
    fn hold_drag(&mut self, part: &str, to: Vec2) {
        let from = self.at(part);
        self.pointer(from, false, false, false);
        self.pointer(from, true, true, false);
        for k in 1..=6 {
            let t = k as f32 / 6.0;
            self.pointer(from + (to - from) * t, true, false, false);
        }
    }

    fn release(&mut self, at: Vec2) {
        self.pointer(at, false, false, true);
        self.pointer(at, false, false, false);
    }

    fn shot(&mut self, name: &str) {
        let path = self.dir.join(format!("{name}.png"));
        quasar_editor::gui::render_workbench(
            &mut self.bench,
            &self.editor,
            SIZE,
            1.0,
            &path,
            &Default::default(),
        )
        .unwrap();
        eprintln!("wrote {}", path.display());
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn tour() {
    let mut t = Tour::new();
    t.shot("01-workbench");
    t.click("menu:Window");
    t.shot("02-window-menu");
    t.click("menu:Window");
    t.click("menu:View");
    t.shot("03-view-menu");
    t.click("menu:View");
    // Drag the Terminal tab to the right edge of the window.
    t.click("tab:Terminal");
    t.wait();
    t.hold_drag("tab:Terminal", Vec2::new(1592.0, 480.0));
    t.shot("04-drag-to-right-edge");
    t.release(Vec2::new(1592.0, 480.0));
    t.shot("05-terminal-on-the-right");
    // Drag History onto the bottom half of the Inspector.
    let inspector = t.bench.part("panel:Inspector").unwrap();
    let target = Vec2::new(
        inspector.x + inspector.width / 2.0,
        inspector.y + inspector.height * 0.9,
    );
    t.hold_drag("tab:History", target);
    t.shot("06-drag-under-inspector");
    t.release(target);
    // Hover a splitter.
    let s = t.at("splitter:0");
    t.pointer(s, false, false, false);
    t.shot("07-splitter-hover");
    // Maximize the viewport.
    t.bench.shortcut(&mut t.editor, "ctrl+m");
    t.frame(UiInput::default());
    t.shot("08-maximized");
    t.bench.shortcut(&mut t.editor, "ctrl+m");
    for theme in ["light", "midnight"] {
        t.editor
            .perform(ActionRequest::new("theme.set", json!({"name": theme})))
            .unwrap();
        t.frame(UiInput::default());
        t.shot(&format!("09-theme-{theme}"));
    }
}
