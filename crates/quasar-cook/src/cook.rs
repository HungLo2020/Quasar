//! Goes through a game's assets and makes what ships.
use crate::cache::{Cache, Entry, Output};
use crate::output::{Changes, Manifest, check, write_bundle, write_folder};
use crate::processor::{AnyProcessor, Processor, run};
use crate::settings::CookSettings;
use crate::source::{FOLDER, hash, hash_list};
use quasar_assets::{AssetFiles, AssetPath};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use toml::Table;

/// Is told how many files are done, how many there are, and the path of one.
pub type OnFile<'a> = &'a (dyn Fn(usize, usize, &str) + Sync);

/// How a [`Cooker`] goes about it.
#[derive(Clone, Copy, Default)]
pub struct CookOptions<'a> {
    /// The most files at once. 0 is one for each processor of the computer.
    pub threads: usize,
    /// Make everything again, and write what of the output isn't the same.
    pub rebuild: bool,
    /// Read the whole output, to find files that something else has changed.
    /// Otherwise only those are found that are missing or have another
    /// length. `rebuild` does it, too.
    pub verify: bool,
    /// Ship files with mistakes as they are, instead of making no output.
    pub lenient: bool,
    /// Only find out what there is to do.
    pub dry_run: bool,
    /// Make what is missing to find mistakes, and leave the output as it is.
    pub only_check: bool,
    /// Called after each file that was made.
    pub on_file: Option<OnFile<'a>>,
    /// Stops before the next file once it is true.
    pub cancel: Option<&'a AtomicBool>,
}

/// How a file got into the output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CookState {
    /// It was made now. In a dry run it would be.
    Made,
    /// It is the same as last time.
    Reused,
    /// No processor is for it.
    Copied,
    /// A rule leaves it out, or its content is in another file.
    LeftOut,
    /// Something is wrong with it.
    Failed,
}

/// What became of an asset.
#[derive(Clone, Debug)]
pub struct CookedFile {
    pub path: String,
    pub state: CookState,
    pub processor: Option<&'static str>,
    /// The size of the source.
    pub source_bytes: u64,
    /// The size of all that was made of it.
    pub bytes: u64,
    pub outputs: Vec<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

/// What a [`Cooker`] did.
#[derive(Clone, Debug, Default)]
pub struct CookReport {
    pub files: Vec<CookedFile>,
    /// Files of the output that changed, or would in a dry run.
    pub written: Vec<String>,
    /// Files of the output that went.
    pub removed: Vec<String>,
    /// Whether [`MANIFEST`](crate::MANIFEST) in the output changed, or would in
    /// a dry run. It can be the only thing: the same files for another target.
    pub list_written: bool,
    pub took: Duration,
}

impl CookReport {
    pub fn count(&self, state: CookState) -> usize {
        self.files.iter().filter(|f| f.state == state).count()
    }
    /// The files with mistakes.
    pub fn failed(&self) -> impl Iterator<Item = &CookedFile> {
        self.files.iter().filter(|f| f.error.is_some())
    }
    /// Whether the output was as it should be already.
    pub fn is_current(&self) -> bool {
        self.count(CookState::Made) == 0
            && self.failed().next().is_none()
            && self.written.is_empty()
            && self.removed.is_empty()
            && !self.list_written
    }
    /// The bytes of the sources, and of what ships.
    pub fn bytes(&self) -> (u64, u64) {
        let sum = |of: fn(&CookedFile) -> u64| self.files.iter().map(of).sum();
        (sum(|f| f.source_bytes), sum(|f| f.bytes))
    }
}

/// Prepares a game's assets with a list of [`Processor`]s.
///
/// ```no_run
/// use quasar_cook::{Cooker, CookOptions, CookSettings};
///
/// let settings = CookSettings::load("my-game")?;
/// let report = Cooker::new().cook(&settings, &CookOptions::default())?;
/// for file in report.failed() {
///     println!("{}: {}", file.path, file.error.as_deref().unwrap_or_default());
/// }
/// # Ok::<(), String>(())
/// ```
pub struct Cooker {
    processors: Vec<Box<dyn AnyProcessor>>,
}

impl Default for Cooker {
    fn default() -> Self {
        Self::new()
    }
}

/// A file and what is to become of it.
struct Plan<'a> {
    path: AssetPath,
    hash: String,
    source_bytes: u64,
    work: Work<'a>,
    absorbed: bool,
}

