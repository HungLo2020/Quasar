//! What the files of a save look like.
use super::sleep::Region;
use quasar_ecs::prelude::GameUuid;
#[cfg(feature = "voxel")]
use quasar_voxel_world::live::VoxelChanges;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

/// A part of a save with a file of its own. Only those that changed are
/// written again.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum SavePart {
    /// The scenes, the resources and everything that is nowhere in a big
    /// world.
    World,
    /// Things in a square of 256 by 256 units.
    Things {
        /// `None` is the main one. A long name is cut, and ends with
        /// something that no other has.
        level: Option<String>,
        at: [i32; 2],
    },
    /// What was built in 16 by 16 columns of chunks of a block world. Its
    /// name can be the name of a file.
    Blocks { world: String, at: [i32; 2] },
    /// The changes of a tile map, or of a part of a big tile world.
    Tiles { map: String, at: Option<[i32; 2]> },
    /// The ground that was changed in a part of a landscape.
    Land { terrain: String, at: [i32; 2] },
    /// The plants that were changed there.
    Plants { terrain: String, at: [i32; 2] },
    /// One thing that the game saves [itself](super::ThingSaves).
    Thing { id: GameUuid },
}

impl SavePart {
    /// The same part with the name that Quasar gives it today.
    fn renamed(mut self) -> Self {
        if let Self::Blocks { world: name, .. }
        | Self::Tiles { map: name, .. }
        | Self::Land { terrain: name, .. }
        | Self::Plants { terrain: name, .. } = &mut self
        {
            *name = super::names::renamed(name);
        }
        self
    }

    /// Its file in Quasar's own format: `blocks/main~land/0.-1.json`.
    pub fn file(&self) -> String {
        match self {
            Self::World => "world.json".into(),
            Self::Things { level, at } => Region {
                level: level.clone(),
                at: *at,
            }
            .file(),
            Self::Blocks { world, at } => {
                format!("blocks/{}/{}.{}.json", world, at[0], at[1])
            }
            Self::Tiles { map, at: None } => format!("tiles/{}.json", map),
            Self::Tiles { map, at: Some(at) } => {
                format!("tiles/{}/{}.{}.json", map, at[0], at[1])
            }
            Self::Land { terrain, at } => format!("land/{terrain}/{}.{}.json", at[0], at[1]),
            Self::Thing { id } => format!("things/{:x}.json", id.0),
            Self::Plants { terrain, at } => format!("plants/{terrain}/{}.{}.json", at[0], at[1]),
        }
    }

    /// The part that has such a file.
    pub fn of(file: &str) -> Option<Self> {
        if file == "world.json" {
            return Some(Self::World);
        }
        if let Some(Region { level, at }) = Region::from_file(file) {
            return Some(Self::Things { level, at });
        }
        let (kind, rest) = file.strip_suffix(".json")?.split_once('/')?;
        let (name, at) = match rest.split_once('/') {
            None => (rest, None),
            Some((name, at)) => {
                let (x, z) = at.split_once('.')?;
                (name, Some([x.parse().ok()?, z.parse().ok()?]))
            }
        };
        let name = name.to_owned();
        match (kind, at) {
            ("blocks", Some(at)) => Some(Self::Blocks { world: name, at }),
            ("things", None) => {
                let id = GameUuid(u128::from_str_radix(&name, 16).ok()?);
                Some(Self::Thing { id })
            }
            ("tiles", at) => Some(Self::Tiles { map: name, at }),
            ("land", Some(at)) => Some(Self::Land { terrain: name, at }),
            ("plants", Some(at)) => Some(Self::Plants { terrain: name, at }),
            _ => None,
        }
    }
}

/// How the parts of a save are written, for a game that has a format
/// already or wants smaller files: [`SavesPlugin::with_format`]. What a
/// method isn't there for stays as in [`ReadableFiles`], so a format can be
/// about the blocks alone.
///
/// Files are written and read in the background. Slots, copies, `save.json`
/// and the picture are not part of the format.
///
/// [`SavesPlugin::with_format`]: super::SavesPlugin::with_format
pub trait SaveFormat: Send + Sync + 'static {
    /// The file of a part, in the folder of the save.
    fn file(&self, part: &SavePart) -> String {
        part.file()
    }

    /// The part that [`file`](Self::file) gave this name; `None` for others.
    fn part(&self, file: &str) -> Option<SavePart> {
        SavePart::of(file)
    }

    /// The bytes of a file. `text` is what stands in Quasar's own: JSON, for
    /// [`SavePart::Things`] one thing on each line.
    fn write(&self, part: &SavePart, text: String) -> Result<Vec<u8>, String> {
        let _ = part;
        Ok(text.into_bytes())
    }

    /// The text that [`write`](Self::write) got.
    fn read(&self, part: &SavePart, bytes: Vec<u8>) -> Result<String, String> {
        let _ = part;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }

    /// The bytes of a [`SavePart::Blocks`].
    #[cfg(feature = "voxel")]
    fn write_blocks(&self, part: &SavePart, blocks: &VoxelChanges) -> Result<Vec<u8>, String> {
        self.write(part, blocks.to_json())
    }

    /// The blocks that [`write_blocks`](Self::write_blocks) got.
    #[cfg(feature = "voxel")]
    fn read_blocks(&self, part: &SavePart, bytes: Vec<u8>) -> Result<VoxelChanges, String> {
        VoxelChanges::from_json(&self.read(part, bytes)?)
    }
}

/// Quasar's own format, which can be read and changed with any editor.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadableFiles;

impl SaveFormat for ReadableFiles {}

/// Reads again what `F` has just written, and doesn't save the game if
/// anything is missing or different. For tests, and while a format is new.
#[derive(Clone, Copy, Debug, Default)]
pub struct Checked<F>(pub F);

