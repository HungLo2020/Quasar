//! Asset references in scenes: finding them and renaming assets with every
//! reference fixed.
//!
//! A scene refers to an asset in three ways: a value `{"$asset": "path"}`
//! anywhere inside a component (or a prefab override), a plain string that
//! is the file's whole path (`Mesh.texture`, `{"model": "ship.glb"}`,
//! `Sprite.image`), and a prefab instance's `scene` path. The `Text`
//! component's words are never taken for a path. Paths are relative to the asset root, with `/`
//! separators. Renaming a folder renames every path under it.
//!
//! Sprite sheets, materials, material graphs, particle effects and model files ([`NAMING`])
//! name others the same way. Other files that name assets, such as tile maps and a game's
//! own data, are not looked at.
use crate::command::EditCommand;
use quasar_scene::Scene;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Where a scene refers to an asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reference {
    /// The node.
    pub node: String,
    /// `Component.field.path`, `instance`, or `override KEY`.
    pub place: String,
    /// The path referred to (under the asset, for a folder).
    pub path: String,
}

/// `path` renamed from `from` to `to`, if `path` is `from` or under it.
pub fn renamed(path: &str, from: &str, to: &str) -> Option<String> {
    let from = from.trim_matches('/');
    if path == from {
        return Some(to.trim_matches('/').to_owned());
    }
    path.strip_prefix(from)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(|rest| format!("{}/{rest}", to.trim_matches('/')))
}

fn asset_of(v: &Value) -> Option<&str> {
    match v {
        Value::Object(o) if o.len() == 1 => o.get("$asset")?.as_str(),
        // A field that takes a path as text. Only a file name counts, so a
        // word that happens to be a folder's name is left alone.
        Value::String(s) if s.rsplit('/').next()?.contains('.') => Some(s),
        _ => None,
    }
}

/// Whether `component` (or an override's key, `node:Component.field`)
/// holds words to show, not paths.
fn is_words(component: &str) -> bool {
    let name = component.rsplit(':').next().unwrap_or(component);
    name.split('.').next() == Some("Text")
}

fn find(v: &Value, asset: &str, place: &str, node: &str, out: &mut Vec<Reference>) {
    if let Some(p) = asset_of(v) {
        if renamed(p, asset, asset).is_some() {
            out.push(Reference {
                node: node.to_owned(),
                place: place.to_owned(),
                path: p.to_owned(),
            });
        }
        return;
    }
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                find(v, asset, &format!("{place}.{k}"), node, out);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                find(v, asset, &format!("{place}.{i}"), node, out);
            }
        }
        _ => {}
    }
}

/// Every reference to `asset` (a file or a folder) in `scene`.
pub fn references(scene: &Scene, asset: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    for node in &scene.nodes {
        for (name, value) in node.components.iter().filter(|(n, _)| !is_words(n)) {
            find(value, asset, name, &node.id, &mut out);
        }
        if let Some(instance) = &node.instance {
            if renamed(&instance.scene, asset, asset).is_some() {
                out.push(Reference {
                    node: node.id.clone(),
                    place: "instance".into(),
                    path: instance.scene.clone(),
                });
            }
            for (key, value) in instance.overrides.iter().filter(|(k, _)| !is_words(k)) {
                find(value, asset, &format!("override {key}"), &node.id, &mut out);
            }
        }
    }
    out
}

/// Rewrites asset paths under `v`; returns how many changed.
pub fn rewrite_value(v: &mut Value, from: &str, to: &str) -> usize {
    if let Some(p) = asset_of(v) {
        return match renamed(p, from, to) {
            Some(new) => {
                *v = match v {
                    Value::String(_) => Value::String(new),
                    _ => serde_json::json!({ "$asset": new }),
                };
                1
            }
            None => 0,
        };
    }
    match v {
        Value::Object(o) => o.values_mut().map(|v| rewrite_value(v, from, to)).sum(),
        Value::Array(a) => a.iter_mut().map(|v| rewrite_value(v, from, to)).sum(),
        _ => 0,
    }
}

/// Renames references in a scene in place; returns how many changed.
pub fn rename_in_scene(scene: &mut Scene, from: &str, to: &str) -> usize {
    let mut n = 0;
    for node in &mut scene.nodes {
        for (name, value) in &mut node.components {
            if !is_words(name) {
                n += rewrite_value(value, from, to);
            }
        }
        if let Some(instance) = &mut node.instance {
            if let Some(new) = renamed(&instance.scene, from, to) {
                instance.scene = new;
                n += 1;
            }
            for (key, value) in &mut instance.overrides {
                if !is_words(key) {
                    n += rewrite_value(value, from, to);
                }
            }
        }
    }
    n
}

/// The edit commands that rename references in an open document.
pub fn rename_commands(scene: &Scene, from: &str, to: &str) -> Vec<EditCommand> {
    let mut out = Vec::new();
    for node in &scene.nodes {
        for (name, value) in node.components.iter().filter(|(n, _)| !is_words(n)) {
            let mut v = value.clone();
            if rewrite_value(&mut v, from, to) > 0 {
                out.push(EditCommand::SetComponent {
                    id: node.id.clone(),
                    component: name.clone(),
                    value: v,
                });
            }
        }
        if let Some(instance) = &node.instance {
            if let Some(new) = renamed(&instance.scene, from, to) {
                out.push(EditCommand::SetInstance {
                    id: node.id.clone(),
                    scene: Some(new),
                });
            }
            for (key, value) in instance.overrides.iter().filter(|(k, _)| !is_words(k)) {
                let mut v = value.clone();
                if rewrite_value(&mut v, from, to) > 0 {
                    out.push(EditCommand::SetOverride {
                        id: node.id.clone(),
                        key: key.clone(),
                        value: Some(v),
                    });
                }
            }
        }
    }
    out
}

