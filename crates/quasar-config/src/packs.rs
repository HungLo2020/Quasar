//! Data packs: layered content tables with numeric IDs and tags.
//!
//! A pack is a directory (or an in-memory file set) laid out like this:
//!
//! ```text
//! pack.toml                  optional: name = "...", description = "..."
//! data/<table>.toml|json     records, as in a content table file; an
//!                            optional top-level `remove = ["id", ...]`
//!                            deletes records of lower packs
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
    files: BTreeMap<String, String>,
}

impl Pack {
    /// An in-memory pack.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            root: None,
            files: BTreeMap::new(),
        }
    }

    /// Adds a file (`data/<table>.toml`, `tags/<table>/<tag>.json`, ...).
    pub fn with_file(mut self, path: &str, text: &str) -> Self {
        self.files.insert(path.to_owned(), text.to_owned());
        self
    }

    /// A pack read from a directory (re-read on every [`PackStack::load`]).
    pub fn dir(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            name: root
                .file_name()
                .map_or_else(|| "pack".into(), |n| n.to_string_lossy().into_owned()),
            root: Some(root.to_path_buf()),
            files: BTreeMap::new(),
        }
    }

    fn read(&self) -> Result<(String, BTreeMap<String, String>), ContentError> {
        let Some(root) = &self.root else {
            return Ok((self.name.clone(), self.files.clone()));
        };
        let mut files = BTreeMap::new();
        let mut stack = vec![PathBuf::new()];
        while let Some(rel) = stack.pop() {
            let dir = root.join(&rel);
            let entries = std::fs::read_dir(&dir)
                .map_err(|e| error(&self.name, None, format!("{}: {e}", dir.display())))?;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let child = rel.join(&name);
                let kind = entry
                    .file_type()
                    .map_err(|e| error(&self.name, None, e.to_string()))?;
                if kind.is_dir() {
                    stack.push(child);
                } else if kind.is_file() {
                    let text = std::fs::read_to_string(entry.path()).map_err(|e| {
                        error(&self.name, None, format!("{}: {e}", entry.path().display()))
                    })?;
                    let key = child
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    files.insert(key, text);
                }
            }
        }
        let mut name = self.name.clone();
        for file in ["pack.toml", "pack.json"] {
            if let Some(text) = files.get(file) {
                let doc = parse_doc(text, format_of(file))
                    .map_err(|e| error(&self.name, None, format!("{file}: {e}")))?;
                if let Some(n) = doc.get("name").and_then(|v| v.as_str()) {
                    name = n.to_owned();
                }
            }
        }
        Ok((name, files))
    }
}

fn format_of(path: &str) -> Option<ContentFormat> {
    ContentFormat::from_path(Path::new(path))
}

fn parse_doc(
    text: &str,
    format: Option<ContentFormat>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let value: serde_json::Value = match format {
        #[cfg(feature = "toml")]
        Some(ContentFormat::Toml) => {
            let v: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
            serde_json::to_value(v).map_err(|e| e.to_string())?
        }
        Some(ContentFormat::Json) => serde_json::from_str(text).map_err(|e| e.to_string())?,
        None => return Err("unknown file format".into()),
    };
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
    /// Pack names, lowest priority first.
    pub packs: Vec<String>,
}

impl PackLoad {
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
        let mut packs = Vec::new();
        for pack in &self.packs {
            match pack.read() {
                Ok(p) => packs.push(p),
                Err(e) => errors.push(e),
            }
        }
        if !errors.is_empty() {
            return Err(ContentErrors(errors));
        }
        // table -> ordered records (id, record, pack)
        let mut tables: BTreeMap<String, Vec<(String, serde_json::Value, String)>> =
            BTreeMap::new();
        // table -> tag -> (values, from pack)
        let mut raw_tags: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (pack, files) in &packs {
            for (path, text) in files {
                let parts: Vec<&str> = path.split('/').collect();
                let stem = |file: &str| file.rsplit_once('.').map_or(file, |(s, _)| s).to_owned();
                match parts.as_slice() {
                    ["data", file] => {
                        let table = stem(file);
                        let doc = match parse_doc(text, format_of(path)) {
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
                                    records.retain(|(r, _, _)| r != id);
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
                                    let Some(id) = record.get("id").and_then(|v| v.as_str()) else {
                                        errors.push(error(
                                            &table,
                                            None,
                                            format!("{pack}/{path}: record without an id"),
                                        ));
                                        continue;
                                    };
                                    let entry = (id.to_owned(), record.clone(), pack.clone());
                                    match records.iter_mut().find(|(r, _, _)| r == id) {
                                        Some(slot) => *slot = entry,
                                        None => records.push(entry),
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
                    ["tags", table, file] => {
                        let tag = stem(file);
                        let doc = match parse_doc(text, format_of(path)) {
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
                .map(|r| r.iter().map(|(id, _, _)| id.as_str()).collect())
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
        let sources: Vec<(String, String)> = tables
            .iter()
            .map(|(table, records)| {
                let list: Vec<serde_json::Value> =
                    records.iter().map(|(_, r, _)| r.clone()).collect();
                (
                    table.clone(),
                    serde_json::json!({ table.as_str(): list }).to_string(),
                )
            })
            .collect();
        let borrowed: Vec<(&str, &str, ContentFormat)> = sources
            .iter()
            .map(|(t, s)| (t.as_str(), s.as_str(), ContentFormat::Json))
            .collect();
        let revision = registry.load_all(&borrowed)?;
        Ok(PackLoad {
            revision,
            ids: tables
                .iter()
                .map(|(t, r)| {
                    (
                        t.clone(),
                        IdMap::new(r.iter().map(|(id, _, _)| id.clone()).collect()),
                    )
                })
                .collect(),
            origin: tables
                .iter()
                .map(|(t, r)| {
                    (
                        t.clone(),
                        r.iter().map(|(id, _, p)| (id.clone(), p.clone())).collect(),
                    )
                })
                .collect(),
            tags,
            packs: packs.into_iter().map(|(n, _)| n).collect(),
        })
    }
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
