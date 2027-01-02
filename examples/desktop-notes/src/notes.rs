//! Notes as text files in one folder, one file each. Another program may
//! change them meanwhile: a file is only written over when it is still the one
//! that was last read or written here.
use quasar_storage::{Expect, FileVersion, SaveError, SaveOptions, SaveProblem, save_file};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Note {
    /// Stays the same while the program runs; its place in the list doesn't.
    pub id: u64,
    pub text: String,
    /// Its file; `None` until it is saved the first time.
    pub file: Option<PathBuf>,
    pub changed: bool,
    /// Why the last save of it failed.
    pub problem: Option<SaveError>,
    /// What the file had when it was last read or written.
    version: Option<FileVersion>,
}

impl Note {
    /// The first line with something in it.
    pub fn title(&self) -> &str {
        title(&self.text)
    }
}

/// Whether a save failed because the person has to choose first: the file is
/// another one than was last read or written, or is marked read-only.
pub fn is_conflict(error: &SaveError) -> bool {
    use SaveProblem::{Changed, ReadOnly, Removed};
    matches!(error.problem, Changed | Removed | ReadOnly)
}

/// The first line of `text` with something in it.
pub fn title(text: &str) -> &str {
    let mut lines = text.lines().map(str::trim);
    lines.find(|line| !line.is_empty()).unwrap_or("Empty note")
}

#[derive(Debug, Default)]
pub struct Notes {
    folder: PathBuf,
    pub list: Vec<Note>,
    next_id: u64,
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
        let list: Vec<Note> = files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let text = std::fs::read_to_string(&file)?;
                Ok(Note {
                    id: index as u64,
                    version: Some(FileVersion::of(text.as_bytes())),
                    text,
                    file: Some(file),
                    ..Note::default()
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            folder,
            next_id: list.len() as u64,
            list,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Adds a note and returns its index.
    pub fn add(&mut self, text: impl Into<String>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        self.list.push(Note {
            id,
            text: text.into(),
            changed: true,
            ..Note::default()
        });
        self.list.len() - 1
    }

    /// Adds a copy of a text file from anywhere.
    pub fn import(&mut self, file: &Path) -> io::Result<usize> {
        Ok(self.add(std::fs::read_to_string(file)?))
    }

    /// Writes the changed notes and returns how many it saved. One that fails
    /// keeps its text and has a [`Note::problem`]; the others are saved all the
    /// same. Notes for which `elsewhere` is true have newer text there.
    pub fn save(&mut self, elsewhere: impl Fn(&Note) -> bool) -> usize {
        let changed = self.list.iter_mut().filter(|note| note.changed);
        let changed = changed.filter(|note| !elsewhere(note));
        let saved = changed.map(|note| {
            let text = note.text.clone();
            write(&self.folder, note, text, false)
        });
        saved.filter(Result::is_ok).count()
    }

    /// Gives a note new text and writes it. The note keeps its old text when
    /// that fails. `over` writes it whatever the file has now: the person chose
    /// this text.
    pub fn save_text(&mut self, id: u64, text: &str, over: bool) -> Result<(), SaveError> {
        match self.list.iter_mut().find(|note| note.id == id) {
            Some(note) => write(&self.folder, note, text.to_owned(), over),
            None => Ok(()),
        }
    }

    /// Drops the text of a note for what its file has now. Without a file the
    /// note goes too.
    pub fn read_again(&mut self, index: usize) -> io::Result<()> {
        let Some(note) = self.list.get_mut(index) else {
            return Ok(());
        };
        let text = note.file.as_ref().map(std::fs::read_to_string);
        match text {
            Some(Ok(text)) => {
                note.version = Some(FileVersion::of(text.as_bytes()));
                (note.text, note.changed, note.problem) = (text, false, None);
            }
            Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => drop(self.list.remove(index)),
        }
        Ok(())
    }

    /// Removes a note and its file, unless another program changed the file.
    pub fn delete(&mut self, index: usize) -> io::Result<()> {
        if let Some(note) = self.list.get(index)
            && let Some(file) = &note.file
            && let Some(now) = FileVersion::read(file)?
        {
            if note.version.as_ref() != Some(&now) {
                return Err(io::Error::other("another program changed its file"));
            }
            std::fs::remove_file(file)?;
        }
        if index < self.list.len() {
            self.list.remove(index);
        }
        Ok(())
    }
}

/// Saves `text` as the note's. `over` also replaces a file that another
/// program changed, or that is marked read-only.
fn write(folder: &Path, note: &mut Note, text: String, over: bool) -> Result<(), SaveError> {
    let options = SaveOptions {
        expect: match &note.version {
            _ if over => Expect::Anything,
            Some(version) => Expect::Version(version.clone()),
            None => Expect::Missing,
        },
        replace_read_only: over,
        ..SaveOptions::default()
    };
    let saved = match note.file.clone() {
        Some(file) => save_file(&file, text.as_bytes(), &options).map(|version| (file, version)),
        None => save_new(folder, text.as_bytes()),
    };
    match saved {
        Ok((file, version)) => {
            (note.file, note.version) = (Some(file), Some(version));
            (note.text, note.changed, note.problem) = (text, false, None);
            Ok(())
        }
        Err(error) => {
            note.problem = Some(error.clone());
            Err(error)
        }
    }
}

/// Saves under the first number that no file has. Nobody can take the name in
/// between: a name that exists by now is refused, and the next one is tried.
fn save_new(folder: &Path, text: &[u8]) -> Result<(PathBuf, FileVersion), SaveError> {
    let options = SaveOptions {
        expect: Expect::Missing,
        ..SaveOptions::default()
    };
    let mut names = (1..).map(|number| folder.join(format!("note-{number:03}.txt")));
    loop {
        let file = names.find(|file| !file.exists());
        let file = file.expect("some number is free");
        match save_file(&file, text, &options) {
            Err(error) if error.problem == SaveProblem::Exists => {}
            result => return result.map(|version| (file, version)),
        }
    }
}
