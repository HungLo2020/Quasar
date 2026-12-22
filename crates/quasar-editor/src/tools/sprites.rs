//! Sprite sheets (`.sprites.json`, feature `tools`): how a picture is cut
//! into frames, and the clips made of them.
//!
//! Actions (undoable, on the active document unless `path` is given; `clip`
//! is the selected clip unless given, `at` a place in the clip, from 0):
//!
//! - `sprites.frames {width?, height?, margin?, spacing?, columns?, count?}`:
//!   how the picture is cut. A clip of all frames stays one; other clips
//!   lose the frames that are gone.
//! - `sprites.clip.add {name?, frames?, fps?}`, `sprites.clip.set {clip?,
//!   name?, frames?, fps?}`, `sprites.clip.remove {clip?}`
//! - `sprites.frame.add {clip?, frame, at?}`, `sprites.frame.remove {clip?,
//!   at}`, `sprites.frame.move {clip?, at, to}`, `sprites.frame.set {clip?,
//!   at, event?, seconds?}`
//! - `sprites.use {node?, clip?}`: the sheet and the clip on a node with a
//!   `Sprite`.
//!
//! Not undoable: `sprites.select {clip?, at?}`. `asset.sheet` makes the first
//! sheet of a picture.
use super::doc_path;
use crate::assets::{SHEET, picture_size, sheet_text};
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_components::{SpriteClip, SpriteSheet};
use quasar_ui::property::PropertyValue;
use serde_json::{Value, json};
use std::any::Any;
use std::path::PathBuf;

pub const KIND: &str = "sprite-sheet";
/// The panel's title, and the state key of what is selected
/// (`{"clip": name, "at": place}`).
pub const PANEL: &str = "Sprites";
const SELECTED: &str = "sprites";

/// An open sprite sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetDoc {
    /// As its file has it.
    pub sheet: SpriteSheet,
    /// The asset folder.
    root: PathBuf,
}

impl SheetDoc {
    fn new(sheet: SpriteSheet, file: &std::path::Path) -> Self {
        // The picture's path starts at the asset folder, which is one of the
        // folders the sheet is in.
        let mut folders = file.ancestors().skip(1);
        let near = file.parent().unwrap_or(file).to_owned();
        let root = folders.find(|f| f.join(&sheet.image).is_file());
        Self {
            root: root.map_or(near, |r| r.to_owned()),
            sheet,
        }
    }

    pub fn picture(&self) -> PathBuf {
        self.root.join(&self.sheet.image)
    }

    /// The sheet with its columns and count worked out.
    fn cut(&self, mut sheet: SpriteSheet) -> Result<SpriteSheet, String> {
        let (w, h) = picture_size(&self.picture())
            .ok_or_else(|| format!("{}: not a picture", sheet.image))?;
        sheet.fit([w, h])?;
        Ok(sheet)
    }
}

