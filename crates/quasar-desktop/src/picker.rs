//! Open, save and folder pickers.
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};

/// Names a file of scripted answers for [`Picker::system`]; see
/// [`Picker::from_file`].
pub const ANSWERS_VARIABLE: &str = "QUASAR_PICKER_ANSWERS";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickKind {
    #[default]
    OpenFile,
    OpenFiles,
    Folder,
    /// A file to write, which may not exist yet. The desktop asks before
    /// one that does is replaced.
    Save,
}

/// Files the picker offers, such as `Images` for `png` and `jpg`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    /// Without the dot. Empty offers every file.
    pub extensions: Vec<String>,
}

/// What to ask for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickRequest {
    pub kind: PickKind,
    /// The picker's window title. The desktop has its own when empty.
    pub title: String,
    pub filters: Vec<FileFilter>,
    /// Where it starts; the desktop remembers the last place otherwise.
    pub folder: Option<PathBuf>,
    /// The suggested name when saving.
    pub file_name: Option<String>,
    /// The window it belongs to, as
    /// `quasar_window::GameWindow::portal_parent` gives it, so the picker
    /// stays on top of it.
    pub parent: Option<String>,
}

impl PickRequest {
    pub fn new(kind: PickKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
    /// Offers files ending in one of `extensions` (`["png", "jpg"]`). Several
    /// filters give the person a choice; the first is chosen at first.
    #[must_use]
    pub fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push(FileFilter {
            name: name.into(),
            extensions: extensions.iter().map(|&e| e.to_owned()).collect(),
        });
        self
    }
    #[must_use]
    pub fn folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.folder = Some(folder.into());
        self
    }
    #[must_use]
    pub fn file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = Some(name.into());
        self
    }
    #[must_use]
    pub fn parent(mut self, parent: Option<String>) -> Self {
        self.parent = parent;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerError {
    /// This desktop has no picker. Ask for a typed path instead.
    Unavailable(String),
    /// The picker was there but failed.
    Failed(String),
}

impl std::fmt::Display for PickerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "this desktop offers no file picker: {why}"),
            Self::Failed(why) => write!(f, "the file picker failed: {why}"),
        }
    }
}
impl std::error::Error for PickerError {}

/// The chosen paths; empty when the person cancelled.
pub(crate) type Answer = Result<Vec<PathBuf>, PickerError>;

/// Asks for files and folders: the desktop's own picker, or answers given in
/// advance for tests and agents.
#[derive(Clone, Debug)]
pub struct Picker {
    source: Source,
}

#[derive(Clone, Debug)]
enum Source {
    System,
    Scripted(Arc<Mutex<VecDeque<Answer>>>),
    /// A file of answers and how many lines have been used.
    File(PathBuf, Arc<Mutex<usize>>),
}

/// The desktop's picker.
impl Default for Picker {
    fn default() -> Self {
        Self::system()
    }
}

impl Picker {
    /// The desktop's picker, unless [`ANSWERS_VARIABLE`] is set: then
    /// answers come from that file.
    pub fn system() -> Self {
        match std::env::var_os(ANSWERS_VARIABLE) {
            Some(file) if !file.is_empty() => Self::from_file(file),
            _ => Self {
                source: Source::System,
            },
        }
    }

    /// Answers in this order and shows nothing. An empty list is a cancelled
    /// picker, and so is every question after the last answer.
    pub fn scripted(answers: impl IntoIterator<Item = Vec<PathBuf>>) -> Self {
        let answers = answers.into_iter().map(Ok).collect();
        Self {
            source: Source::Scripted(Arc::new(Mutex::new(answers))),
        }
    }

    /// Answers each question with the next line of a text file and shows
    /// nothing. A line is a path, or several separated by tabs; an empty line
    /// or the end of the file cancels. The file is read at each question, so
    /// lines can be added while the program runs.
    pub fn from_file(file: impl Into<PathBuf>) -> Self {
        Self {
            source: Source::File(file.into(), Arc::default()),
        }
    }

    /// Whether answers are given in advance rather than by a person.
    pub fn is_scripted(&self) -> bool {
        !matches!(self.source, Source::System)
    }

