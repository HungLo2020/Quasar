//! Data packs: layered content tables with numeric IDs and tags.
//!
//! A pack is a directory (or an in-memory file set) laid out like this:
//!
//! ```text
//! pack.toml                  optional: name = "...", description = "..."
//! data/<table>.toml|json     records, as in a content table file; an
//!                            optional top-level `remove = ["id", ...]`
//!                            deletes records of lower packs
//! data/<table>/<id>.toml|json
//!                            one record in a file of its own; the file name
//!                            is its id
//! tags/<table>/<tag>.toml|json
//!                            values = ["id", "#other_tag"], replace = false
//! ```
//!
//! A [`PackStack`] lists packs from lowest to highest priority (the game's
//! base content first). Loading merges each table: a record whose `id` a
//! higher pack also defines is replaced whole, in place; new records are
//! appended in pack order; removed ones disappear. The merged tables go
//! through [`ContentRegistry::load_all`], so validation and cross-table
//! references apply to the result and a broken pack changes nothing.
//!
//! # Records like others
//!
//! `like` takes everything another record of the table has, so only what is
//! different is written down. `without` lists fields to leave out:
//!
//! ```toml
//! [[blocks]]
//! id = "blue_lamp"
//! like = "lamp"
//! light = [0, 4, 15]
//! without = ["glow"]
//! ```
//!
//! A pack changes a record of a lower pack, without copying it, by one with
//! the same id that is like itself: `id = "lamp"`, `like = "lamp"`. Whatever
//! is like the lamp then changes too. Tables inside a record are merged field
//! by field; everything else, lists too, is replaced. `without` names a field
//! inside a table with dots (`"components.Wander"`).
//!
//! # A pack's own pictures and models
//!
//! In a pack with a [place](Pack::with_place), text that begins with `./`
//! names a file next to its `pack.toml`.
//!
//! # Numbers and tags
//!
//! Every merged table gets numeric IDs in merged order ([`IdMap`]): the base
//! content keeps its numbers, and packs only add after them (unless they
//! remove records). Tags resolve nested `#tag` entries with cycle detection;
//! a pack's tag file appends to lower packs' values unless it sets
//! `replace = true`.
//!
//! Reloading is loading again: [`PackStack::load`] re-reads directory
//! packs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::content::{ContentError, ContentErrors, ContentFormat, ContentRegistry};

fn error(table: &str, record: Option<&str>, message: impl Into<String>) -> ContentError {
    ContentError {
        table: table.to_owned(),
        record: record.map(str::to_owned),
        field: None,
        message: message.into(),
    }
}

/// One pack's files: relative path (`data/blocks.toml`) to text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pack {
    /// The pack's name (from `pack.toml`, else the directory name).
    pub name: String,
    root: Option<PathBuf>,
    /// What `./` in its records stands for.
    place: Option<String>,
    files: BTreeMap<String, String>,
}

impl Pack {
    /// An in-memory pack.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            root: None,
            place: None,
            files: BTreeMap::new(),
        }
    }

    /// Adds a file (`data/<table>.toml`, `tags/<table>/<tag>.json`, ...).
    pub fn with_file(mut self, path: &str, text: &str) -> Self {
        self.files.insert(path.to_owned(), text.to_owned());
        self
    }

    /// Where the pack's own pictures, models and sounds are found: `./moss.png`
    /// in one of its records becomes `place/moss.png`.
    pub fn with_place(mut self, place: impl Into<String>) -> Self {
        self.place = Some(place.into());
        self
    }

    /// The folder it is read from, if it is.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// The newest change to the files of a pack in a folder, and how many
    /// there are: when either is another one, it is time to load again.
    pub fn stamp(&self) -> (Option<std::time::SystemTime>, usize) {
        let Some(root) = &self.root else {
            return (None, self.files.len());
        };
        let files = data_files(root);
        let times = files.iter().flatten().filter_map(|(_, path)| {
            let data = std::fs::metadata(path).ok()?;
            data.modified().ok()
        });
        (times.max(), files.iter().map(Vec::len).sum())
    }

    /// A pack read from a directory (re-read on every [`PackStack::load`]).
    /// What is in it besides `pack.toml`, `data` and `tags` is the pack's
    /// own business.
    pub fn dir(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            name: root
                .file_name()
                .map_or_else(|| "pack".into(), |n| n.to_string_lossy().into_owned()),
            root: Some(root.to_path_buf()),
            place: None,
            files: BTreeMap::new(),
        }
    }

    fn read(&self) -> Result<(String, BTreeMap<String, String>), ContentError> {
        let Some(root) = &self.root else {
            return Ok((self.name.clone(), self.files.clone()));
        };
        let mut files = BTreeMap::new();
        for (key, path) in data_files(root)
            .map_err(|(path, e)| error(&self.name, None, format!("{}: {e}", path.display())))?
        {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| error(&self.name, None, format!("{}: {e}", path.display())))?;
            files.insert(key, text);
        }
        let mut name = self.name.clone();
        for file in ["pack.toml", "pack.json"] {
            if let Some(text) = files.get(file) {
                let doc = parse_doc(text, format_of(file), None)
                    .map_err(|e| error(&self.name, None, format!("{file}: {e}")))?;
                if let Some(n) = doc.get("name").and_then(|v| v.as_str()) {
                    name = n.to_owned();
                }
            }
        }
        Ok((name, files))
    }
}

