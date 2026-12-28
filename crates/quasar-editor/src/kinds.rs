//! Ready-made things to add to a scene: a cube, a lamp, a crate that falls,
//! a character. The list is [`KINDS`]; `node.add` adds one, and the window's
//! **+ Add** shows them.
//!
//! A kind is only a node with components. What is added stays as it is when
//! the list changes, and needs nothing of the editor.
use crate::schema::Schema;
use crate::xform::TRANSFORM;
use quasar_scene::Node;
use serde_json::{Map, Value, json};

/// A thing that can be added to a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    /// The heading it is listed under.
    pub group: &'static str,
    /// What `node.add` calls it, and what new nodes are named after.
    pub id: &'static str,
    /// What people read.
    pub name: &'static str,
    pub about: &'static str,
    /// Its components in JSON. Fields left out have their defaults; the
    /// place in `Transform` is from the spot where it is put.
    components: &'static str,
    /// The node in it, if there is one: its name and its components.
    inside: Option<(&'static str, &'static str)>,
}

/// Everything there is to add, in the order of the menu. A kind that the
/// project has no component for isn't offered.
#[rustfmt::skip]
pub const KINDS: &[Kind] = &[
    kind("Basics", "node", "Empty node", "holds other nodes together, or your own components",
        r#"{"Transform": {}}"#),
    kind("Basics", "camera", "Camera", "what the player sees",
        r#"{"Transform": {"translation": [0, 2, 6]}, "Camera": {}}"#),
    kind("Shapes", "cube", "Cube", "a box",
        r#"{"Transform": {}, "Mesh": {"shape": "cube"}}"#),
    kind("Shapes", "ball", "Ball", "a sphere",
        r#"{"Transform": {}, "Mesh": {"shape": "sphere"}}"#),
    kind("Shapes", "cylinder", "Cylinder", "a post, a pillar or a wheel",
        r#"{"Transform": {}, "Mesh": {"shape": "cylinder"}}"#),
    kind("Shapes", "sign", "Text", "words in the world",
        r#"{"Transform": {}, "Text": {"text": "Text"}}"#),
    kind("Lights and sky", "sun", "Sun", "light from one direction, with shadows",
        r#"{"Transform": {"translation": [0, 5, 0], "rotation": [-0.403, -0.273, -0.127, 0.864]},
            "Light": {"kind": "directional"}}"#),
    kind("Lights and sky", "lamp", "Lamp", "light all around it",
        r#"{"Transform": {"translation": [0, 2, 0]}, "Light": {"kind": "point"}}"#),
    kind("Lights and sky", "spotlight", "Spotlight", "a cone of light",
        r#"{"Transform": {"translation": [0, 4, 0], "rotation": [-0.7071068, 0, 0, 0.7071068]},
            "Light": {"kind": "spot"}}"#),
    kind("Lights and sky", "sky", "Sky", "a sky with clouds",
        r#"{"Transform": {}, "Sky": {}}"#),
    kind("Lights and sky", "real-sky", "Realistic sky", "a sky with the colors that sunlight gets in the air: change the hour for a sunset",
        r#"{"Transform": {}, "Sky": {"air": {}}, "DayTime": {"hour": 9, "day_length": 0}}"#),
    kind("Lights and sky", "lighting", "Realistic light", "makes metal, reflections and light look real in the whole scene",
        r#"{"Transform": {}, "Lighting3d": {}}"#),
    kind("Lights and sky", "reflection-probe", "Reflection probe", "mirrors a room in the smooth things in it, with realistic light",
        r#"{"Transform": {}, "ReflectionProbe": {}}"#),
    kind("Lights and sky", "bounced-light", "Bounced light", "light from walls and floors onto what is beside them, with realistic light",
        r#"{"Transform": {}, "BouncedLight": {}}"#),
    kind("Outdoors", "landscape", "Landscape", "terrain with grass and trees, to shape with the Landscape tool",
        r#"{"Transform": {}, "Terrain": {}, "Foliage": {}}"#),
    kind("Outdoors", "day", "Sky", "a sky in which days pass, with clouds, wind, rain and snow to set",
        r#"{"Transform": {}, "Sky": {}, "DayTime": {"day_length": 1200}, "Atmosphere": {}}"#),
    kind("Outdoors", "water", "Sea", "water without an end",
        r#"{"Transform": {}, "Water": {}}"#),
    kind("Outdoors", "lake", "Lake", "water of a size",
        r#"{"Transform": {}, "Water": {"size": [40, 40], "waves": 0.03}}"#),
    kind("Physics", "floor", "Floor", "a flat ground to stand on",
        r#"{"Transform": {"scale": [20, 1, 20]}, "Mesh": {"shape": "plane", "color": [0.35, 0.4, 0.36, 1]},
            "Collider": {}}"#),
    kind("Physics", "wall", "Wall", "solid, and stays where it is",
        r#"{"Transform": {"scale": [4, 2.5, 0.25]}, "Mesh": {"shape": "cube"}, "Collider": {}}"#),
    kind("Physics", "crate", "Crate", "falls and can be pushed",
        r#"{"Transform": {}, "Mesh": {"shape": "cube", "color": [0.72, 0.5, 0.3, 1]}, "Collider": {},
            "Body": {}}"#),
    kind("Physics", "character", "Character", "walks, jumps and climbs when your code says so",
        r#"{"Transform": {}, "Character": {},
            "Collider": {"shape": {"kind": "capsule", "radius": 0.4, "height": 1.8}, "offset": [0, 0.9, 0]}}"#)
        // Of its own, so that a model can take its place at any size. The
        // character's place is at its feet, where models have it too.
        .with("body", r#"{"Transform": {"translation": [0, 0.9, 0], "scale": [0.8, 1.8, 0.8]},
            "Mesh": {"shape": "cylinder", "color": [0.35, 0.6, 1, 1]}}"#),
    kind("Physics", "trigger", "Trigger area", "notices what is in it (Touching), and stops nothing",
        r#"{"Transform": {"translation": [0, 1, 0]},
            "Collider": {"shape": {"kind": "box", "size": [2, 2, 2]}, "trigger": true}}"#),
    kind("Physics", "navlink", "Way across", "takes agents over a gap, down a ledge or through a door",
        r#"{"Transform": {}, "NavLink": {}}"#),
    kind("2D", "camera2d", "2D camera", "what the player sees",
        r#"{"Transform": {"translation": [0, 0, 100]},
            "Camera": {"projection": {"kind": "orthographic", "height": 12}}}"#),
    kind("2D", "follow2d", "2D follow camera", "put it in what it follows",
        r#"{"Transform": {"translation": [0, 0, 100]}, "FollowCamera": {},
            "Camera": {"projection": {"kind": "orthographic", "height": 12}}}"#),
    kind("2D", "sprite", "Sprite", "a picture, or a plain rectangle",
        r#"{"Transform": {}, "Sprite": {}}"#),
    kind("2D", "tilemap", "Tile map", "a level painted with tiles",
        r#"{"Transform": {}, "TileMap": {}, "Collider": {}}"#),
    kind("2D", "block2d", "Solid block", "a rectangle that stays where it is",
        r#"{"Transform": {}, "Sprite": {"size": [4, 1], "tint": [0.45, 0.5, 0.58, 1]}, "Collider": {}}"#),
    kind("2D", "crate2d", "2D crate", "falls and can be pushed",
        r#"{"Transform": {}, "Sprite": {"tint": [0.72, 0.5, 0.3, 1]}, "Collider": {}, "Body": {}}"#),
    kind("2D", "character2d", "2D character", "walks and jumps when your code says so",
        r#"{"Transform": {}, "Sprite": {"size": [0.8, 1.6], "tint": [0.35, 0.6, 1, 1], "layer": 5},
            "Collider": {"shape": {"kind": "capsule", "radius": 0.4, "height": 1.6}}, "Character": {}}"#),
    kind("2D", "trigger2d", "2D trigger area", "notices what is in it (Touching)",
        r#"{"Transform": {}, "Collider": {"shape": {"kind": "box", "size": [2, 2, 1]}, "trigger": true}}"#),
    kind("2D", "light2d", "2D light", "a lamp for a dark scene (Lighting2d)",
        r#"{"Transform": {}, "Light2d": {}}"#),
    kind("On screen", "panel", "Panel", "puts what is in it in a row or a column",
        r#"{"UiPlace": {"offset": [16, 16]}, "UiPanel": {}}"#),
    kind("On screen", "menu", "Menu", "a panel that keys and gamepads work in",
        r#"{"UiPlace": {"anchor": "center"}, "UiPanel": {"menu": true}}"#),
    kind("On screen", "label", "Label", "words: a score, a title",
        r#"{"UiPlace": {}, "UiLabel": {"text": "Label"}}"#),
    kind("On screen", "button", "Button", "tells your code its action when it is clicked",
        r#"{"UiPlace": {}, "UiButton": {"text": "Button", "action": "button"}}"#),
    kind("On screen", "picture", "Picture", "a picture on the screen",
        r#"{"UiPlace": {"size": [64, 64]}, "UiPicture": {}}"#),
    kind("On screen", "bar", "Bar", "how full something is: health, progress",
        r#"{"UiPlace": {"size": [160, 16]}, "UiBar": {"value": 0.7}}"#),
    kind("On screen", "slider", "Slider", "a number to set by dragging",
        r#"{"UiPlace": {"size": [160, 20]}, "UiSlider": {"action": "slider"}}"#),
    kind("On screen", "toggle", "Toggle", "on or off",
        r#"{"UiPlace": {}, "UiToggle": {"text": "Toggle", "action": "toggle"}}"#),
    kind("On screen", "choice", "Choice", "one of a few words",
        r#"{"UiPlace": {}, "UiChoice": {"options": ["Easy", "Normal", "Hard"], "action": "choice"}}"#),
    kind("On screen", "textbox", "Text box", "words the player types",
        r#"{"UiPlace": {"size": [200, 32]}, "UiTextBox": {"hint": "Your name", "action": "textbox"}}"#),
    kind("Effects", "particles", "Particles", "sparks, smoke or rain",
        r#"{"Transform": {}, "Particles": {}}"#),
    kind("Effects", "sound", "Sound", "heard from where it is",
        r#"{"Transform": {"translation": [0, 1, 0]}, "Sound": {"reach": 12}}"#),
];

const fn kind(
    group: &'static str,
    id: &'static str,
    name: &'static str,
    about: &'static str,
    components: &'static str,
) -> Kind {
    Kind {
        group,
        id,
        name,
        about,
        components,
        inside: None,
    }
}

impl Kind {
    const fn with(mut self, name: &'static str, components: &'static str) -> Self {
        self.inside = Some((name, components));
        self
    }

    /// The node in it, if there is one.
    pub fn inside(&self) -> Option<(&'static str, Map<String, Value>)> {
        let (name, components) = self.inside?;
        let read = serde_json::from_str(components);
        Some((name, read.expect("a test reads every kind")))
    }

    pub fn components(&self) -> Map<String, Value> {
        serde_json::from_str(self.components).expect("a test reads every kind")
    }

    /// A node of this kind, as the icons and shapes know it.
    pub fn node(&self) -> Node {
        Node {
            id: self.id.into(),
            components: self.components().into_iter().collect(),
            ..Node::default()
        }
    }

    /// Whether it doesn't matter where it is, or it is best in the middle of
    /// the world.
    pub(crate) fn anywhere(&self) -> bool {
        matches!(
            self.id,
            "node"
                | "sun"
                | "sky"
                | "lighting"
                | "bounced-light"
                | "reflection-probe"
                | "landscape"
                | "day"
                | "floor"
                | "water"
        )
    }

    /// Whether the project has all its components.
    pub fn fits(&self, schema: &dyn Schema) -> bool {
        let inside = self.inside().map(|(_, parts)| parts).unwrap_or_default();
        (self.components().keys().chain(inside.keys())).all(|name| schema.known(name))
    }
}

pub fn find(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// The kinds for a project whose name, heading or description has `text` in
/// it, the ones that start with it first.
pub fn matching(schema: &dyn Schema, text: &str) -> Vec<&'static Kind> {
    let text = text.trim().to_lowercase();
    let score = |kind: &Kind| {
        let name = kind.name.to_lowercase();
        if name.starts_with(&text) || kind.id.starts_with(&text) {
            Some(0)
        } else if name.contains(&text) {
            Some(1)
        } else {
            let more = [kind.group, kind.about];
            let any = more.iter().any(|t| t.to_lowercase().contains(&text));
            any.then_some(2)
        }
    };
    let fitting = KINDS.iter().filter(|kind| kind.fits(schema));
    let mut found: Vec<(u8, &Kind)> = fitting.filter_map(|k| Some((score(k)?, k))).collect();
    found.sort_by_key(|(score, _)| *score);
    found.into_iter().map(|(_, kind)| kind).collect()
}

/// `components` with the `Transform` that stands at `at`, `low` being the
/// lowest point of the shape around it.
pub(crate) fn placed(
    mut components: Map<String, Value>,
    at: [f32; 3],
    low: f32,
) -> Map<String, Value> {
    if let Some(Value::Object(place)) = components.get_mut(TRANSFORM) {
        let own: [f32; 3] = crate::xform::read_n(place.get("translation"), [0.0; 3]);
        let spot = [at[0] + own[0], at[1] + own[1] - low, at[2] + own[2]];
        let spot = spot.map(|v| (f64::from(v) * 1000.0).round() / 1000.0);
        place.insert("translation".into(), json!(spot));
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataSchema, OpenSchema};

    #[test]
    fn kinds_are_sound_and_only_offered_where_they_work() {
        let mut ids: Vec<&str> = KINDS.iter().map(|k| k.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), KINDS.len());
        for kind in KINDS {
            let place = if kind.group == "On screen" {
                "UiPlace"
            } else {
                TRANSFORM
            };
            assert!(kind.components().contains_key(place), "{}", kind.id);
            assert!(kind.fits(&OpenSchema));
            let inside = kind.inside().map(|(_, parts)| parts).unwrap_or_default();
            for name in kind.components().keys().chain(inside.keys()) {
                assert!(
                    crate::about::about(name).is_some(),
                    "{name} isn't in about.rs"
                );
            }
        }
        let mut schema = DataSchema::default();
        schema.components.insert(TRANSFORM.into(), json!({}));
        schema.components.insert("Light".into(), json!({}));
        let all: Vec<&str> = matching(&schema, "").iter().map(|k| k.id).collect();
        assert_eq!(all, ["node", "sun", "lamp", "spotlight"]);
        assert_eq!(matching(&schema, "spot")[0].id, "spotlight");
        assert_eq!(matching(&OpenSchema, "physics")[0].group, "Physics");
    }

    #[test]
    fn things_stand_on_their_spot() {
        let lamp = find("lamp").unwrap().components();
        let lamp = placed(lamp, [1.0, 3.0, 0.0], 0.0);
        assert_eq!(lamp[TRANSFORM]["translation"], json!([1.0, 5.0, 0.0]));
        let cube = placed(find("cube").unwrap().components(), [0.0, 1.0, 0.0], -0.5);
        assert_eq!(cube[TRANSFORM]["translation"], json!([0.0, 1.5, 0.0]));
    }
}
