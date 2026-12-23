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
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use quasar_assets::{AssetError, AssetErrorKind, AssetFiles};
use serde_json::Value;

use crate::content::{ContentError, ContentErrors, ContentFormat, ContentRegistry};

/// What says something about the pack itself.
const PACK_FILES: [&str; 2] = ["pack.toml", "pack.json"];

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
    /// What it was called when it was made, or its folder. A `pack.toml` can
    /// give it another name, which [`PackLoad`] has.
    pub name: String,
    /// The files it is read from, and its folder in them.
    from: Option<(AssetFiles, String)>,
    /// What `./` in its records stands for.
    place: Option<String>,
    files: BTreeMap<String, String>,
}

impl Pack {
    /// An in-memory pack.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            from: None,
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

    /// A number that is another one when a file of the pack changes, comes
    /// or goes: then it is time to load again.
    pub fn stamp(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        if let Some((files, folder)) = &self.from {
            (files.id(), folder).hash(&mut hasher);
            for (_, path) in data_files(files, folder).into_iter().flatten() {
                (files.stamp(&path), path).hash(&mut hasher);
            }
        }
        hasher.finish()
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
            ..Self::in_files(&AssetFiles::folder(root), "")
        }
    }

    /// A pack in a folder of a game's files, wherever those are: like
    /// [`dir`](Self::dir), also for files that are packed.
    pub fn in_files(files: &AssetFiles, folder: &str) -> Self {
        let folder = folder.trim_matches('/');
        Self {
            name: folder.rsplit('/').next().unwrap_or_default().to_owned(),
            from: Some((files.clone(), folder.to_owned())),
            place: None,
            files: BTreeMap::new(),
        }
    }

    fn read(&self) -> Result<(String, BTreeMap<String, String>), ContentError> {
        let Some((from, folder)) = &self.from else {
            return Ok((self.name.clone(), self.files.clone()));
        };
        let wrong = |e: AssetError| error(&self.name, None, e.to_string());
        let mut files = BTreeMap::new();
        for (key, path) in data_files(from, folder).map_err(wrong)? {
            files.insert(key, from.read_text(&path).map_err(wrong)?);
        }
        let name = self.name_in(&files)?;
        Ok((name, files))
    }

    /// The name that its `pack.toml` gives it.
    fn name_in(&self, files: &BTreeMap<String, String>) -> Result<String, ContentError> {
        let mut name = self.name.clone();
        for file in PACK_FILES {
            if let Some(text) = files.get(file) {
                let doc = parse_doc(text, format_of(file), None)
                    .map_err(|e| error(&self.name, None, format!("{file}: {e}")))?;
                if let Some(n) = doc.get("name").and_then(|v| v.as_str()) {
                    name = n.to_owned();
                }
            }
        }
        Ok(name)
    }

    fn is_called(&self, name: &str) -> bool {
        let Some((from, folder)) = &self.from else {
            return self.name == name;
        };
        let read = |file: &str| {
            let text = from.read_text(format!("{folder}/{file}").trim_start_matches('/'));
            Some((file.to_owned(), text.ok()?))
        };
        let files = PACK_FILES.into_iter().filter_map(read).collect();
        self.name == name || self.name_in(&files).is_ok_and(|n| n == name)
    }
}

/// The files that make up a pack: their path in it, and in the game's files.
fn data_files(files: &AssetFiles, folder: &str) -> Result<Vec<(String, String)>, AssetError> {
    let inside = |part: &str| [folder, part].map(|p| p.trim_matches('/')).join("/");
    let whole = |part: &str| inside(part).trim_matches('/').to_owned();
    let mut found = Vec::new();
    for name in PACK_FILES {
        if files.exists(&whole(name)) {
            found.push(whole(name));
        }
    }
    for part in ["data", "tags"] {
        let all = files.list(&whole(part), true)?;
        found.extend(all.iter().map(|path| path.as_str().to_owned()));
    }
    if found.is_empty() && files.list(folder, true)?.is_empty() {
        let message = format!("there is no pack in \"{folder}\"");
        return Err(AssetError::new(AssetErrorKind::NotFound, message));
    }
    let start = whole("").len();
    let mut found: Vec<_> = found
        .into_iter()
        .map(|path| (path[start..].trim_start_matches('/').to_owned(), path))
        // What editors leave behind.
        .filter(|(key, _)| {
            !key.split('/')
                .any(|n| n.starts_with('.') || n.ends_with('~'))
        })
        .collect();
    found.sort();
    Ok(found)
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
        #[cfg(not(feature = "toml"))]
        Some(ContentFormat::Toml) => return Err("the program can't read TOML".into()),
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
    /// that counts most last. Only packs in folders on the disk have files.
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

    /// Removes a pack by the name in [`PackLoad::packs`], or by its
    /// [own](Pack::name). Returns whether it was there.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.packs.len();
        self.packs.retain(|p| !p.is_called(name));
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
                let from = of.from.as_ref().and_then(|(files, folder)| {
                    files.disk_path(format!("{folder}/{path}").trim_start_matches('/'))
                });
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
                                let ids = texts(&key, &value).unwrap_or_else(|e| {
                                    errors.push(error(&table, None, format!("{pack}/{path}: {e}")));
                                    Vec::new()
                                });
                                for id in &ids {
                                    let before = records.len();
                                    records.retain(|r| r.id != *id);
                                    if records.len() == before {
                                        errors.push(error(
                                            &table,
                                            Some(id),
                                            format!("{pack} removes a record that does not exist"),
                                        ));
                                    }
                                }
                            } else if key == table {
                                let Value::Array(list) = value else {
                                    let e = format!(
                                        "{pack}/{path}: `{key}` must be a list, as `[[{key}]]`"
                                    );
                                    errors.push(error(&table, None, e));
                                    continue;
                                };
                                for record in &list {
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
                        let (mut replace, mut values) = (false, Vec::new());
                        for (key, value) in &doc {
                            let read = match (key.as_str(), value) {
                                ("values", list) => texts(key, list).map(|v| values = v),
                                ("replace", Value::Bool(yes)) => {
                                    replace = *yes;
                                    Ok(())
                                }
                                ("replace", _) => Err("`replace` must be true or false".into()),
                                _ => Err(format!("unexpected top-level key `{key}`")),
                            };
                            if let Err(e) = read {
                                errors.push(error(table, None, format!("{pack}/{path}: {e}")));
                            }
                        }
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

/// A list of texts under `key`.
fn texts(key: &str, value: &Value) -> Result<Vec<String>, String> {
    let list = value.as_array().into_iter();
    let one = |v: &Value| v.as_str().map(str::to_owned);
    let all: Option<Vec<String>> = list.flat_map(|l| l.iter().map(one)).collect();
    all.filter(|_| value.is_array())
        .ok_or_else(|| format!("`{key}` must be a list of texts"))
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