impl Document for SheetDoc {
    /// `{"sheet": <the whole sheet>}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let sheet = op.get("sheet").ok_or("a sprite sheet op has 'sheet'")?;
        let sheet: SpriteSheet =
            serde_json::from_value(sheet.clone()).map_err(|e| e.to_string())?;
        if sheet == self.sheet {
            return Ok(Value::Null);
        }
        let old = serde_json::to_value(&self.sheet).map_err(|e| e.to_string())?;
        self.sheet = sheet;
        Ok(json!({ "sheet": old }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(sheet_text(&self.sheet).into_bytes())
    }

    fn summary(&self) -> Value {
        let clips: Vec<Value> = (self.sheet.clips.iter())
            .map(|(name, c)| json!({"name": name, "frames": c.frames, "seconds": c.duration()}))
            .collect();
        let frames = self.cut(self.sheet.clone()).map(|s| match s.areas.len() {
            0 => s.count as usize,
            areas => areas,
        });
        json!({
            "image": self.sheet.image,
            "frame": self.sheet.frame,
            "frames": frames.as_ref().ok(),
            "problem": frames.as_ref().err(),
            "clips": clips,
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a SheetDoc, String> {
    match doc_path(args) {
        Some(p) => (editor.documents()).get_as::<SheetDoc>(&crate::docs::clean_path(p)?),
        None => editor.active_as::<SheetDoc>().map(|(_, d)| d),
    }
    .ok_or_else(|| "open a sprite sheet first (doc.open a .sprites.json)".into())
}

/// Changes the sheet as one step to undo. What does not fit the picture is
/// refused.
fn edit(
    editor: &mut Editor,
    args: &Value,
    change: impl FnOnce(&mut SpriteSheet) -> Result<(), String>,
) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let mut sheet = doc.sheet.clone();
    change(&mut sheet)?;
    doc.cut(sheet.clone())?;
    let sheet = serde_json::to_value(&sheet).map_err(|e| e.to_string())?;
    editor.edit_document(doc_path(args), &json!({ "sheet": sheet }))
}

/// The selected clip's index and the selected place in it.
fn selected(editor: &Editor, sheet: &SpriteSheet) -> Option<(usize, usize)> {
    let now = editor.tool_settings(SELECTED);
    let name = now.get("clip").and_then(Value::as_str);
    let clip = name.and_then(|name| sheet.clips.iter().position(|(n, _)| n == name));
    let at = now.get("at").and_then(Value::as_u64).unwrap_or(0) as usize;
    let clip = clip.or((!sheet.clips.is_empty()).then_some(0))?;
    let last = sheet.clips[clip].1.frames.len().saturating_sub(1);
    Some((clip, at.min(last)))
}

fn select(editor: &mut Editor, clip: &str, at: usize) -> Result<Value, String> {
    editor.set_tool_settings(SELECTED, json!({"clip": clip, "at": at}))
}

fn whole(args: &Value, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => (v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a whole number")),
    }
}

fn place(args: &Value, key: &str) -> Result<usize, String> {
    whole(args, key)?
        .map(|n| n as usize)
        .ok_or_else(|| format!("'{key}' is required"))
}

/// The name of the clip an action is about.
fn clip_name(editor: &Editor, args: &Value) -> Result<String, String> {
    if let Some(name) = args.get("clip").and_then(Value::as_str) {
        return Ok(name.to_owned());
    }
    let sheet = &doc_for(editor, args)?.sheet;
    let (clip, _) = selected(editor, sheet).ok_or("the sheet has no clips")?;
    Ok(sheet.clips[clip].0.clone())
}

fn clip_mut<'a>(sheet: &'a mut SpriteSheet, name: &str) -> Result<&'a mut SpriteClip, String> {
    let mut clips = sheet.clips.iter_mut();
    let clip = clips.find(|(n, _)| n == name);
    clip.map(|(_, clip)| clip)
        .ok_or_else(|| format!("no clip '{name}'"))
}

fn frames_of(args: &Value) -> Result<Option<Vec<u32>>, String> {
    let read = |v: &Value| serde_json::from_value(v.clone()).map_err(|e| format!("'frames': {e}"));
    args.get("frames").map(read).transpose()
}

fn fps_of(args: &Value) -> Result<Option<f32>, String> {
    match args.get("fps").map(Value::as_f64) {
        None => Ok(None),
        Some(Some(fps)) if fps > 0.0 && fps <= 1000.0 => Ok(Some(fps as f32)),
        _ => Err("'fps' must be more than 0".into()),
    }
}

/// How long each frame shows, where a clip says that at all.
fn all_times(clip: &SpriteClip) -> Vec<f32> {
    let Some(last) = clip.times.last().copied() else {
        return Vec::new();
    };
    let mut times = clip.times.clone();
    times.resize(clip.frames.len(), last);
    times
}

/// Changes the order of a clip's frames; what belongs to a frame goes with
/// it. `order` gives for each new place the old one, or a new frame.
fn reorder(clip: &mut SpriteClip, order: &[Result<usize, u32>]) {
    let times = all_times(clip);
    let old = std::mem::take(clip);
    clip.fps = old.fps;
    for (at, from) in order.iter().enumerate() {
        // A new frame shows as long as the one before it.
        let like = match from {
            Ok(from) => *from,
            Err(_) => (at.saturating_sub(1)).min(old.frames.len().saturating_sub(1)),
        };
        clip.frames.push(match from {
            Ok(from) => old.frames[*from],
            Err(frame) => *frame,
        });
        if let Some(time) = times.get(like) {
            clip.times.push(*time);
        }
        if let Ok(from) = from
            && let Some(event) = old.events.get(&(*from as u32))
        {
            clip.events.insert(at as u32, event.clone());
        }
    }
    trim_times(clip);
}

/// The last time counts for the frames after it, so it needs saying once.
fn trim_times(clip: &mut SpriteClip) {
    while let [.., a, b] = clip.times[..]
        && a == b
    {
        clip.times.pop();
    }
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpritesPlugin;

impl EditorPlugin for SpritesPlugin {
    fn name(&self) -> &str {
        "sprites"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let load = |file: &std::path::Path, bytes: &[u8]| {
            let sheet = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(SheetDoc::new(sheet, file)) as Box<dyn Document>)
        };
        editor.register_document(
            DocumentKind::new(KIND, SHEET, load)
                .with_panel(PANEL)
                .live(),
        )?;
        let args = |properties: Value, required: &[&str]| {
            let mut properties = properties;
            properties["path"] = json!({"type": "string"});
            json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
        };
        let (int, text, number) = (
            json!({"type": "integer", "minimum": 0}),
            json!({"type": "string"}),
            json!({"type": "number"}),
        );
        let list = json!({"type": "array", "items": int});
        editor.register_action(
            ActionInfo::new(
                "sprites.frames",
                "Says how a sprite sheet's picture is cut into frames, in pixels; undoable. A clip of all frames stays one, other clips lose the frames that are gone.",
                args(json!({"width": int, "height": int, "margin": int, "spacing": int, "columns": int, "count": int}), &[]),
                false,
            ),
            cut_frames,
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.clip.add",
                "Adds a clip to a sprite sheet and selects it; undoable. It has frame 0 unless `frames` says others.",
                args(json!({"name": text, "frames": list, "fps": number}), &[]),
                false,
            ),
            |editor, args| {
                let sheet = &doc_for(editor, args)?.sheet;
                let taken = |name: &str| sheet.clips.iter().any(|(n, _)| n == name);
                let name = match args.get("name").and_then(Value::as_str) {
                    Some("") => return Err("a clip needs a name".into()),
                    Some(name) if taken(name) => return Err(format!("there is a clip '{name}'")),
                    Some(name) => name.to_owned(),
                    None => (1..)
                        .map(|i| format!("clip{i}"))
                        .find(|n| !taken(n))
                        .unwrap_or_default(),
                };
                let mut clip = SpriteClip {
                    frames: frames_of(args)?.unwrap_or_else(|| vec![0]),
                    ..Default::default()
                };
                if let Some(fps) = fps_of(args)? {
                    clip.fps = fps;
                }
                edit(editor, args, |sheet| {
                    sheet.clips.push((name.clone(), clip));
                    Ok(())
                })?;
                select(editor, &name, 0)?;
                Ok(json!({ "clip": name }))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.clip.set",
                "Changes a clip's name, frames or frames a second; undoable. A new `fps` counts for all its frames.",
                args(json!({"clip": text, "name": text, "frames": list, "fps": number}), &[]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                let (frames, fps) = (frames_of(args)?, fps_of(args)?);
                let name = args.get("name").and_then(Value::as_str).map(str::trim);
                let result = edit(editor, args, |sheet| {
                    let taken = |n: &str| n != clip && sheet.clips.iter().any(|(c, _)| c == n);
                    match name {
                        Some("") => return Err("a clip needs a name".into()),
                        Some(name) if taken(name) => {
                            return Err(format!("there is a clip '{name}'"));
                        }
                        _ => {}
                    }
                    let now = clip_mut(sheet, &clip)?;
                    if let Some(frames) = frames {
                        let end = frames.len();
                        now.frames = frames;
                        now.times.truncate(end);
                        now.events.retain(|at, _| (*at as usize) < end);
                    }
                    if let Some(fps) = fps {
                        now.fps = fps;
                        now.times.clear();
                    }
                    if let Some(name) = name {
                        for (n, _) in sheet.clips.iter_mut().filter(|(n, _)| *n == clip) {
                            *n = name.to_owned();
                        }
                    }
                    Ok(())
                })?;
                if let Some(name) = name {
                    select(editor, name, 0)?;
                }
                Ok(result)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.clip.remove",
                "Removes a clip from a sprite sheet; undoable.",
                args(json!({ "clip": text }), &[]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                edit(editor, args, |sheet| {
                    clip_mut(sheet, &clip)?;
                    sheet.clips.retain(|(n, _)| *n != clip);
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.frame.add",
                "Puts a frame of the picture into a clip, at the end unless `at` gives a place; undoable.",
                args(json!({"clip": text, "frame": int, "at": int}), &["frame"]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                let frame = whole(args, "frame")?.ok_or("'frame' is required")?;
                let at = whole(args, "at")?;
                let mut to = 0;
                let result = edit(editor, args, |sheet| {
                    let clip = clip_mut(sheet, &clip)?;
                    let end = clip.frames.len();
                    to = at.map_or(end, |at| (at as usize).min(end));
                    let mut order: Vec<_> = (0..end).map(Ok).collect();
                    order.insert(to, Err(frame));
                    reorder(clip, &order);
                    Ok(())
                })?;
                select(editor, &clip, to)?;
                Ok(result)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.frame.remove",
                "Takes the frame at a place out of a clip; undoable. The last one stays: remove the clip instead.",
                args(json!({"clip": text, "at": int}), &["at"]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                let at = place(args, "at")?;
                let result = edit(editor, args, |sheet| {
                    let clip = clip_mut(sheet, &clip)?;
                    if clip.frames.len() == 1 {
                        return Err("a clip needs a frame; remove the clip instead".into());
                    }
                    let mut order: Vec<_> = (0..clip.frames.len()).map(Ok).collect();
                    if at >= order.len() {
                        return Err(format!("the clip has {} frames", order.len()));
                    }
                    let _ = order.remove(at);
                    reorder(clip, &order);
                    Ok(())
                })?;
                select(editor, &clip, at.saturating_sub(1))?;
                Ok(result)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.frame.move",
                "Moves a frame of a clip to another place in it; undoable.",
                args(json!({"clip": text, "at": int, "to": int}), &["at", "to"]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                let (at, to) = (place(args, "at")?, place(args, "to")?);
                let result = edit(editor, args, |sheet| {
                    let clip = clip_mut(sheet, &clip)?;
                    let mut order: Vec<_> = (0..clip.frames.len()).map(Ok).collect();
                    if at >= order.len() || to >= order.len() {
                        return Err(format!("the clip has {} frames", order.len()));
                    }
                    let moved = order.remove(at);
                    order.insert(to, moved);
                    reorder(clip, &order);
                    Ok(())
                })?;
                select(editor, &clip, to)?;
                Ok(result)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.frame.set",
                "Says what a frame of a clip tells the game (`event`, empty for nothing) and how many `seconds` it shows; undoable.",
                args(json!({"clip": text, "at": int, "event": text, "seconds": number}), &["at"]),
                false,
            ),
            |editor, args| {
                let clip = clip_name(editor, args)?;
                let at = place(args, "at")?;
                let event = args.get("event").and_then(Value::as_str).map(str::trim);
                let seconds = match args.get("seconds").map(Value::as_f64) {
                    None => None,
                    Some(Some(s)) if s > 0.0 => Some(s as f32),
                    _ => return Err("'seconds' must be more than 0".into()),
                };
                edit(editor, args, |sheet| {
                    let clip = clip_mut(sheet, &clip)?;
                    if at >= clip.frames.len() {
                        return Err(format!("the clip has {} frames", clip.frames.len()));
                    }
                    match event {
                        Some("") => {
                            clip.events.remove(&(at as u32));
                        }
                        Some(event) => {
                            clip.events.insert(at as u32, event.to_owned());
                        }
                        None => {}
                    }
                    if let Some(seconds) = seconds {
                        clip.times = match all_times(clip) {
                            times if times.is_empty() => {
                                vec![1.0 / clip.fps; clip.frames.len()]
                            }
                            times => times,
                        };
                        clip.times[at] = seconds;
                        trim_times(clip);
                    }
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.select",
                "Selects a clip of the open sprite sheet, and a place in it.",
                args(json!({"clip": text, "at": int}), &[]),
                false,
            ),
            |editor, args| {
                let name = clip_name(editor, args)?;
                let sheet = &doc_for(editor, args)?.sheet;
                if !sheet.clips.iter().any(|(n, _)| *n == name) {
                    return Err(format!("no clip '{name}'"));
                }
                let at = whole(args, "at")?.unwrap_or(0) as usize;
                select(editor, &name, at)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "sprites.use",
                "Shows a sprite sheet and one of its clips on a node (the selected one unless given) with a `Sprite`; undoable.",
                args(json!({"node": text, "clip": text}), &[]),
                false,
            ),
            use_sheet,
        )?;
        editor.add_panel(Panel::new(PANEL, panel));
        editor.add_inspector("Sprite", inspector);
        Ok(())
    }
}

fn cut_frames(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let before = doc.cut(doc.sheet.clone()).ok();
    let mut sheet = doc.sheet.clone();
    if !sheet.areas.is_empty() {
        return Err("this sheet gives the area of every frame (`areas`), not one size".into());
    }
    let [w, h] = sheet.frame;
    sheet.frame = [
        whole(args, "width")?.unwrap_or(w),
        whole(args, "height")?.unwrap_or(h),
    ];
    for (key, field) in [
        ("margin", &mut sheet.margin),
        ("spacing", &mut sheet.spacing),
        ("columns", &mut sheet.columns),
        ("count", &mut sheet.count),
    ] {
        if let Some(value) = whole(args, key)? {
            *field = value;
        }
    }
    let count = doc
        .cut(SpriteSheet {
            clips: Vec::new(),
            ..sheet.clone()
        })?
        .count;
    let mut gone = 0;
    for (_, clip) in &mut sheet.clips {
        let all = |n: u32| (0..n).collect::<Vec<_>>();
        if before.as_ref().is_some_and(|b| clip.frames == all(b.count)) {
            clip.frames = all(count);
            clip.times.truncate(count as usize);
            clip.events.retain(|at, _| *at < count);
            continue;
        }
        let keep: Vec<_> = (0..clip.frames.len())
            .filter(|i| clip.frames[*i] < count)
            .map(Ok)
            .collect();
        gone += clip.frames.len() - keep.len();
        if keep.is_empty() {
            reorder(clip, &[Err(0)]);
        } else if keep.len() < clip.frames.len() {
            reorder(clip, &keep);
        }
    }
    edit(editor, args, |now| {
        *now = sheet;
        Ok(())
    })?;
    Ok(json!({"frames": count, "removed_from_clips": gone}))
}

fn use_sheet(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    doc_for(editor, args)?;
    let path = match doc_path(args) {
        Some(p) => crate::docs::clean_path(p)?,
        None => editor.state().document.clone().unwrap_or_default(),
    };
    let node = args.get("node").and_then(Value::as_str);
    let id = node
        .or(editor.state().primary())
        .ok_or("select a node with a Sprite")?
        .to_owned();
    let clip = clip_name(editor, args).ok();
    let has = |component: &str| {
        (editor.scene().node(&id)).is_some_and(|n| n.components.contains_key(component))
    };
    if !has("Sprite") {
        return Err(format!("{id} has no Sprite"));
    }
    let mut commands = editor.show_picture(&id, &path);
    match clip {
        Some(clip) if has("Animation") => commands.push(EditCommand::SetField {
            address: format!("{id}:Animation.clip"),
            value: json!(clip),
        }),
        Some(clip) if editor.schema().known("Animation") => {
            let fields = json!({ "clip": clip });
            let value = match editor.schema().default_value("Animation") {
                Some(default) => crate::choices::with_defaults(default, &fields),
                None => fields,
            };
            commands.push(EditCommand::SetComponent {
                id: id.clone(),
                component: "Animation".into(),
                value,
            });
        }
        _ => {}
    }
    editor.edit(commands)
}

/// `size` as large as fits in `room` by `room`, by whole steps if it grows.
fn fitted([w, h]: [u32; 2], room: f32) -> [f32; 2] {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = room / w.max(h);
    let scale = if scale > 1.0 { scale.floor() } else { scale };
    [w * scale, h * scale]
}

/// The button of a node's sprite that opens or makes its sheet.
fn inspector(_: &Editor, _: &str, value: &Value) -> Vec<PanelItem> {
    let image = value["image"].as_str().unwrap_or_default();
    if image.ends_with(SHEET) {
        let open = ActionRequest::new("doc.open", json!({ "path": image }));
        vec![PanelItem::button("Edit frames and clips", open)]
    } else if crate::assets::is_picture(image) {
        let make = ActionRequest::new("asset.sheet", json!({ "path": image }));
        vec![PanelItem::ask("Cut into frames…", make)]
    } else {
        Vec::new()
    }
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let Some((path, doc)) = editor.active_as::<SheetDoc>() else {
        return vec![
            PanelItem::heading("Sprite sheets"),
            PanelItem::text("Double-click a .sprites.json in Assets to edit it here."),
            PanelItem::text("Right-click a picture there to cut it into frames."),
        ];
    };
    let act = |action: &str, args: Value| ActionRequest::new(action, args);
    let whole = |value: u32| PropertyValue::Number {
        value: value.into(),
        speed: 0.1,
        integer: true,
    };
    let dirty = editor.documents().is_dirty(path);
    let mut items = vec![
        PanelItem::heading(format!("{path}{}", if dirty { " *" } else { "" })),
        PanelItem::Row(vec![
            PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
            PanelItem::button(
                "Add to scene",
                act("asset.instance", json!({ "path": path })),
            ),
        ]),
    ];
    let file = doc.picture();
    let sheet = match doc.cut(doc.sheet.clone()) {
        Ok(sheet) => sheet,
        Err(problem) => {
            items.push(PanelItem::text(problem));
            doc.sheet.clone()
        }
    };
    let head = std::mem::take(&mut items);
    let mut columns = Vec::new();
    let area = |frame: u32| {
        let area = sheet.area(frame).unwrap_or([0, 0, 1, 1]);
        (area.map(|v| v as f32), [area[2], area[3]])
    };
    if let Some((index, at)) = selected(editor, &sheet) {
        let (name, clip) = &sheet.clips[index];
        let mut clips: Vec<PanelItem> = (sheet.clips.iter().enumerate())
            .map(|(i, (name, _))| {
                PanelItem::toggle(
                    name,
                    i == index,
                    act("sprites.select", json!({ "clip": name })),
                )
            })
            .collect();
        clips.push(PanelItem::button(
            "+ Clip",
            act("sprites.clip.add", json!({})),
        ));
        items.push(PanelItem::heading("Clips"));
        items.push(PanelItem::Grid {
            min_width: 90.0,
            items: clips,
        });
        let total = clip.duration();
        let mut before = 0.0;
        let frames = (clip.frames.iter().enumerate())
            .map(|(i, frame)| {
                // Where the frame ends, less where it starts.
                let end = (0..=i).map(|j| seconds_of(clip, j)).sum::<f32>();
                let shown = end - before;
                before = end;
                (area(*frame).0, shown)
            })
            .collect();
        let size = clip.frames.first().map_or([1, 1], |f| area(*f).1);
        items.push(PanelItem::Film {
            file: file.clone(),
            frames,
            size: fitted(size, 96.0),
        });
        let set = |key: &str, value, text: &str| {
            PanelItem::field(
                text,
                value,
                act("sprites.clip.set", json!({ "clip": name })),
                key,
            )
        };
        items.push(set("name", PropertyValue::Text(name.clone()), "Clip name"));
        let fps = PropertyValue::Number {
            value: clip.fps.into(),
            speed: 0.1,
            integer: false,
        };
        items.push(set("fps", fps, "Frames a second"));
        let mut row = vec![PanelItem::button(
            "Remove clip",
            act("sprites.clip.remove", json!({ "clip": name })),
        )];
        let on = editor.state().primary();
        let node = on.and_then(|id| editor.scene().node(id));
        if let Some(node) = node.filter(|n| n.components.contains_key("Sprite")) {
            row.push(PanelItem::button(
                format!("Play on {}", node.id),
                act("sprites.use", json!({"node": node.id, "clip": name})),
            ));
        }
        items.push(PanelItem::Row(row));
        columns.push(PanelItem::Column(std::mem::take(&mut items)));
        items.push(PanelItem::heading(format!("Frames of {name}")));
        items.push(PanelItem::text(format!(
            "{} frames, {total:.2} s. Click a frame to select it.",
            clip.frames.len()
        )));
        let strip = (clip.frames.iter().enumerate())
            .map(|(i, frame)| {
                let (source, size) = area(*frame);
                let label = match clip.events.get(&(i as u32)) {
                    Some(event) => format!("{} {event}", i + 1),
                    None => (i + 1).to_string(),
                };
                let select = act("sprites.select", json!({"clip": name, "at": i}));
                PanelItem::image_button(&file, source, fitted(size, 44.0), label, i == at, select)
            })
            .collect();
        items.push(PanelItem::Grid {
            min_width: 50.0,
            items: strip,
        });
        let frame = |key: &str, value, text: &str| {
            let request = act("sprites.frame.set", json!({"clip": name, "at": at}));
            PanelItem::field(text, value, request, key)
        };
        let event = clip.events.get(&(at as u32)).cloned().unwrap_or_default();
        items.push(frame("event", PropertyValue::Text(event), "Tells the game"));
        let shown = PropertyValue::Number {
            value: f64::from((seconds_of(clip, at) * 1000.0).round()) / 1000.0,
            speed: 0.01,
            integer: false,
        };
        items.push(frame("seconds", shown, "Seconds shown"));
        let step = |to: usize| {
            act(
                "sprites.frame.move",
                json!({"clip": name, "at": at, "to": to}),
            )
        };
        let last = clip.frames.len().saturating_sub(1);
        items.push(PanelItem::Row(vec![
            PanelItem::button("Earlier", step(at.saturating_sub(1))),
            PanelItem::button("Later", step((at + 1).min(last))),
            PanelItem::button(
                "Remove frame",
                act("sprites.frame.remove", json!({"clip": name, "at": at})),
            ),
        ]));
    } else {
        items.push(PanelItem::button(
            "+ Clip",
            act("sprites.clip.add", json!({})),
        ));
    }
    columns.push(PanelItem::Column(std::mem::take(&mut items)));
    let count = match sheet.areas.len() {
        0 => sheet.count,
        areas => areas as u32,
    };
    items.push(PanelItem::heading("All frames"));
    if sheet.areas.is_empty() {
        for (key, value, text) in [
            ("width", sheet.frame[0], "Frame width"),
            ("height", sheet.frame[1], "Frame height"),
            ("margin", sheet.margin, "Edge around all"),
            ("spacing", sheet.spacing, "Gap between"),
        ] {
            let request = act("sprites.frames", json!({}));
            items.push(PanelItem::field(text, whole(value), request, key));
        }
    }
    items.push(PanelItem::text(format!(
        "{count} frames. Click one to add it to the clip."
    )));
    let all = (0..count.min(MOST_SHOWN))
        .map(|i| {
            let (source, size) = area(i);
            let add = act("sprites.frame.add", json!({ "frame": i }));
            PanelItem::image_button(&file, source, fitted(size, 44.0), i.to_string(), false, add)
        })
        .collect();
    items.push(PanelItem::Grid {
        min_width: 50.0,
        items: all,
    });
    columns.push(PanelItem::Column(items));
    let columns = PanelItem::Grid {
        min_width: 290.0,
        items: columns,
    };
    head.into_iter().chain([columns]).collect()
}

/// How many frames of a sheet the panel lists.
const MOST_SHOWN: u32 = 1024;

fn seconds_of(clip: &SpriteClip, at: usize) -> f32 {
    match clip.times.get(at).or(clip.times.last()) {
        Some(time) => *time,
        None => 1.0 / clip.fps,
    }
}
