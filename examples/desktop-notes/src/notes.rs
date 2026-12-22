//! Notes as text files in one folder, one file each.
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Note {
    pub text: String,
    /// Its file; `None` until it is saved the first time.
    pub file: Option<PathBuf>,
    pub changed: bool,
}

impl Note {
    /// The first line with something in it.
    pub fn title(&self) -> &str {
        let mut lines = self.text.lines().map(str::trim);
        lines.find(|line| !line.is_empty()).unwrap_or("Empty note")
    }
}

#[derive(Debug, Default)]
pub struct Notes {
    folder: PathBuf,
    pub list: Vec<Note>,
}

impl Notes {
    /// Reads every `.txt` file in `folder`, by name. A folder that does not
    /// exist yet has no notes.
    pub fn open(folder: impl Into<PathBuf>) -> io::Result<Self> {
        let folder = folder.into();
        let mut files = match std::fs::read_dir(&folder) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        files.retain(|file| file.extension().is_some_and(|ext| ext == "txt"));
        files.sort();
        let list = files
            .into_iter()
            .map(|file| {
                Ok(Note {
                    text: std::fs::read_to_string(&file)?,
                    file: Some(file),
                    changed: false,
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self { folder, list })
    }

    /// Adds a note and returns its index.
    pub fn add(&mut self, text: impl Into<String>) -> usize {
        self.list.push(Note {
            text: text.into(),
            file: None,
            changed: true,
        });
        self.list.len() - 1
    }

    /// Adds a copy of a text file from anywhere.
    pub fn import(&mut self, file: &Path) -> io::Result<usize> {
        Ok(self.add(std::fs::read_to_string(file)?))
    }

    /// Writes the changed notes and returns how many there were.
    pub fn save(&mut self) -> io::Result<usize> {
        let mut saved = 0;
        for note in self.list.iter_mut().filter(|note| note.changed) {
            let file = match &note.file {
                Some(file) => file.clone(),
                None => free_name(&self.folder),
            };
            quasar_storage::write_atomic(&file, note.text.as_bytes())?;
            note.file = Some(file);
            note.changed = false;
            saved += 1;
        }
        Ok(saved)
    }

    /// Removes a note and its file.
    pub fn delete(&mut self, index: usize) -> io::Result<()> {
        if let Some(file) = self.list.get(index).and_then(|note| note.file.as_ref()) {
            std::fs::remove_file(file)?;
        }
        if index < self.list.len() {
            self.list.remove(index);
        }
        Ok(())
    }
}

fn free_name(folder: &Path) -> PathBuf {
    (1..)
        .map(|number| folder.join(format!("note-{number:03}.txt")))
        .find(|file| !file.exists())
        .expect("some number is free")
}
