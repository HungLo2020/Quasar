use crate::{Highlighter, Language, LineSpans, Token, lines::LineCache};
use quasar_document::{Document, Rope};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Lines coloured beyond the ones shown when a thread does it, so that
/// scrolling shows colour.
const MARGIN: usize = 64;
/// More edits than this in one step are followed as one.
const MANY_EDITS: usize = 64;

/// One thread that colours documents in the background. Clones share it, and
/// it ends with the last of them.
#[derive(Clone)]
pub struct HighlightWorker(Arc<Handle>);

/// Tells the thread to end when the last clone goes.
struct Handle(Arc<Shared>);

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    on_ready: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Queue {
    /// The newest request for each document.
    jobs: HashMap<u64, Job>,
    closed: Vec<u64>,
    stop: bool,
}

struct Job {
    language: Language,
    text: Rope,
    version: u64,
    ranges: Vec<Range<usize>>,
    /// The first line edited since the document's previous request.
    dirty_from: usize,
    answer: mpsc::Sender<Answer>,
}

struct Answer {
    version: u64,
    /// The first line of each range and the spans from there.
    ranges: Vec<(usize, Vec<LineSpans>)>,
}

impl std::fmt::Debug for HighlightWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HighlightWorker")
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.queue().stop = true;
        self.0.wake.notify_all();
    }
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        let mut states: HashMap<u64, Highlighter> = HashMap::new();
        loop {
            let (id, job) = {
                let mut queue = self.queue();
                loop {
                    for id in std::mem::take(&mut queue.closed) {
                        states.remove(&id);
                    }
                    if queue.stop {
                        return;
                    }
                    if let Some(id) = queue.jobs.keys().next().copied() {
                        break (id, queue.jobs.remove(&id).expect("just seen"));
                    }
                    queue = self
                        .wake
                        .wait(queue)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            let highlighter = states
                .entry(id)
                .or_insert_with(|| Highlighter::new(job.language));
            highlighter.invalidate(job.dirty_from);
            // A newer request for the same document takes over.
            let keep_going = || {
                let queue = self.queue();
                !queue.stop && !queue.jobs.contains_key(&id) && !queue.closed.contains(&id)
            };
            let ranges: Option<Vec<_>> = job
                .ranges
                .into_iter()
                .map(|lines| {
                    let first = lines.start;
                    let spans = highlighter.spans_while(&job.text, lines, keep_going)?;
                    Some((first, spans))
                })
                .collect();
            if let Some(ranges) = ranges
                && job
                    .answer
                    .send(Answer {
                        version: job.version,
                        ranges,
                    })
                    .is_ok()
            {
                (self.on_ready)();
            }
        }
    }
}

impl HighlightWorker {
    /// Starts the thread. `on_ready` is called on it when colours have
    /// arrived for some document: wake the window there.
    pub fn new(on_ready: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            wake: Condvar::new(),
            on_ready: Box::new(on_ready),
        });
        let run = shared.clone();
        std::thread::Builder::new()
            .name("syntax colours".into())
            .spawn(move || run.run())?;
        Ok(Self(Arc::new(Handle(shared))))
    }

    fn submit(&self, id: u64, mut job: Job) {
        let shared = &self.0.0;
        let mut queue = shared.queue();
        if let Some(waiting) = queue.jobs.get(&id) {
            job.dirty_from = job.dirty_from.min(waiting.dirty_from);
        }
        queue.jobs.insert(id, job);
        shared.wake.notify_one();
    }

    fn close(&self, id: u64) {
        let shared = &self.0.0;
        let mut queue = shared.queue();
        queue.jobs.remove(&id);
        queue.closed.push(id);
        shared.wake.notify_one();
    }
}

/// The background thread as one document sees it.
#[derive(Debug)]
struct Remote {
    worker: HighlightWorker,
    id: u64,
    send: mpsc::Sender<Answer>,
    answers: mpsc::Receiver<Answer>,
    /// What was asked for last and is not answered yet.
    pending: Option<(u64, Vec<Range<usize>>)>,
}

impl Remote {
    fn new(worker: HighlightWorker) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (send, answers) = mpsc::channel();
        Self {
            worker,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            send,
            answers,
            pending: None,
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.worker.close(self.id);
    }
}

#[derive(Debug)]
enum Engine {
    Here(Highlighter),
    Remote(Remote),
}

/// The colours of one document, kept current while it is edited.
///
/// Call [`update`](Self::update) with the lines on screen, then draw
/// [`line`](Self::line). An edit moves the colours of the lines below it, so
/// nothing flickers while new ones are worked out.
#[derive(Debug)]
pub struct Highlights {
    language: Language,
    /// The document version the lines are at, once one was seen.
    version: Option<u64>,
    lines: LineCache,
    engine: Engine,
}

impl Highlights {
    /// Works everything out inside [`update`](Self::update): always current,
    /// but the first jump to the end of a huge file takes a moment.
    pub fn new(language: Language) -> Self {
        Self {
            language,
            version: None,
            lines: LineCache::default(),
            engine: Engine::Here(Highlighter::new(language)),
        }
    }