fn same<T: PartialEq>(part: &SavePart, was: &T, now: Result<T, String>) -> Result<(), String> {
    let file = part.file();
    match now {
        Ok(now) if now == *was => Ok(()),
        Ok(_) => Err(format!("the save format loses something of {file}")),
        Err(e) => Err(format!("the save format can't read its own {file}: {e}")),
    }
}

impl<F: SaveFormat> Checked<F> {
    fn know(&self, part: &SavePart) -> Result<(), String> {
        let file = self.0.file(part);
        match self.0.part(&file).as_ref() == Some(part) {
            true => Ok(()),
            false => Err(format!("the save format doesn't know its own file {file}")),
        }
    }
}

impl<F: SaveFormat> SaveFormat for Checked<F> {
    fn file(&self, part: &SavePart) -> String {
        self.0.file(part)
    }
    fn part(&self, file: &str) -> Option<SavePart> {
        self.0.part(file)
    }
    fn write(&self, part: &SavePart, text: String) -> Result<Vec<u8>, String> {
        self.know(part)?;
        let bytes = self.0.write(part, text.clone())?;
        // How it is laid out may change, what it says may not.
        let read = |text: &str| -> Result<Vec<serde_json::Value>, String> {
            let all = serde_json::Deserializer::from_str(text).into_iter();
            all.collect::<Result<_, _>>().map_err(|e| e.to_string())
        };
        let now = self.0.read(part, bytes.clone()).and_then(|t| read(&t));
        same(part, &read(&text)?, now)?;
        Ok(bytes)
    }
    fn read(&self, part: &SavePart, bytes: Vec<u8>) -> Result<String, String> {
        self.0.read(part, bytes)
    }
    #[cfg(feature = "voxel")]
    fn write_blocks(&self, part: &SavePart, blocks: &VoxelChanges) -> Result<Vec<u8>, String> {
        self.know(part)?;
        let bytes = self.0.write_blocks(part, blocks)?;
        let now = self.0.read_blocks(part, bytes.clone());
        same(part, &true, now.map(|now| now.is_same(blocks)))?;
        Ok(bytes)
    }
    #[cfg(feature = "voxel")]
    fn read_blocks(&self, part: &SavePart, bytes: Vec<u8>) -> Result<VoxelChanges, String> {
        self.0.read_blocks(part, bytes)
    }
}

/// A save on the disk that files are read from.
#[derive(Clone, Debug)]
pub(super) struct Folder {
    pub path: PathBuf,
    /// Files that an older version of Quasar called otherwise, by the names
    /// of today.
    old: Arc<BTreeMap<String, String>>,
}

impl From<PathBuf> for Folder {
    fn from(path: PathBuf) -> Self {
        let old = Arc::default();
        Self { path, old }
    }
}

impl Folder {
    /// What a file is called there, if not as it would be today.
    pub fn old_name(&self, name: &str) -> Option<&str> {
        self.old.get(name).map(String::as_str)
    }
}

/// The format of the game's saves.
#[derive(Clone)]
pub(super) struct Format(pub Arc<dyn SaveFormat>);

impl Default for Format {
    fn default() -> Self {
        Self(Arc::new(ReadableFiles))
    }
}

impl Format {
    /// The file of the part that Quasar has `name` for.
    pub fn file(&self, name: &str) -> Result<(SavePart, String), String> {
        let part = SavePart::of(name).ok_or_else(|| format!("{name}: not part of a save"))?;
        let file = self.0.file(&part);
        Ok((part, file))
    }

    /// A save that has these `files`, and Quasar's names for those that are
    /// one of a part.
    pub fn open<'a>(
        &self,
        path: PathBuf,
        files: impl Iterator<Item = &'a String>,
    ) -> (Folder, BTreeSet<String>) {
        let mut names = BTreeSet::new();
        let mut old = BTreeMap::new();
        for file in files {
            let Some(part) = self.0.part(file) else {
                continue;
            };
            let part = part.renamed();
            if self.0.file(&part) != *file {
                old.insert(part.file(), file.clone());
            }
            names.insert(part.file());
        }
        let old = Arc::new(old);
        (Folder { path, old }, names)
    }

    pub fn bytes(&self, folder: &Folder, name: &str) -> Result<(SavePart, Vec<u8>), String> {
        let (part, file) = self.file(name)?;
        let path = folder.path.join(folder.old_name(name).unwrap_or(&file));
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((part, bytes))
    }

    pub fn text(&self, folder: &Folder, name: &str) -> Result<String, String> {
        let (part, bytes) = self.bytes(folder, name)?;
        let text = self.0.read(&part, bytes);
        text.map_err(|e| format!("{}: {e}", self.0.file(&part)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_found_by_their_files() {
        let level = |name: &str| Some(name.to_owned());
        for part in [
            SavePart::World,
            SavePart::Things {
                level: None,
                at: [0, -3],
            },
            SavePart::Things {
                level: level("The Deep"),
                at: [2, 1],
            },
            SavePart::Blocks {
                world: "a%2e.b~c".into(),
                at: [-1, 7],
            },
            SavePart::Tiles {
                map: "x~y".into(),
                at: None,
            },
            SavePart::Tiles {
                map: "x~y".into(),
                at: Some([4, 5]),
            },
            SavePart::Land {
                terrain: "hill".into(),
                at: [0, -1],
            },
            SavePart::Plants {
                terrain: "hill".into(),
                at: [-2, 1],
            },
            SavePart::Thing { id: GameUuid(30) },
        ] {
            assert_eq!(SavePart::of(&part.file()), Some(part));
        }
        assert_eq!(SavePart::of("save.json"), None);
        assert_eq!(SavePart::of("picture.png"), None);
    }
}
