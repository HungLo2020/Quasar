//! What turns a source file into what ships.
use crate::Target;
use crate::source::Recorder;
use quasar_assets::{AssetFiles, AssetPath};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::sync::Arc;
use toml::{Table, Value};

/// Turns files of one kind into what the game loads. It is the same for the
/// same input, on every computer.
///
/// ```
/// use quasar_cook::{Job, Processor};
/// use quasar_assets::AssetPath;
///
/// /// Dialogue without the comments of its writers.
/// struct Dialogue;
///
/// #[derive(Default, serde::Serialize, serde::Deserialize)]
/// #[serde(default, deny_unknown_fields)]
/// struct DialogueSettings {
///     comments: bool,
/// }
///
/// impl Processor for Dialogue {
///     type Settings = DialogueSettings;
///     const NAME: &'static str = "dialogue";
///     const VERSION: u32 = 1;
///
///     fn takes(&self, path: &AssetPath) -> bool {
///         path.as_str().ends_with(".dialogue")
///     }
///
///     fn process(&self, job: &mut Job<'_>, settings: &DialogueSettings) -> Result<(), String> {
///         let text = job.text()?;
///         let keep = |line: &&str| settings.comments || !line.starts_with('#');
///         let lines: Vec<_> = text.lines().filter(keep).collect();
///         job.put(lines.join("\n"));
///         Ok(())
///     }
/// }
/// ```
pub trait Processor: Send + Sync + 'static {
    /// What a rule in `cook.toml` can set, under [`NAME`](Self::NAME).
    type Settings: Serialize + DeserializeOwned + Default;
    /// How rules and reports call it.
    const NAME: &'static str;
    /// Raise it when the same file becomes something else, so that old
    /// results aren't used.
    const VERSION: u32;

    /// Whether it is for the file at `path`. Of several processors, the one
    /// that was added last gets it.
    fn takes(&self, path: &AssetPath) -> bool;

    /// What other files say about the ones it takes, for [`Job::hint`]. It is
    /// asked once for each run. `files` are the assets, `others` the JSON files
    /// of the folders with scenes.
    fn look_around(&self, files: &AssetFiles, others: &[String]) -> BTreeMap<String, String> {
        let _ = (files, others);
        BTreeMap::new()
    }

    /// Makes what ships of a file.
    fn process(&self, job: &mut Job<'_>, settings: &Self::Settings) -> Result<(), String>;
}

/// A file that a [`Processor`] works on.
pub struct Job<'a> {
    path: &'a AssetPath,
    source: &'a [u8],
    files: &'a AssetFiles,
    target: Target,
    hint: Option<&'a str>,
    pub(crate) made: Vec<(String, Vec<u8>)>,
    pub(crate) notes: Vec<String>,
    pub(crate) absorbed: Vec<String>,
}

impl<'a> Job<'a> {
    pub(crate) fn new(
        path: &'a AssetPath,
        source: &'a [u8],
        files: &'a AssetFiles,
        target: Target,
        hint: Option<&'a str>,
    ) -> Self {
        Self {
            path,
            source,
            files,
            target,
            hint,
            made: Vec::new(),
            notes: Vec::new(),
            absorbed: Vec::new(),
        }
    }

    pub fn path(&self) -> &'a AssetPath {
        self.path
    }
    /// The content of the file.
    pub fn source(&self) -> &'a [u8] {
        self.source
    }
    /// The content as text.
    pub fn text(&self) -> Result<&'a str, String> {
        std::str::from_utf8(self.source).map_err(|e| e.to_string())
    }
    /// All assets. What is read here is remembered: when one of these files
    /// changes, this one is processed again.
    pub fn files(&self) -> &'a AssetFiles {
        self.files
    }
    pub fn target(&self) -> Target {
        self.target
    }
    /// What [`Processor::look_around`] found out about this file.
    pub fn hint(&self) -> Option<&'a str> {
        self.hint
    }

    /// What the game finds at the file's own path.
    pub fn put(&mut self, content: impl Into<Vec<u8>>) {
        self.put_at(self.path.as_str(), content);
    }
    /// Leaves the file as it is.
    pub fn keep(&mut self) {
        self.put(self.source);
    }
    /// Another file for the game, at a path of its own.
    pub fn put_at(&mut self, path: impl Into<String>, content: impl Into<Vec<u8>>) {
        self.made.push((path.into(), content.into()));
    }
    /// Something that its author may want to know.
    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }
    /// The game no longer needs the file at `path`, because its content is in
    /// this one. It is left out if no processor takes it.
    pub fn absorb(&mut self, path: impl Into<String>) {
        self.absorbed.push(path.into());
    }
}

/// A [`Processor`] without its types.
pub(crate) trait AnyProcessor: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> u32;
    fn takes(&self, path: &AssetPath) -> bool;
    fn look_around(&self, files: &AssetFiles, others: &[String]) -> BTreeMap<String, String>;
    /// `given` with everything that it leaves out.
    fn settings(&self, given: Table) -> Result<Table, String>;
    fn process(&self, job: &mut Job<'_>, settings: Table) -> Result<(), String>;
}

fn typed<S: DeserializeOwned>(given: Table) -> Result<S, String> {
    Value::Table(given)
        .try_into()
        .map_err(|e: toml::de::Error| e.message().to_owned())
}

impl<P: Processor> AnyProcessor for P {
    fn name(&self) -> &'static str {
        P::NAME
    }
    fn version(&self) -> u32 {
        P::VERSION
    }
    fn takes(&self, path: &AssetPath) -> bool {
        Processor::takes(self, path)
    }
    fn look_around(&self, files: &AssetFiles, others: &[String]) -> BTreeMap<String, String> {
        Processor::look_around(self, files, others)
    }
    fn settings(&self, given: Table) -> Result<Table, String> {
        let all = Table::try_from(P::Settings::default()).map_err(|e| e.to_string())?;
        let mut all = all;
        all.extend(given);
        let settings: P::Settings = typed(all)?;
        Table::try_from(settings).map_err(|e| e.to_string())
    }
    fn process(&self, job: &mut Job<'_>, settings: Table) -> Result<(), String> {
        Processor::process(self, job, &typed(settings)?)
    }
}

/// Runs a processor on a file, and notes what it read.
pub(crate) fn run(
    processor: &dyn AnyProcessor,
    settings: Table,
    files: &AssetFiles,
    (path, source): (&AssetPath, &[u8]),
    target: Target,
    hint: Option<&str>,
) -> (Result<Made, String>, BTreeMap<String, Option<String>>) {
    let recorder = Arc::new(Recorder::new(files.source()));
    let tracked = AssetFiles::new(recorder.clone());
    let mut job = Job::new(path, source, &tracked, target, hint);
    let done = processor.process(&mut job, settings);
    let done = done.and_then(|()| {
        if job.made.is_empty() {
            return Err(format!("the processor `{}` made nothing", processor.name()));
        }
        Ok(Made {
            files: job.made,
            notes: job.notes,
            absorbed: job.absorbed,
        })
    });
    (done, recorder.seen())
}

/// What a processor made.
pub(crate) struct Made {
    pub files: Vec<(String, Vec<u8>)>,
    pub notes: Vec<String>,
    pub absorbed: Vec<String>,
}