    /// Asks without waiting. `done` is called once from another thread (or
    /// at once, for a scripted answer) when [`Pick::take`] has the answer: a
    /// program that sleeps between events wakes itself there. Call this on
    /// the main thread; macOS allows no other.
    pub fn ask(&self, request: PickRequest, done: impl FnOnce() + Send + 'static) -> Pick {
        let (sender, answer) = channel();
        let scripted = match &self.source {
            Source::System => None,
            Source::Scripted(answers) => {
                Some(lock(answers).pop_front().unwrap_or_else(|| Ok(Vec::new())))
            }
            Source::File(file, used) => Some(next_line(file, &mut lock(used))),
        };
        if let Some(answer) = scripted {
            let _ = sender.send(answer);
            done();
        } else {
            system(request, move |answer| {
                let _ = sender.send(answer);
                done();
            });
        }
        Pick {
            answer,
            finished: false,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn next_line(file: &Path, used: &mut usize) -> Answer {
    let text = std::fs::read_to_string(file)
        .map_err(|error| PickerError::Failed(format!("{}: {error}", file.display())))?;
    let line = text.lines().nth(*used).unwrap_or_default();
    *used += 1;
    Ok(line
        .split('\t')
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect())
}

/// A picker that is open. Dropping it ignores the answer.
#[derive(Debug)]
pub struct Pick {
    answer: Receiver<Answer>,
    finished: bool,
}

impl Pick {
    /// The answer, once: the chosen paths, none if the person cancelled.
    /// `None` while the picker is open and after the answer was taken.
    pub fn take(&mut self) -> Option<Result<Vec<PathBuf>, PickerError>> {
        if self.finished {
            return None;
        }
        let answer = match self.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(PickerError::Failed("it closed without an answer".into()))
            }
        };
        self.finished = true;
        Some(answer)
    }

    /// Whether the picker still has no answer. Ask for one at a time.
    pub fn is_open(&self) -> bool {
        !self.finished
    }
}

fn spawn(work: impl FnOnce() + Send + 'static) {
    // When no thread can start, the sender is dropped and `take` says so.
    let _ = std::thread::Builder::new()
        .name("file-picker".into())
        .spawn(work);
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system(request: PickRequest, answer: impl FnOnce(Answer) + Send + 'static) {
    spawn(move || answer(crate::portal::pick(&request)));
}

#[cfg(any(windows, target_os = "macos"))]
fn system(request: PickRequest, answer: impl FnOnce(Answer) + Send + 'static) {
    let mut dialog = rfd::AsyncFileDialog::new();
    if !request.title.is_empty() {
        dialog = dialog.set_title(&request.title);
    }
    for filter in &request.filters {
        let extensions = match filter.extensions.is_empty() {
            true => vec!["*".to_owned()],
            false => filter.extensions.clone(),
        };
        dialog = dialog.add_filter(&filter.name, &extensions);
    }
    if let Some(folder) = &request.folder {
        dialog = dialog.set_directory(folder);
    }
    if let Some(name) = &request.file_name {
        dialog = dialog.set_file_name(name);
    }
    let one = |file: Option<rfd::FileHandle>| {
        file.into_iter()
            .map(|file| file.path().to_owned())
            .collect::<Vec<_>>()
    };
    // Made here, on the main thread; waited for on another.
    type Waiting = std::pin::Pin<Box<dyn Future<Output = Vec<PathBuf>> + Send>>;
    let waiting: Waiting = match request.kind {
        PickKind::OpenFile => {
            let dialog = dialog.pick_file();
            Box::pin(async move { one(dialog.await) })
        }
        PickKind::Folder => {
            let dialog = dialog.pick_folder();
            Box::pin(async move { one(dialog.await) })
        }
        PickKind::Save => {
            let dialog = dialog.save_file();
            Box::pin(async move { one(dialog.await) })
        }
        PickKind::OpenFiles => {
            let dialog = dialog.pick_files();
            Box::pin(async move {
                let files = dialog.await.unwrap_or_default();
                files.iter().map(|file| file.path().to_owned()).collect()
            })
        }
    };
    spawn(move || answer(Ok(block_on(waiting))));
}

#[cfg(any(windows, target_os = "macos"))]
fn block_on<T>(mut future: std::pin::Pin<Box<dyn Future<Output = T> + Send>>) -> T {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(std::thread::current())).into();
    let mut context = std::task::Context::from_waker(&waker);
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_answers_come_in_order_and_then_cancel() {
        let picker = Picker::scripted([vec!["/a".into()], vec![]]);
        let ask = || {
            let (done, called) = channel();
            let mut pick = picker.ask(PickRequest::default(), move || done.send(()).unwrap());
            called.recv().unwrap();
            assert!(pick.is_open());
            let answer = pick.take().expect("answered at once");
            assert!(!pick.is_open() && pick.take().is_none(), "only once");
            answer
        };
        assert_eq!(ask(), Ok(vec!["/a".into()]));
        assert_eq!(ask(), Ok(vec![]));
        assert_eq!(ask(), Ok(vec![]));
    }

    #[test]
    fn answers_can_be_added_to_a_file_while_the_program_runs() {
        let file = std::env::temp_dir().join(format!("quasar-answers-{}", std::process::id()));
        std::fs::write(&file, "/one\t/two\n\n").unwrap();
        let picker = Picker::from_file(&file);
        let ask = || picker.ask(PickRequest::default(), || {}).take().unwrap();
        assert_eq!(ask(), Ok(vec!["/one".into(), "/two".into()]));
        assert_eq!(ask(), Ok(vec![]));
        std::fs::write(&file, "/one\t/two\n\n/three\n").unwrap();
        assert_eq!(ask(), Ok(vec!["/three".into()]));
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(ask(), Err(PickerError::Failed(_))));
    }
}