/// The ends of the asset files, besides scenes, whose references are found
/// and renamed.
pub const NAMING: [&str; 5] = [
    ".sprites.json",
    ".material.json",
    ".particles.json",
    ".model.json",
    ".shader.json",
];

/// Every reference to `asset` in the text of an asset file ([`NAMING`]).
pub fn references_in_file(text: &str, asset: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    if let Ok(value) = serde_json::from_str(text) {
        find(&value, asset, "", "", &mut out);
    }
    for reference in &mut out {
        reference.place = reference.place.trim_start_matches('.').to_owned();
    }
    out
}

/// The text of an asset file ([`NAMING`]) with its references renamed, and
/// how many there were; `None` without any. The rest of the text stays as the
/// person wrote it.
pub fn rename_in_file(text: &str, from: &str, to: &str) -> Option<(String, usize)> {
    let mut value: Value = serde_json::from_str(text).ok()?;
    let n = rewrite_value(&mut value, from, to);
    if n == 0 {
        return None;
    }
    let quoted = |path: &str| Value::from(path).to_string();
    let mut renamed_text = text.to_owned();
    for old in references_in_file(text, from) {
        if let Some(new) = renamed(&old.path, from, to) {
            renamed_text = renamed_text.replace(&quoted(&old.path), &quoted(&new));
        }
    }
    // A path can be spelled with escapes.
    let same = serde_json::from_str(&renamed_text).is_ok_and(|v: Value| v == value);
    let text = match same {
        true => renamed_text,
        false => format!("{value:#}\n"),
    };
    Some((text, n))
}

/// Scene files (`*.scene.json`) under `root`, skipping hidden folders,
/// `target` and `node_modules`; sorted.
pub fn scene_files(root: &Path) -> Vec<PathBuf> {
    files_ending(root, &[".scene.json"])
}

/// The files under `root` with one of these ends, as [`scene_files`].
pub(crate) fn files_ending(root: &Path, ends: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, ends: &[&str], depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if depth < 32 && name != "target" && name != "node_modules" {
                    walk(&path, ends, depth + 1, out);
                }
            } else if ends.iter().any(|end| name.ends_with(end)) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, ends, 0, &mut out);
    out.sort();
    out
}

/// Checks an asset path given to an action: relative, `/`-separated,
/// without `..`.
pub fn clean_asset_path(path: &str) -> Result<String, String> {
    let clean = path.trim().trim_matches('/').replace('\\', "/");
    if clean.is_empty() {
        return Err("an asset path is required".into());
    }
    if clean
        .split('/')
        .any(|p| p == ".." || p == "." || p.is_empty())
        || Path::new(&clean).is_absolute()
    {
        return Err(format!("'{path}' must be a path inside the asset root"));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renames_files_and_folders_but_not_lookalikes() {
        assert_eq!(
            renamed("props/a.png", "props", "models").as_deref(),
            Some("models/a.png")
        );
        assert_eq!(
            renamed("props", "props", "models").as_deref(),
            Some("models")
        );
        assert_eq!(renamed("propsx/a.png", "props", "models"), None);
        let mut v = json!({"list": [{"$asset": "props/a.png"}, {"$asset": "other.png"}], "n": 3});
        assert_eq!(rewrite_value(&mut v, "props", "models"), 1);
        assert_eq!(v["list"][0], json!({"$asset": "models/a.png"}));
        // Plain paths, as Quasar's own components have them.
        let mut v =
            json!({"shape": {"model": "props/a.glb"}, "texture": "props/a.png", "tag": "props"});
        assert_eq!(rewrite_value(&mut v, "props", "models"), 2);
        assert_eq!(
            v,
            json!({"shape": {"model": "models/a.glb"}, "texture": "models/a.png", "tag": "props"})
        );
        assert!(is_words("sign:Text.text") && is_words("Text") && !is_words("a:Mesh.texture"));
        assert!(clean_asset_path("../x").is_err());
        assert_eq!(clean_asset_path("/a/b.png/").unwrap(), "a/b.png");
    }

    #[test]
    fn asset_files_keep_their_text_but_for_the_path() {
        let text = "{ \"image\": \"a/hero.png\",\n  \"frame\": [16, 16] }\n";
        let found = references_in_file(text, "a");
        assert_eq!((found[0].place.as_str(), found.len()), ("image", 1));
        let (now, n) = rename_in_file(text, "a", "b/c").unwrap();
        assert_eq!((now, n), (text.replace("a/hero", "b/c/hero"), 1));
        assert_eq!(rename_in_file(text, "b", "c"), None);
        let escaped = r#"{"image": "a\/hero.png"}"#;
        assert!(
            rename_in_file(escaped, "a", "b")
                .unwrap()
                .0
                .contains("b/hero.png")
        );
    }
}
