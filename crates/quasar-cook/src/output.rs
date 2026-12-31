//! The folder or bundle that ships.
use crate::cache::{Output, write};
use crate::source::hash;
use quasar_assets::AssetPath;
use quasar_assets::bundle::{Bundle, BundleOptions, BundleWriter, Compression};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The list of what is in the output, and what it was made of.
pub const MANIFEST: &str = "cooked.json";
const VERSION: u32 = 1;

/// A file in the output.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ManifestFile {
    /// The asset it was made of, if that has another path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The processor and its version. None if the file was copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub bytes: u64,
    /// The start of its SHA-256.
    pub sum: String,
}

/// The content of `cooked.json`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Manifest {
    pub version: u32,
    pub target: String,
    pub lz4: bool,
    pub files: BTreeMap<String, ManifestFile>,
}

impl Manifest {
    pub(crate) fn new(target: &str, lz4: bool) -> Self {
        Self {
            version: VERSION,
            target: target.to_owned(),
            lz4,
            files: BTreeMap::new(),
        }
    }

    pub(crate) fn add(
        &mut self,
        from: &str,
        by: Option<String>,
        output: &Output,
    ) -> Result<(), String> {
        let path = AssetPath::parse(&output.path).map_err(|e| e.to_string())?;
        if path.as_str() == MANIFEST {
            return Err(format!("{MANIFEST} is the name of the cooker's own list"));
        }
        let own = ManifestFile {
            from: (from != output.path).then(|| from.to_owned()),
            by,
            bytes: output.bytes,
            sum: output.sum.clone(),
        };
        if let Some(other) = self.files.insert(output.path.clone(), own) {
            let other = other.from.unwrap_or_else(|| output.path.clone());
            return Err(format!("{other} and {from} both make {}", output.path));
        }
        Ok(())
    }

    /// Reads the list of an output that was made before.
    pub fn read(output: &Path) -> Option<Self> {
        let text = if output.is_dir() {
            fs::read(output.join(MANIFEST)).ok()?
        } else {
            let bundle = Bundle::open(output).ok()?;
            bundle.read(&AssetPath::parse(MANIFEST).ok()?).ok()?
        };
        let read: Self = serde_json::from_slice(&text).ok()?;
        // Files are removed by it, so it mustn't lead out of the folder.
        let is_inside = |path: &String| AssetPath::parse(path).is_ok_and(|p| p.as_str() == path);
        (read.version == VERSION && read.files.keys().all(is_inside)).then_some(read)
    }

    fn text(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self).map_err(|e| e.to_string())
    }
}

/// What has to be done so that the output is the new one.
pub(crate) struct Changes {
    pub write: Vec<String>,
    pub remove: Vec<String>,
}

impl Changes {
    /// With `verify`, the content of the files that should be fine is read on
    /// so many threads. Without, only their length is looked at.
    pub fn new(
        output: &Path,
        bundle: bool,
        old: Option<&Manifest>,
        new: &Manifest,
        verify: Option<usize>,
    ) -> Self {
        let none = BTreeMap::new();
        let before = old.map_or(&none, |m| &m.files);
        let is_there = |path: &str, file: &ManifestFile| {
            before.get(path).is_some_and(|b| b.sum == file.sum)
                && (bundle || fs::metadata(output.join(path)).is_ok_and(|a| a.len() == file.bytes))
        };
        let opened = verify
            .filter(|_| bundle)
            .and_then(|_| Bundle::open(output).ok());
        let is_whole = |path: &str, file: &ManifestFile| {
            let content = match &opened {
                Some(bundle) => (AssetPath::parse(path).ok()).and_then(|p| bundle.read(&p).ok()),
                None => fs::read(output.join(path)).ok(),
            };
            content.is_some_and(|content| hash(&content) == file.sum)
        };
        let all: Vec<_> = new.files.iter().collect();
        let threads = verify.unwrap_or(1);
        let fine = crate::at_once(&all, threads, |_, (path, file)| {
            is_there(path, file) && (verify.is_none() || is_whole(path, file))
        });
        // A bundle is written as a whole.
        let whole = bundle && (old != Some(new) || fine.contains(&false));
        let write = all.iter().zip(fine).filter(|(_, fine)| whole || !fine);
        let remove = before.keys().filter(|path| !new.files.contains_key(*path));
        Self {
            write: write.map(|((path, _), _)| (*path).clone()).collect(),
            remove: remove.cloned().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.write.is_empty() && self.remove.is_empty()
    }
}

/// Says why the cooker shouldn't write to `output`.
pub(crate) fn check(output: &Path, assets: &Path, bundle: bool) -> Result<(), String> {
    let name = output.display();
    let whole = |path: &Path| std::path::absolute(path).unwrap_or(path.to_owned());
    if whole(output).starts_with(whole(assets)) || whole(assets).starts_with(whole(output)) {
        return Err(format!(
            "the output {name} can't be in the folder of the assets, or around it"
        ));
    }
    let is_own = !output.exists()
        || Manifest::read(output).is_some()
        || (output.is_dir() && fs::read_dir(output).is_ok_and(|mut all| all.next().is_none()));
    if is_own || (output.is_dir() && output.join(MANIFEST).exists()) {
        return Ok(());
    }
    let what = if bundle { "is a file" } else { "has files" };
    Err(format!(
        "{name} {what} that the cooker didn't make, so it stays: name another `output`, or remove it"
    ))
}

/// Brings a folder up to date. While it works, its list has no sums for the
/// files that change, so that they are written again if it is interrupted.
pub(crate) fn write_folder(
    output: &Path,
    old: Option<&Manifest>,
    new: &Manifest,
    changes: &Changes,
    content: &(dyn Fn(&str) -> Result<Vec<u8>, String> + Sync),
    threads: usize,
) -> Result<(), String> {
    let list = output.join(MANIFEST);
    let mut between = old.cloned().unwrap_or_else(|| Manifest {
        files: BTreeMap::new(),
        ..new.clone()
    });
    for path in &changes.write {
        let mut file = new.files[path].clone();
        file.sum.clear();
        between.files.insert(path.clone(), file);
    }
    write(&list, &between.text()?)?;
    let work = |path: &String| write(&output.join(path), &content(path)?);
    let done = crate::at_once(&changes.write, threads, |_, path| work(path));
    done.into_iter().collect::<Result<(), String>>()?;
    for path in &changes.remove {
        let path = output.join(path);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {e}", path.display()));
            }
            _ => {}
        }
        // Folders that are empty now.
        let above = path.ancestors().skip(1).take_while(|p| *p != output);
        above.map(fs::remove_dir).take_while(Result::is_ok).count();
    }
    write(&list, &new.text()?)
}

/// Writes a bundle, which is replaced once it is whole.
pub(crate) fn write_bundle(
    output: &Path,
    new: &Manifest,
    content: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let compression = if new.lz4 {
        Compression::Lz4
    } else {
        Compression::None
    };
    let options = BundleOptions {
        compression,
        ..BundleOptions::default()
    };
    let wrong = |e: quasar_assets::AssetError| e.to_string();
    let mut bundle = BundleWriter::new(options).map_err(wrong)?;
    for path in new.files.keys() {
        bundle.add(path, content(path)?).map_err(wrong)?;
    }
    bundle.add(MANIFEST, new.text()?).map_err(wrong)?;
    write(output, &bundle.to_bytes())
}