/// The files that make up a pack, by their path in it.
fn data_files(root: &Path) -> Result<Vec<(String, PathBuf)>, (PathBuf, std::io::Error)> {
    let mut files = Vec::new();
    let mut folders = vec![(String::new(), root.to_path_buf())];
    while let Some((at, folder)) = folders.pop() {
        let entries = std::fs::read_dir(&folder).map_err(|e| (folder, e))?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Links count as what they lead to.
            let is_folder = entry.path().is_dir();
            let is_data = match (at.as_str(), is_folder) {
                ("", true) => matches!(name.as_str(), "data" | "tags"),
                ("", false) => matches!(name.as_str(), "pack.toml" | "pack.json"),
                // What editors leave behind.
                _ => !name.starts_with('.') && !name.ends_with('~'),
            };
            let key = if at.is_empty() {
                name
            } else {
                format!("{at}/{name}")
            };
            if is_data && is_folder {
                folders.push((key, entry.path()));
            } else if is_data {
                files.push((key, entry.path()));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Gives the files of a pack their whole path.
fn put_at(value: &mut Value, place: &str) {
    match value {
        Value::String(text) => {
            if let Some(file) = text.strip_prefix("./") {
                *text = format!("{}/{file}", place.trim_end_matches('/'));
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|v| put_at(v, place)),
        Value::Object(map) => map.values_mut().for_each(|v| put_at(v, place)),
        _ => {}
    }
}

fn format_of(path: &str) -> Option<ContentFormat> {
    ContentFormat::from_path(Path::new(path))
}

fn parse_doc(
    text: &str,
    format: Option<ContentFormat>,
    place: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let mut value: serde_json::Value = match format {
        #[cfg(feature = "toml")]
        Some(ContentFormat::Toml) => {
            let v: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
            serde_json::to_value(v).map_err(|e| e.to_string())?
        }
        Some(ContentFormat::Json) => serde_json::from_str(text).map_err(|e| e.to_string())?,
        None => return Err("unknown file format".into()),
    };
    if let Some(place) = place {
        put_at(&mut value, place);
    }
    match value {
        serde_json::Value::Object(map) => Ok(map),
        _ => Err("expected a table at the top level".into()),
    }
}

/// Numeric IDs of one merged table, in merged order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdMap {
    ids: Vec<String>,
    index: BTreeMap<String, u32>,
}

impl IdMap {
    fn new(ids: Vec<String>) -> Self {
        let index = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), i as u32))
            .collect();
        Self { ids, index }
    }

    /// The number of `id`.
    pub fn number(&self, id: &str) -> Option<u32> {
        self.index.get(id).copied()
    }

    /// The id with `number`.
    pub fn id(&self, number: u32) -> Option<&str> {
        self.ids.get(number as usize).map(String::as_str)
    }

    /// Ids in numeric order.
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Records.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// What a [`PackStack::load`] produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackLoad {
    /// The registry revision it loaded as.
    pub revision: u64,
    /// Numeric IDs per table.
    pub ids: BTreeMap<String, IdMap>,
    /// Resolved tags per table: tag name to member ids, in first-seen
    /// order without duplicates.
    pub tags: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// Which pack each record came from, per table.
    pub origin: BTreeMap<String, BTreeMap<String, String>>,
    /// The files that say something about each record, per table, the one
    /// that counts most last. Only packs in folders have files.
    pub files: BTreeMap<String, BTreeMap<String, Vec<PathBuf>>>,
    /// The merged records per table, in merged order, as they are written.
    pub records: BTreeMap<String, Vec<Value>>,
    /// Pack names, lowest priority first.
    pub packs: Vec<String>,
}

impl PackLoad {
    /// The record `id` of `table` as it is written, with everything it took
    /// from others.
    pub fn record(&self, table: &str, id: &str) -> Option<&Value> {
        let number = self.ids.get(table)?.number(id)?;
        self.records.get(table)?.get(number as usize)
    }