enum Work<'a> {
    LeftOut,
    Copy,
    Run {
        processor: &'a dyn AnyProcessor,
        settings: Table,
        hint: Option<String>,
        key: String,
        done: Option<Entry>,
        fresh: bool,
    },
    Failed(&'static str, String),
}

impl Cooker {
    /// With the processors of Quasar: `texture`, `model` and, with the feature
    /// `shaders`, `shader`.
    pub fn new() -> Self {
        let cooker = Self::empty().with(crate::Textures).with(crate::Models);
        #[cfg(feature = "shaders")]
        let cooker = cooker.with(crate::Shaders);
        cooker
    }

    /// Without any. All files are copied.
    pub fn empty() -> Self {
        Self {
            processors: Vec::new(),
        }
    }

    /// Adds a processor. It comes before those that are there, and one with
    /// the same name goes.
    pub fn with(mut self, processor: impl Processor) -> Self {
        let own = AnyProcessor::name(&processor);
        self.processors.retain(|p| p.name() != own);
        self.processors.push(Box::new(processor));
        self
    }

    fn for_file(&self, path: &AssetPath) -> Option<&dyn AnyProcessor> {
        let last = self.processors.iter().rev().find(|p| p.takes(path));
        last.map(|p| &**p)
    }

    /// Makes what is missing or old, and brings the output up to date. If a
    /// file has a mistake, the output stays as it was, and the report says
    /// what is wrong.
    pub fn cook(
        &self,
        settings: &CookSettings,
        options: &CookOptions<'_>,
    ) -> Result<CookReport, String> {
        // A damaged result was removed from the cache, and is made again now.
        let damaged = AtomicBool::new(false);
        match self.cook_once(settings, options, &damaged) {
            Err(_) if damaged.load(Ordering::Relaxed) => {
                self.cook_once(settings, options, &AtomicBool::new(false))
            }
            done => done,
        }
    }

