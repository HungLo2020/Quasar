//! The panel of the timeline.
use super::shown::{parts, shown_value};
use super::{AS_TRACK, EASES, Now, SUFFIX, TOUCH, clock, value_json};
use crate::plugin::{Clock, PanelItem, Timeline, TimelineRow};
use crate::posed::Preview;
use crate::{ActionRequest, Editor};
use quasar_animation::{Clip, Ease, Interpolation, Track};
use quasar_ui::property::PropertyValue;
use serde_json::{Value, json};

/// How many times the graph of a track shows its value.
const SAMPLES: usize = 160;

fn act(action: &str, args: Value) -> ActionRequest {
    ActionRequest::new(action, args)
}

/// `args` for a form that doesn't ask for the file and the clip.
fn ask(label: &str, action: &str, mut args: Value) -> PanelItem {
    args["path"] = Value::Null;
    if action != "timeline.new" {
        args["clip"] = Value::Null;
    }
    PanelItem::ask(label, act(action, args))
}

fn choice(options: Vec<String>, selected: &str) -> PropertyValue {
    let selected = options.iter().position(|o| o == selected).unwrap_or(0);
    PropertyValue::Choice { options, selected }
}

pub(super) fn panel(editor: &Editor) -> Vec<PanelItem> {
    let Some(now) = Now::of(editor) else {
        let new = json!({"path": format!("clips/new{SUFFIX}"), "node": editor.state().primary()});
        return vec![
            PanelItem::heading("Clips"),
            PanelItem::text(
                "Clips change the fields of a node, and of those below it, over time: a door that opens,",
            ),
            PanelItem::text(
                "a lamp that flickers. Give a node a PropertyClips, open a .clips.json, or make one:",
            ),
            PanelItem::ask("New clips…", act("timeline.new", new)),
        ];
    };
    let docs = editor.documents();
    let dirty = if docs.is_dirty(&now.path) { " *" } else { "" };
    let on = match &now.node {
        Some(node) => format!("on {node}"),
        None => "nothing in the scene plays it: give a node a PropertyClips".into(),
    };
    let mut items = vec![PanelItem::heading(format!("{}{dirty}  {on}", now.path))];
    let clip = now.clip(editor);
    items.push(clips(editor, &now));
    let Some(clip) = clip else {
        return items;
    };
    items.push(transport(editor, &now, clip));
    items.push(PanelItem::Timeline(Box::new(lanes(editor, &now, clip))));
    items.push(PanelItem::Grid {
        min_width: 280.0,
        items: chosen(&now, clip),
    });
    items
}

/// The clips of the file, and what makes and saves them.
fn clips(editor: &Editor, now: &Now) -> PanelItem {
    let doc = editor.documents().get_as::<super::ClipsDoc>(&now.path);
    let names = doc.into_iter().flat_map(|d| d.set.iter().map(Clip::name));
    let names: Vec<String> = names.map(str::to_owned).collect();
    let mut items: Vec<PanelItem> = (names.iter())
        .map(|name| {
            let select = act("timeline.select", json!({ "clip": name }));
            PanelItem::toggle(name.clone(), *name == now.clip, select)
        })
        .collect();
    let new = json!({"name": "", "duration": null, "like": null});
    items.push(ask("+ Clip…", "timeline.clip.add", new));
    if !now.clip.is_empty() {
        let copy = json!({"name": format!("{} 2", now.clip), "duration": null, "like": now.clip});
        items.push(ask("Copy clip…", "timeline.clip.add", copy));
        let name = json!({ "name": now.clip });
        items.push(ask("Rename clip…", "timeline.clip.rename", name));
        items.push(PanelItem::button(
            "Remove clip",
            act("timeline.clip.remove", json!({ "clip": now.clip })),
        ));
    }
    items.push(PanelItem::button(
        "Save",
        act("doc.save", json!({ "path": now.path })),
    ));
    PanelItem::Grid {
        min_width: 104.0,
        items,
    }
}