    /// Members of `table`'s `tag` (empty when the tag does not exist).
    pub fn tag(&self, table: &str, tag: &str) -> &[String] {
        self.tags
            .get(table)
            .and_then(|t| t.get(tag))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether `id` is in `table`'s `tag`.
    pub fn has_tag(&self, table: &str, tag: &str, id: &str) -> bool {
        self.tag(table, tag).iter().any(|m| m == id)
    }
}

/// Packs from lowest to highest priority.
#[derive(Clone, Debug, Default)]
pub struct PackStack {
    packs: Vec<Pack>,
}

impl PackStack {
    /// No packs.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a pack above the others.
    pub fn push(&mut self, pack: Pack) -> &mut Self {
        self.packs.push(pack);
        self
    }

    /// Removes a pack by name. Returns whether it was there.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.packs.len();
        self.packs.retain(|p| p.name != name);
        self.packs.len() != before
    }

    /// Merges every pack's tables and tags and loads the tables into
    /// `registry` (all or nothing). Tables named in no pack are left as
    /// they are.
    pub fn load(&self, registry: &ContentRegistry) -> Result<PackLoad, ContentErrors> {
        let mut errors = Vec::new();
        let (mut packs, mut names) = (Vec::new(), Vec::new());
        for pack in &self.packs {
            match pack.read() {
                Ok((name, files)) => {
                    names.push(name.clone());
                    packs.push((name, files, pack));
                }
                Err(e) => errors.push(e),
            }
        }
        if !errors.is_empty() {
            return Err(ContentErrors(errors));
        }
        let mut tables: BTreeMap<String, Vec<Merged>> = BTreeMap::new();
        // table -> tag -> (values, from pack)
        let mut raw_tags: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (pack, files, of) in &packs {
            let place = &of.place.as_deref();
            for (path, text) in files {
                let from = of.root.as_ref().map(|root| root.join(path));
                let parts: Vec<&str> = path.split('/').collect();
                let stem = |file: &str| file.rsplit_once('.').map_or(file, |(s, _)| s).to_owned();
                match parts.as_slice() {
                    ["data", file] => {
                        let table = stem(file);
                        let doc = match parse_doc(text, format_of(path), *place) {
                            Ok(d) => d,
                            Err(e) => {
                                errors.push(error(&table, None, format!("{pack}/{path}: {e}")));
                                continue;
                            }
                        };
                        let records = tables.entry(table.clone()).or_default();
                        for (key, value) in doc {
                            if key == "remove" {
                                for id in value.as_array().into_iter().flatten() {
                                    let id = id.as_str().unwrap_or_default();
                                    let before = records.len();
                                    records.retain(|r| r.id != id);
                                    if records.len() == before {
                                        errors.push(error(
                                            &table,
                                            Some(id),
                                            format!("{pack} removes a record that does not exist"),
                                        ));
                                    }
                                }
                            } else if key == table {
                                for record in value.as_array().into_iter().flatten() {
                                    let added = match record.get("id").and_then(|v| v.as_str()) {
                                        Some(id) => add(records, id, record.clone(), pack, &from),
                                        None => Err("record without an id".into()),
                                    };
                                    if let Err(e) = added {
                                        let id = record.get("id").and_then(|v| v.as_str());
                                        errors.push(error(
                                            &table,
                                            id,
                                            format!("{pack}/{path}: {e}"),
                                        ));
                                    }
                                }
                            } else {
                                errors.push(error(
                                    &table,
                                    None,
                                    format!("{pack}/{path}: unexpected top-level key `{key}`"),
                                ));
                            }
                        }
                    }
                    ["data", table, file] => {
                        let id = stem(file);
                        let added =
                            parse_doc(text, format_of(path), *place).and_then(|mut record| {
                                let own = record.entry("id").or_insert_with(|| id.clone().into());
                                if own.as_str() != Some(&id) {
                                    return Err(format!(
                                        "its id is {own}, not the name of the file"
                                    ));
                                }
                                let records = tables.entry((*table).to_owned()).or_default();
                                add(records, &id, Value::Object(record), pack, &from)
                            });
                        if let Err(e) = added {
                            errors.push(error(table, Some(&id), format!("{pack}/{path}: {e}")));
                        }
                    }
                    ["tags", table, file] => {
                        let tag = stem(file);
                        let doc = match parse_doc(text, format_of(path), *place) {
                            Ok(d) => d,
                            Err(e) => {
                                errors.push(error(table, None, format!("{pack}/{path}: {e}")));
                                continue;
                            }
                        };
                        let replace = doc.get("replace").and_then(|v| v.as_bool()) == Some(true);
                        let values: Vec<String> = doc
                            .get("values")
                            .and_then(|v| v.as_array())
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect();
                        let slot = raw_tags
                            .entry((*table).to_owned())
                            .or_default()
                            .entry(tag)
                            .or_default();
                        if replace {
                            slot.clear();
                        }
                        slot.extend(values);
                    }
                    ["pack.toml"] | ["pack.json"] => {}
                    _ => errors.push(error(
                        pack,
                        None,
                        format!("{path}: not a data, tag or pack file"),
                    )),
                }
            }
        }
        // Resolve tags.
        let mut tags = BTreeMap::new();
        for (table, raw) in &raw_tags {
            let known: BTreeSet<&str> = tables
                .get(table)
                .map(|r| r.iter().map(|r| r.id.as_str()).collect())
                .unwrap_or_default();
            let mut resolved = BTreeMap::new();
            for tag in raw.keys() {
                let mut out = Vec::new();
                let mut visiting = Vec::new();
                if let Err(e) = resolve(table, tag, raw, &known, &mut visiting, &mut out) {
                    errors.push(e);
                }
                resolved.insert(tag.clone(), out);
            }
            tags.insert(table.clone(), resolved);
        }
        if !errors.is_empty() {
            return Err(ContentErrors(errors));
        }
        for (table, records) in &mut tables {
            errors.extend(settle(table, records));
        }
        if !errors.is_empty() {
            return Err(ContentErrors(errors));
        }
        let lists: BTreeMap<String, Vec<Value>> = tables
            .iter()
            .map(|(t, all)| (t.clone(), all.iter().map(|r| r.value.clone()).collect()))
            .collect();
        let sources: Vec<(&str, String)> = lists
            .iter()
            .map(|(t, list)| {
                (
                    t.as_str(),
                    serde_json::json!({ t.as_str(): list }).to_string(),
                )
            })
            .collect();
        let borrowed: Vec<(&str, &str, ContentFormat)> = sources
            .iter()
            .map(|(t, s)| (*t, s.as_str(), ContentFormat::Json))
            .collect();
        let revision = registry.load_all(&borrowed).map_err(|mut errors| {
            // Say whose record it is.
            for e in &mut errors.0 {
                let of = tables.get(&e.table).into_iter().flatten();
                let pack = of.into_iter().find(|r| Some(&r.id) == e.record.as_ref());
                if let Some(record) = pack {
                    e.message = format!("{} (in the pack {})", e.message, record.pack);
                }
            }
            errors
        })?;
        Ok(PackLoad {
            revision,
            ids: tables
                .iter()
                .map(|(t, all)| {
                    (
                        t.clone(),
                        IdMap::new(all.iter().map(|r| r.id.clone()).collect()),
                    )
                })
                .collect(),
            origin: tables
                .iter()
                .map(|(t, all)| {
                    let of = all.iter().map(|r| (r.id.clone(), r.pack.clone()));
                    (t.clone(), of.collect())
                })
                .collect(),
            files: tables
                .iter()
                .map(|(t, all)| {
                    let of = all.iter().map(|r| (r.id.clone(), r.files.clone()));
                    (t.clone(), of.collect())
                })
                .collect(),
            records: lists,
            tags,
            packs: names,
        })
    }
}