    fn cook_once(
        &self,
        settings: &CookSettings,
        options: &CookOptions<'_>,
        damaged: &AtomicBool,
    ) -> Result<CookReport, String> {
        let start = Instant::now();
        self.check_rules(settings)?;
        let assets = settings.path(&settings.assets);
        let output = settings.path(&settings.output);
        if !assets.is_dir() {
            return Err(format!("no folder {} with assets", assets.display()));
        }
        check(&output, &assets, settings.is_bundle())?;
        let threads = match options.threads {
            0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
            threads => threads,
        };
        let files = AssetFiles::folder(&assets);
        let mut cache = Cache::open(settings.path(&settings.cache));
        let hashes = Hashes::new(&files, &cache);
        let mut plans = self.plan(settings, &files, &hashes, &cache, options, threads)?;

        // What is missing.
        let todo: Vec<usize> = (0..plans.len())
            .filter(|n| matches!(plans[*n].work, Work::Run { done: None, .. }))
            .collect();
        let mut problems = BTreeMap::new();
        if !options.dry_run {
            let count = AtomicUsize::new(0);
            let made = at_once(&todo, threads, |_, n| {
                if options.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err("it was stopped".to_owned());
                }
                let made = make(&plans[*n], settings, &files, &cache);
                if let Some(tell) = options.on_file {
                    let done = count.fetch_add(1, Ordering::Relaxed) + 1;
                    tell(done, todo.len(), plans[*n].path.as_str());
                }
                made
            });
            if options.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("it was stopped".into());
            }
            for (n, made) in todo.iter().zip(made) {
                let Work::Run { done, .. } = &mut plans[*n].work else {
                    continue;
                };
                match made {
                    Ok(entry) => *done = Some(entry),
                    Err(e) => {
                        problems.insert(*n, e);
                    }
                }
            }
        }
        leave_out_absorbed(&mut plans);

        let mut report = CookReport::default();
        let mut manifest = Manifest::new(settings.target.name(), settings.lz4);
        // Where the content of each output is.
        let mut from: BTreeMap<String, Place> = BTreeMap::new();
        for (n, plan) in plans.iter().enumerate() {
            let copied = Output {
                path: plan.path.to_string(),
                sum: plan.hash.clone(),
                bytes: plan.source_bytes,
            };
            let mut file = CookedFile {
                path: plan.path.to_string(),
                state: CookState::LeftOut,
                processor: None,
                source_bytes: plan.source_bytes,
                bytes: 0,
                outputs: Vec::new(),
                notes: Vec::new(),
                error: None,
            };
            let mut outputs = Vec::new();
            let mut by = None;
            match &plan.work {
                Work::LeftOut => {}
                Work::Copy if plan.absorbed => {}
                Work::Copy => {
                    file.state = CookState::Copied;
                    outputs.push((copied, Place::Source));
                }
                Work::Failed(processor, error) => {
                    (file.state, file.processor) = (CookState::Failed, Some(*processor));
                    file.error = Some(error.clone());
                }
                Work::Run {
                    processor,
                    done,
                    fresh,
                    ..
                } => {
                    file.processor = Some(processor.name());
                    file.state = if *fresh {
                        CookState::Made
                    } else {
                        CookState::Reused
                    };
                    by = Some(format!("{} {}", processor.name(), processor.version()));
                    match (done, problems.remove(&n)) {
                        (_, Some(error)) => {
                            file.state = CookState::Failed;
                            file.error = Some(error);
                            if options.lenient {
                                by = None;
                                outputs.push((copied, Place::Source));
                            }
                        }
                        (Some(entry), None) => {
                            file.notes = entry.notes.clone();
                            let made = entry.outputs.iter().cloned();
                            outputs.extend(made.map(|o| (o, Place::Cache)));
                        }
                        // A dry run doesn't know what it will be.
                        (None, None) => {
                            report.written.push(file.path.clone());
                        }
                    }
                }
            }
            for (output, place) in outputs {
                file.bytes += output.bytes;
                file.outputs.push(output.path.clone());
                if let Err(e) = manifest.add(&file.path, by.clone(), &output) {
                    (file.state, file.error) = (CookState::Failed, Some(e));
                    continue;
                }
                from.insert(output.path, place);
            }
            report.files.push(file);
        }

        let old = Manifest::read(&output);
        let verify = (options.verify || options.rebuild).then_some(threads);
        let bundle = settings.is_bundle();
        let changes = Changes::new(&output, bundle, old.as_ref(), &manifest, verify);
        let clashes = (report.failed()).any(|f| !options.lenient || f.outputs.is_empty());
        let has_new_list = old.as_ref() != Some(&manifest);
        if options.dry_run {
            let more = report.written.clone();
            let gone = changes.remove.iter().filter(|p| !more.contains(p));
            report.removed = gone.cloned().collect();
            report.written.extend(changes.write);
            report.written.sort();
            report.list_written = has_new_list;
            report.took = start.elapsed();
            return Ok(report);
        }
        if !clashes && !options.only_check && (!changes.is_empty() || has_new_list) {
            let content = |path: &str| match from.get(path) {
                Some(Place::Source) => files.read(path).map_err(|e| e.to_string()),
                Some(Place::Cache) => {
                    let sum = manifest.files.get(path).map_or("", |f| &f.sum);
                    cache.read(sum).ok_or_else(|| {
                        damaged.store(true, Ordering::Relaxed);
                        format!("the cached result for {path} is damaged")
                    })
                }
                None => Err(format!("nothing made {path}")),
            };
            if settings.is_bundle() {
                write_bundle(&output, &manifest, &content)?;
            } else {
                write_folder(
                    &output,
                    old.as_ref(),
                    &manifest,
                    &changes,
                    &content,
                    threads,
                )?;
            }
            (report.written, report.removed) = (changes.write, changes.remove);
            report.list_written = has_new_list;
        }
        let prefix = format!("{}:", settings.target.name());
        let known = hashes.known();
        let entries = plans.into_iter().filter_map(|plan| match plan.work {
            Work::Run { done, .. } => Some((format!("{prefix}{}", plan.path), done?)),
            _ => None,
        });
        let entries = entries.collect();
        cache.save(&prefix, entries, known)?;
        report.took = start.elapsed();
        Ok(report)
    }

    /// Rules that name a processor that isn't there are mistakes.
    fn check_rules(&self, settings: &CookSettings) -> Result<(), String> {
        for (n, rule) in (1..).zip(&settings.rules) {
            for (name, given) in &rule.settings {
                let Some(processor) = self.processors.iter().find(|p| p.name() == name) else {
                    let known: Vec<_> = self.processors.iter().map(|p| p.name()).collect();
                    return Err(format!(
                        "rule {n} is about `{name}`; there are the processors {}",
                        known.join(", ")
                    ));
                };
                let own = given.as_table().cloned().unwrap_or_default();
                (processor.settings(own)).map_err(|e| format!("rule {n}: {name}: {e}"))?;
            }
        }
        Ok(())
    }

    /// What the scenes and other files say about the files that each
    /// processor takes.
    fn hints(
        &self,
        settings: &CookSettings,
        files: &AssetFiles,
    ) -> BTreeMap<&'static str, BTreeMap<String, String>> {
        let mut others = Vec::new();
        for folder in &settings.scenes {
            read_json(&settings.path(folder), &mut others);
        }
        let all = self.processors.iter();
        all.map(|p| (p.name(), p.look_around(files, &others)))
            .collect()
    }

    fn plan<'a>(
        &'a self,
        settings: &CookSettings,
        files: &AssetFiles,
        hashes: &Hashes<'_>,
        cache: &Cache,
        options: &CookOptions<'_>,
        threads: usize,
    ) -> Result<Vec<Plan<'a>>, String> {
        let paths = files.list("", true).map_err(|e| e.to_string())?;
        let hints = self.hints(settings, files);
        let plan = |path: &AssetPath| -> Result<Plan<'a>, String> {
            let (hash, source_bytes) = hashes
                .of(path.as_str())
                .ok_or_else(|| format!("{path} can't be read"))?;
            let work = if settings.flag(path, |r| r.leave_out).is_some() {
                Work::LeftOut
            } else {
                match self.for_file(path) {
                    Some(processor) if settings.flag(path, |r| r.keep).is_none() => {
                        let hint = hints[processor.name()].get(path.as_str()).cloned();
                        let given = settings.given(path, processor.name());
                        match processor.settings(given) {
                            Err(e) => Work::Failed(processor.name(), format!("in cook.toml: {e}")),
                            Ok(own) => {
                                let key = key(processor, &own, settings, hint.as_deref(), path);
                                let name = format!("{}:{path}", settings.target.name());
                                let done = cache.entry(&name).filter(|e| {
                                    !options.rebuild
                                        && e.key == key
                                        && hashes.are_same(&e.inputs)
                                        && cache.has(e)
                                });
                                Work::Run {
                                    processor,
                                    settings: own,
                                    hint,
                                    key,
                                    fresh: done.is_none(),
                                    done: done.cloned(),
                                }
                            }
                        }
                    }
                    _ => Work::Copy,
                }
            };
            Ok(Plan {
                path: path.clone(),
                hash,
                source_bytes,
                work,
                absorbed: false,
            })
        };
        // A new copy of a game is read whole.
        at_once(&paths, threads, |_, path| plan(path))
            .into_iter()
            .collect()
    }

    /// Says in text what is done with the asset at `path`, and why.
    pub fn explain(&self, settings: &CookSettings, path: &str) -> Result<String, String> {
        self.check_rules(settings)?;
        let files = AssetFiles::folder(settings.path(&settings.assets));
        if !files.exists(path) {
            return Err(format!("no asset {path}"));
        }
        let path = AssetPath::parse(path).map_err(|e| e.to_string())?;
        let rules: Vec<_> = settings.rules_for(&path).collect();
        if let Some(n) = settings.flag(&path, |r| r.leave_out) {
            return Ok(format!("{path}: left out by rule {n}\n"));
        }
        if let Some(n) = settings.flag(&path, |r| r.keep) {
            return Ok(format!("{path}: copied, because rule {n} says keep\n"));
        }
        let Some(processor) = self.for_file(&path) else {
            return Ok(format!("{path}: copied, because no processor takes it\n"));
        };
        let name = processor.name();
        let mut out = format!(
            "{path}: processor {name}, version {}\n",
            processor.version()
        );
        if let Some(hint) = self.hints(settings, &files)[name].get(path.as_str()) {
            out += &format!("  used as: {hint}\n");
        }
        out += "  settings:\n";
        for (key, value) in processor.settings(settings.given(&path, name))? {
            let set = |(_, rule): &&(usize, &crate::Rule)| {
                let own = rule.settings.get(name).and_then(|v| v.as_table());
                own.is_some_and(|own| own.contains_key(&key))
            };
            let why = rules.iter().rev().find(set);
            let why = why.map_or("default".to_owned(), |(n, _)| format!("rule {n}"));
            let value = match value {
                // Most are read as f32, which has fewer digits.
                toml::Value::Float(v) => (v as f32).to_string(),
                other => other.to_string(),
            };
            out += &format!("    {key} = {value}  ({why})\n");
        }
        let cache = Cache::open(settings.path(&settings.cache));
        if let Some(entry) = cache.entry(&format!("{}:{path}", settings.target.name())) {
            let inputs = entry.inputs.keys().filter(|p| *p != path.as_str());
            let inputs: Vec<_> = inputs.map(String::as_str).collect();
            if !inputs.is_empty() {
                out += &format!("  also depends on: {}\n", inputs.join(", "));
            }
            for output in &entry.outputs {
                out += &format!("  made: {} ({} bytes)\n", output.path, output.bytes);
            }
            for note in &entry.notes {
                out += &format!("  note: {note}\n");
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy)]
enum Place {
    Source,
    Cache,
}

/// What a result depends on, besides the files that were read.
fn key(
    processor: &dyn AnyProcessor,
    own: &Table,
    settings: &CookSettings,
    hint: Option<&str>,
    path: &AssetPath,
) -> String {
    let parts = [
        processor.name(),
        &processor.version().to_string(),
        &own.to_string(),
        settings.target.name(),
        hint.unwrap_or("\0"),
        path.as_str(),
    ];
    // With the lengths, so that no two lists of parts look the same.
    let text: String = parts.map(|p| format!("{}:{p}", p.len())).concat();
    hash(text.as_bytes())
}

fn make(
    plan: &Plan<'_>,
    settings: &CookSettings,
    files: &AssetFiles,
    cache: &Cache,
) -> Result<Entry, String> {
    let Work::Run {
        processor,
        settings: own,
        hint,
        key,
        ..
    } = &plan.work
    else {
        return Err("there is nothing to do".into());
    };
    let source = files.read(plan.path.as_str()).map_err(|e| e.to_string())?;
    let (made, mut inputs) = run(
        *processor,
        own.clone(),
        files,
        (&plan.path, &source),
        settings.target,
        hint.as_deref(),
    );
    let made = made?;
    inputs.insert(plan.path.to_string(), Some(hash(&source)));
    let mut outputs = Vec::with_capacity(made.files.len());
    for (path, content) in made.files {
        outputs.push(Output {
            path,
            sum: cache.keep(&content)?,
            bytes: content.len() as u64,
        });
    }
    Ok(Entry {
        key: key.clone(),
        inputs,
        outputs,
        notes: made.notes,
        absorbed: made.absorbed,
    })
}

fn leave_out_absorbed(plans: &mut [Plan<'_>]) {
    let absorbed: BTreeSet<String> = plans
        .iter()
        .filter_map(|p| match &p.work {
            Work::Run { done, .. } => Some(done.as_ref()?.absorbed.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    for plan in plans {
        plan.absorbed = absorbed.contains(plan.path.as_str());
    }
}

/// The texts of the JSON files in a folder of the project, sorted.
fn read_json(folder: &Path, to: &mut Vec<String>) {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.map(|e| e.path()).collect();
    all.sort();
    for path in all {
        if path.is_dir() {
            read_json(&path, to);
        } else if path.extension().is_some_and(|e| e == "json") {
            to.extend(std::fs::read_to_string(&path));
        }
    }
}

/// The hashes of files, each worked out once. A file with the stamp it had
/// the last time isn't read.
struct Hashes<'a> {
    files: &'a AssetFiles,
    cache: &'a Cache,
    known: Mutex<Known>,
}

/// The stamp, the hash and the size of each file.
type Known = BTreeMap<String, Option<(u64, String, u64)>>;

impl<'a> Hashes<'a> {
    fn new(files: &'a AssetFiles, cache: &'a Cache) -> Self {
        Self {
            files,
            cache,
            known: Mutex::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn of(&self, path: &str) -> Option<(String, u64)> {
        if let Some(known) = self.lock().get(path) {
            return known.as_ref().map(|(_, hash, size)| (hash.clone(), *size));
        }
        let stamp = self.files.stamp(path);
        let disk = self.files.disk_path(path);
        let size = disk.and_then(|p| Some(std::fs::metadata(p).ok()?.len()));
        let found = match (self.cache.known(path, stamp), size) {
            (Some(hash), Some(size)) => Some((hash.to_owned(), size)),
            _ => {
                let read = self.files.read(path).ok();
                read.map(|content| (hash(&content), content.len() as u64))
            }
        };
        let known = found.clone();
        let known = known.map(|(hash, size)| (stamp.unwrap_or_default(), hash, size));
        self.lock().insert(path.to_owned(), known);
        found
    }

    /// Whether all of `inputs` are as they were.
    fn are_same(&self, inputs: &BTreeMap<String, Option<String>>) -> bool {
        inputs.iter().all(|(path, then)| {
            let now = match path.strip_prefix(FOLDER) {
                Some(folder) => {
                    let recursive = folder.ends_with("**");
                    let folder = folder.trim_end_matches('*').trim_end_matches('/');
                    (self.files.list(folder, recursive).ok()).map(|list| hash_list(&list))
                }
                None => self.of(path).map(|(hash, _)| hash),
            };
            now == *then
        })
    }

    fn known(&self) -> BTreeMap<String, (u64, String)> {
        let known = std::mem::take(&mut *self.lock());
        let known = known.into_iter();
        known
            .filter_map(|(path, known)| known.map(|(stamp, hash, _)| (path, (stamp, hash))))
            .collect()
    }
}

/// `work` on each of `items`, a few at once. The results are in the order of
/// the items.
pub(crate) fn at_once<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    work: impl Fn(usize, &T) -> R + Sync,
) -> Vec<R> {
    let threads = threads.min(items.len());
    if threads < 2 {
        return items.iter().enumerate().map(|(n, t)| work(n, t)).collect();
    }
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(n) else { break };
                    let result = work(n, item);
                    let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                    done.push((n, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(n, _)| *n);
    done.into_iter().map(|(_, result)| result).collect()
}