/// Playing, and going from key to key.
fn transport(editor: &Editor, now: &Now, clip: &Clip) -> PanelItem {
    let preview = now.preview(editor);
    let playing = matches!(preview, Some(Preview::Since(_)));
    let time = now.time;
    let seek = |to: f32| act("timeline.seek", json!({ "time": to }));
    let keys = || {
        let keys = clip.tracks().iter().flat_map(|t| t.keyframes());
        keys.map(|k| k.time)
    };
    let before = keys().filter(|t| *t < time - TOUCH).fold(0.0, f32::max);
    let after = keys()
        .filter(|t| *t > time + TOUCH)
        .fold(clip.duration(), f32::min);
    let mut items = vec![
        PanelItem::button("|<", seek(0.0)),
        PanelItem::button("< Key", seek(before)),
        PanelItem::toggle(
            if playing { "Hold" } else { "Play clip" },
            playing,
            act("timeline.play", json!({ "play": !playing })),
        ),
        PanelItem::button("Key >", seek(after)),
        PanelItem::toggle(
            "Show",
            preview.is_some(),
            act("timeline.show", json!({ "on": preview.is_none() })),
        ),
        PanelItem::toggle(
            "Record",
            now.record,
            act("timeline.record", json!({ "on": !now.record })),
        ),
    ];
    let animation = (now.node.as_ref())
        .and_then(|n| editor.scene().node(n))
        .and_then(|n| n.components.get("Animation"));
    if let (Some(node), Some(animation)) = (&now.node, animation) {
        let looping = animation["looping"] != false;
        let edit = json!({"op": "set_field", "address": format!("{node}:Animation.looping"), "value": !looping});
        items.push(PanelItem::toggle("Loop", looping, act("edit", edit)));
    }
    if now.view.is_some() {
        items.push(PanelItem::button(
            "All of it",
            act("timeline.view", json!({})),
        ));
    }
    items.push(ask(
        "+ Track…",
        "timeline.track.add",
        json!({ "track": "" }),
    ));
    let marker = json!({"name": "", "time": time, "was": null});
    items.push(ask("+ Marker…", "timeline.marker", marker));
    PanelItem::Grid {
        min_width: 88.0,
        items,
    }
}

/// The values of a field, short.
fn short(value: &Value) -> String {
    let number = |v: &Value| {
        let v = v.as_f64().unwrap_or(0.0);
        let text = format!("{v:.2}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        if text == "-0" {
            "0".into()
        } else {
            text.to_owned()
        }
    };
    match value {
        Value::Array(all) => all.iter().map(number).collect::<Vec<_>>().join(" "),
        Value::Number(_) => number(value),
        other => other.to_string(),
    }
}

fn lanes(editor: &Editor, now: &Now, clip: &Clip) -> Timeline {
    let parts = now.node.as_ref().map(|n| parts(editor, n));
    let time = now.time.min(clip.duration());
    let row = |track: &Track| {
        let name = track.property();
        let selected = |t: f32| {
            let mut keys = now.keys.iter();
            keys.any(|(track, at)| track == name && (at - t).abs() <= TOUCH)
        };
        let keys = track.keyframes().iter();
        let there = parts
            .as_ref()
            .is_none_or(|p| shown_value(editor, p, name).is_some());
        TimelineRow {
            name: name.to_owned(),
            // Most of them are of a Transform.
            label: name.replace("Transform.", "").replace(':', "  "),
            note: match there {
                true => short(&value_json(track.sample(time))),
                false => "no such field".into(),
            },
            wrong: !there,
            on: now.track.as_deref() == Some(name),
            steps: track.interpolation() == Interpolation::Step,
            keys: keys.map(|k| (k.time, selected(k.time))).collect(),
        }
    };
    let all = [0.0, clip.duration()];
    let view = now.view.unwrap_or(all);
    let chosen = now.track.as_ref();
    let chosen = chosen.and_then(|name| clip.tracks().iter().find(|t| t.property() == name));
    Timeline {
        rows: clip.tracks().iter().map(row).collect(),
        length: clip.duration(),
        view,
        clock: match (&now.node, now.preview(editor)) {
            (Some(node), Some(Preview::Since(start))) => clock(editor, node, Preview::Since(start)),
            _ => Clock::At(time),
        },
        marks: (clip.markers().iter())
            .map(|m| (m.time, m.name.clone()))
            .collect(),
        graph: chosen.map(|t| graph(t, view)).unwrap_or_default(),
        seek: act("timeline.seek", json!({})),
        select: act("timeline.select", json!({})),
        shift: act("timeline.keys.move", json!({})),
        add: act("timeline.key", json!({})),
        mark: act("timeline.marker", json!({})),
        zoom: act("timeline.view", json!({})),
    }
}

/// The numbers of a track over the time that shows.
fn graph(track: &Track, [from, to]: [f32; 2]) -> Vec<Vec<f32>> {
    let numbers = |at: usize| -> Vec<f32> {
        let time = from + (to - from) * at as f32 / (SAMPLES - 1) as f32;
        match value_json(track.sample(time)) {
            Value::Array(all) => (all.iter())
                .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                .collect(),
            Value::Bool(on) => vec![f32::from(u8::from(on))],
            value => vec![value.as_f64().unwrap_or(0.0) as f32],
        }
    };
    let samples: Vec<Vec<f32>> = (0..SAMPLES).map(numbers).collect();
    (0..samples[0].len())
        .map(|i| samples.iter().map(|s| s[i]).collect())
        .collect()
}