/// A record on its way through the packs.
struct Merged {
    id: String,
    value: Value,
    /// The highest pack that has something to say about it.
    pack: String,
    files: Vec<PathBuf>,
}

fn like(value: &Value) -> Option<&str> {
    value.get("like").and_then(Value::as_str)
}

/// Adds a record of a pack above those of the packs below.
fn add(
    records: &mut Vec<Merged>,
    id: &str,
    value: Value,
    pack: &str,
    file: &Option<PathBuf>,
) -> Result<(), String> {
    if !value.is_object() {
        return Err("a record is a table".into());
    }
    if value.get("like").is_some_and(|v| !v.is_string()) {
        return Err("`like` is the id of another record".into());
    }
    let new = Merged {
        id: id.to_owned(),
        value,
        pack: pack.to_owned(),
        files: file.iter().cloned().collect(),
    };
    let known = records.iter_mut().find(|r| r.id == id);
    match (known, like(&new.value) == Some(id)) {
        (Some(known), true) => {
            let mut changes = new.value;
            changes.as_object_mut().expect("checked").remove("like");
            known.value = merge(std::mem::take(&mut known.value), changes)?;
            known.pack = new.pack;
            known.files.extend(new.files);
        }
        (None, true) => return Err("it is like itself, but no pack below has it".into()),
        (Some(known), false) => *known = new,
        (None, false) => records.push(new),
    }
    Ok(())
}