    /// Works colours out on a thread. Lines have their old colours, or none,
    /// until they arrive.
    pub fn with_worker(language: Language, worker: &HighlightWorker) -> Self {
        Self {
            engine: Engine::Remote(Remote::new(worker.clone())),
            ..Self::new(language)
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// Colours the document as another language from now on.
    pub fn set_language(&mut self, language: Language) {
        if language != self.language {
            *self = match &self.engine {
                Engine::Here(_) => Self::new(language),
                Engine::Remote(r) => Self::with_worker(language, &r.worker),
            };
        }
    }

    /// Changes whenever any line's colours do, for caches of drawn text.
    pub fn revision(&self) -> u64 {
        self.lines.revision
    }

    /// Follows the document's edits and sees to the colours of the lines
    /// `shown` (one range for each view). Call it before drawing; it does
    /// nothing when nothing changed. True when some colours changed.
    pub fn update(&mut self, document: &Document, shown: &[Range<usize>]) -> bool {
        let before = self.lines.revision;
        self.follow(document);
        self.receive();
        let count = document.line_count();
        let margin = match self.engine {
            Engine::Here(_) => 0,
            Engine::Remote(_) => MARGIN,
        };
        let shown = merged(shown, margin, count);
        self.lines.evict_far(&shown);
        let missing: Vec<Range<usize>> = shown
            .into_iter()
            .filter_map(|r| Some(self.lines.first_missing(r.start, r.end)?..r.end))
            .collect();
        if missing.is_empty() {
            return self.lines.revision != before;
        }
        let version = document.version();
        let dirty_from = self.lines.dirty_from;
        match &mut self.engine {
            Engine::Here(highlighter) => {
                highlighter.invalidate(dirty_from);
                self.lines.dirty_from = usize::MAX;
                for lines in missing {
                    let first = lines.start;
                    let spans = highlighter.spans(document.rope(), lines);
                    self.lines.apply(version, version, first, spans);
                }
            }
            Engine::Remote(remote) => {
                let wanted = Some((version, missing.clone()));
                if remote.pending != wanted {
                    self.lines.dirty_from = usize::MAX;
                    let job = Job {
                        language: self.language,
                        text: document.rope().clone(),
                        version,
                        ranges: missing,
                        dirty_from,
                        answer: remote.send.clone(),
                    };
                    remote.worker.submit(remote.id, job);
                    remote.pending = wanted;
                }
            }
        }
        self.lines.revision != before
    }

    /// Like [`update`](Self::update), but waits for the thread until the
    /// lines are current. False when `timeout` passed first.
    pub fn wait(&mut self, document: &Document, shown: &[Range<usize>], timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        loop {
            self.update(document, shown);
            if self.is_current(shown) {
                return true;
            }
            let Engine::Remote(remote) = &self.engine else {
                return true;
            };
            let left = until.saturating_duration_since(Instant::now());
            let Ok(answer) = remote.answers.recv_timeout(left) else {
                return false;
            };
            self.accept(answer);
        }
    }

    /// Whether every line in `shown` has its final colours.
    pub fn is_current(&self, shown: &[Range<usize>]) -> bool {
        shown
            .iter()
            .all(|r| self.lines.first_missing(r.start, r.end).is_none())
    }

    /// The spans of a line, once there are any.
    pub fn line(&self, line: usize) -> Option<LineSpans> {
        self.lines.spans(line).map(|(spans, _)| spans)
    }

    /// The token at a byte of a line, plain where nothing is known.
    pub fn token_at(&self, line: usize, byte: usize) -> Token {
        let Some((spans, _)) = self.lines.spans(line) else {
            return Token::Plain;
        };
        let i = spans.partition_point(|s| s.end as usize <= byte);
        spans
            .get(i)
            .filter(|s| s.start as usize <= byte)
            .map_or(Token::Plain, |s| s.token)
    }

    fn follow(&mut self, document: &Document) {
        let version = document.version();
        let Some(seen) = self.version.replace(version) else {
            self.lines = LineCache::new(document.line_count());
            return;
        };
        if seen == version {
            return;
        }
        match document.changes_since(seen) {
            Some(changes) if changes.clone().nth(MANY_EDITS).is_none() => {
                for change in changes {
                    let (first, old, new) = change.lines();
                    self.lines.edit(version, first, old, new);
                }
            }
            Some(changes) => {
                let first = changes.map(|c| c.start.0).min().unwrap_or(0);
                self.lines.edit_many(version, first, document.line_count());
            }
            None => self.lines.edit_many(version, 0, document.line_count()),
        }
    }

    fn receive(&mut self) {
        while let Engine::Remote(remote) = &self.engine
            && let Ok(answer) = remote.answers.try_recv()
        {
            self.accept(answer);
        }
    }

    fn accept(&mut self, answer: Answer) {
        let Engine::Remote(remote) = &mut self.engine else {
            return;
        };
        if remote
            .pending
            .as_ref()
            .is_some_and(|(version, _)| *version <= answer.version)
        {
            remote.pending = None;
        }
        let current = self.version.unwrap_or(0);
        for (first, spans) in answer.ranges {
            self.lines.apply(answer.version, current, first, spans);
        }
    }
}

/// The ranges in order, joined where they touch, `margin` lines larger at
/// both ends.
fn merged(shown: &[Range<usize>], margin: usize, count: usize) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = shown
        .iter()
        .filter(|r| !r.is_empty())
        .map(|r| r.start.saturating_sub(margin)..r.end.saturating_add(margin).min(count))
        .collect();
    ranges.sort_unstable_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}