/// What can be changed about the selected keys and the track.
fn chosen(now: &Now, clip: &Clip) -> Vec<PanelItem> {
    let mut columns = Vec::new();
    let track = now.track.as_ref();
    let track = track.and_then(|name| clip.tracks().iter().find(|t| t.property() == name));
    if let [(name, time)] = now.keys.as_slice()
        && let Some(track) = clip.tracks().iter().find(|t| t.property() == name)
        && let Some(at) = (track.keyframes().iter()).position(|k| (k.time - time).abs() <= TOUCH)
    {
        let key = track.keyframes()[at];
        let mut column = vec![PanelItem::heading(format!(
            "Key at {} s",
            short(&json!(time))
        ))];
        column.push(PanelItem::field(
            "Time",
            number(key.time, 0.01),
            act("timeline.keys.move", json!({})),
            "to",
        ));
        let value = match value_json(key.value) {
            Value::Bool(on) => PropertyValue::Bool(on),
            Value::Array(all) => PropertyValue::Numbers {
                values: all.iter().filter_map(Value::as_f64).collect(),
                speed: if name.ends_with("rotation") {
                    0.5
                } else {
                    0.01
                },
                color: name.contains("color") || name.contains("emissive"),
            },
            value => number(value.as_f64().unwrap_or(0.0) as f32, 0.01),
        };
        let set = act("timeline.key", json!({"track": name, "time": key.time}));
        column.push(PanelItem::field("Value", value, set, "value"));
        columns.push(PanelItem::Column(column));
        if at + 1 < track.keyframes().len() {
            columns.push(ease(track.ease(at)));
        }
    } else if now.keys.len() > 1 {
        let count = now.keys.len();
        columns.push(PanelItem::Column(vec![
            PanelItem::heading(format!("{count} keys")),
            PanelItem::field(
                "First at",
                number(now.keys.iter().map(|k| k.1).fold(f32::MAX, f32::min), 0.01),
                act("timeline.keys.move", json!({})),
                "to",
            ),
        ]));
        columns.push(ease(None));
    }
    if !now.keys.is_empty() {
        columns.push(PanelItem::Column(vec![
            PanelItem::heading("Selected"),
            PanelItem::Row(vec![
                PanelItem::button("Copy to playhead", act("timeline.keys.copy", json!({}))),
                PanelItem::button("Delete", act("timeline.keys.delete", json!({}))),
            ]),
        ]));
    }
    if let Some(track) = track {
        let name = track.property();
        let kinds = ["linear", "smooth", "cubic", "step"].map(str::to_owned);
        let shown = format!("{:?}", track.interpolation()).to_lowercase();
        columns.push(PanelItem::Column(vec![
            PanelItem::heading(format!("Track {name}")),
            PanelItem::field(
                "Between keys",
                choice(kinds.into(), &shown),
                act("timeline.track.set", json!({ "track": name })),
                "interpolation",
            ),
            PanelItem::Row(vec![
                PanelItem::button("Key here", act("timeline.key", json!({ "track": name }))),
                PanelItem::button(
                    "Remove track",
                    act("timeline.track.remove", json!({ "track": name })),
                ),
            ]),
        ]));
    }
    for (i, marker) in clip.markers().iter().enumerate() {
        let mut column = Vec::new();
        if i == 0 {
            column.push(PanelItem::heading("Markers"));
        }
        let place = json!({"name": marker.name, "time": marker.time});
        let moved = json!({"name": marker.name, "was": marker.time});
        column.push(PanelItem::field(
            marker.name.clone(),
            number(marker.time, 0.01),
            act("timeline.marker", moved),
            "time",
        ));
        column.push(PanelItem::button(
            format!("Delete {}", marker.name),
            act("timeline.marker.delete", place),
        ));
        columns.push(PanelItem::Column(column));
    }
    columns.push(PanelItem::Column(vec![PanelItem::field(
        "Length",
        number(clip.duration(), 0.01),
        act("timeline.duration", json!({})),
        "seconds",
    )]));
    columns
}

fn number(value: f32, speed: f64) -> PropertyValue {
    let value = value.to_string().parse().unwrap_or(0.0);
    PropertyValue::Number {
        value,
        speed,
        integer: false,
    }
}

/// How it goes on from the selected keys.
fn ease(ease: Option<Ease>) -> PanelItem {
    let mut names = [AS_TRACK, "linear", "smooth", "step"]
        .map(str::to_owned)
        .to_vec();
    names.extend(EASES.iter().map(|(name, _)| (*name).to_owned()));
    let known = |curve: [f32; 4]| EASES.iter().find(|(_, c)| *c == curve);
    let shown = match ease {
        None => AS_TRACK,
        Some(Ease::Linear) => "linear",
        Some(Ease::Smooth) => "smooth",
        Some(Ease::Step) => "step",
        Some(Ease::Curve(curve)) => match known(curve) {
            Some((name, _)) => name,
            None => {
                names.push("its own curve".into());
                "its own curve"
            }
        },
    };
    let set = || act("timeline.keys.ease", json!({}));
    let mut column = vec![
        PanelItem::heading("Goes on"),
        PanelItem::field("How", choice(names, shown), set(), "ease"),
    ];
    if let Some(Ease::Curve(curve)) = ease {
        let values = curve.iter().filter_map(|n| n.to_string().parse().ok());
        let numbers = PropertyValue::Numbers {
            values: values.collect(),
            speed: 0.01,
            color: false,
        };
        column.push(PanelItem::field("Curve", numbers, set(), "ease"));
    }
    PanelItem::Column(column)
}