/// `base` with `changes` on top, less what they are `without`. What the base
/// is without itself still counts for what it is like.
fn merge(mut base: Value, mut changes: Value) -> Result<Value, String> {
    let without = changes.as_object_mut().and_then(|c| c.remove("without"));
    let paths: Vec<String> = match without {
        None => Vec::new(),
        Some(paths) => serde_json::from_value(paths)
            .map_err(|_| "`without` is a list of field names".to_owned())?,
    };
    for path in &paths {
        let is_later = base.get("like").is_some();
        if !take(&mut base, path) {
            // It may be in the record that this one is like.
            if !is_later {
                return Err(format!("it is without `{path}`, but there is none"));
            }
            let base = base.as_object_mut().expect("a record");
            let list = base
                .entry("without")
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(list) = list {
                list.push(path.clone().into());
            }
        }
    }
    overlay(&mut base, changes);
    Ok(base)
}

fn overlay(base: &mut Value, changes: Value) {
    match (base, changes) {
        (Value::Object(base), Value::Object(changes)) => {
            for (key, value) in changes {
                match base.get_mut(&key) {
                    Some(old) => overlay(old, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, changes) => *base = changes,
    }
}

/// Removes the field at `path`.
fn take(value: &mut Value, path: &str) -> bool {
    let (first, rest) = match path.split_once('.') {
        Some((first, rest)) => (first, Some(rest)),
        None => (path, None),
    };
    let Some(map) = value.as_object_mut() else {
        return false;
    };
    match rest {
        None => map.remove(first).is_some(),
        Some(rest) => map.get_mut(first).is_some_and(|inner| take(inner, rest)),
    }
}

/// Gives every record what it takes from those it is like.
fn settle(table: &str, records: &mut [Merged]) -> Vec<ContentError> {
    let mut errors = Vec::new();
    let index: BTreeMap<String, usize> = records
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.clone(), i))
        .collect();
    for i in 0..records.len() {
        // From this one down to one that is like no other.
        let mut chain = vec![i];
        let problem = loop {
            let last = &records[*chain.last().expect("never empty")];
            let Some(other) = like(&last.value) else {
                break None;
            };
            match index.get(other) {
                None => break Some(format!("it is like `{other}`, which does not exist")),
                Some(next) if chain.contains(next) => {
                    let mut names: Vec<_> = chain.iter().map(|i| &*records[*i].id).collect();
                    names.push(other);
                    break Some(format!("they are like each other: {}", names.join(", ")));
                }
                Some(next) => chain.push(*next),
            }
        };
        let done = match problem {
            Some(problem) => Err(problem),
            None => (|| {
                while chain.len() > 1 {
                    let base = records[chain.pop().expect("two or more")].value.clone();
                    let next = &mut records[*chain.last().expect("one or more")].value;
                    let mut changes = std::mem::take(next);
                    changes.as_object_mut().expect("a record").remove("like");
                    *next = merge(base, changes)?;
                }
                Ok(())
            })(),
        };
        if let Err(problem) = done {
            let record = &mut records[i];
            let message = format!("{problem} (in the pack {})", record.pack);
            errors.push(error(table, Some(&record.id), message));
            // Not again for all that are like it.
            record.value = Value::Object(serde_json::Map::new());
        } else if let Some(record) = records[i].value.as_object_mut()
            && record.contains_key("without")
        {
            let message = "it is without something, but like no other record";
            errors.push(error(table, Some(&records[i].id), message));
        }
    }
    errors
}

fn resolve(
    table: &str,
    tag: &str,
    raw: &BTreeMap<String, Vec<String>>,
    known: &BTreeSet<&str>,
    visiting: &mut Vec<String>,
    out: &mut Vec<String>,
) -> Result<(), ContentError> {
    if visiting.iter().any(|t| t == tag) {
        visiting.push(tag.to_owned());
        return Err(error(
            table,
            None,
            format!("tag cycle: #{}", visiting.join(" -> #")),
        ));
    }
    let Some(values) = raw.get(tag) else {
        return Err(error(table, None, format!("unknown tag #{tag}")));
    };
    visiting.push(tag.to_owned());
    for v in values {
        if let Some(inner) = v.strip_prefix('#') {
            resolve(table, inner, raw, known, visiting, out)?;
        } else if !known.contains(v.as_str()) {
            return Err(error(
                table,
                Some(v),
                format!("tag #{tag} names a record that does not exist"),
            ));
        } else if !out.contains(v) {
            out.push(v.clone());
        }
    }
    visiting.pop();
    Ok(())
}
