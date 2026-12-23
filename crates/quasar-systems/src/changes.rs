//! What land and its plants have in common: who follows their changes, and
//! when these are saved.
use std::time::{Duration, Instant};

/// How often files are looked at for changes.
pub(crate) const RECHECK: Duration = Duration::from_secs(1);
/// Changes are saved this long after the first of them, or after a save that
/// failed.
const SAVE_AFTER: Duration = Duration::from_secs(1);

/// Tells one making of something from another.
pub(crate) fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Where something was changed, in order, for those who follow it.
pub(crate) struct ChangeLog<T> {
    list: Vec<T>,
    forgotten: u64,
    most: usize,
}

impl<T> ChangeLog<T> {
    /// Remembers the last `most` changes.
    pub fn new(most: usize) -> Self {
        Self {
            list: Vec::new(),
            forgotten: 0,
            most,
        }
    }

    pub fn note(&mut self, changes: impl IntoIterator<Item = T>) {
        self.list.extend(changes);
        if self.list.len() > self.most {
            let old = self.list.len() - self.most / 2;
            self.list.drain(..old);
            self.forgotten += old as u64;
        }
    }

    /// How many changes there were.
    pub fn version(&self) -> u64 {
        self.forgotten + self.list.len() as u64
    }

    /// The changes since a version, or `None` when that is too long ago.
    pub fn since(&self, version: u64) -> Option<&[T]> {
        let from = version.checked_sub(self.forgotten)?;
        self.list.get(from as usize..)
    }
}

/// When to save changes.
#[derive(Default)]
pub(crate) struct Saving {
    /// Since when something waits to be saved.
    since: Option<Instant>,
    failed: Option<String>,
}

impl Saving {
    /// Something changed.
    pub fn wait(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    pub fn is_due(&self) -> bool {
        self.since.is_some_and(|s| s.elapsed() >= SAVE_AFTER)
    }

    /// How saving `what` went. One that failed is told once and tried again
    /// later, and `problems` has it until it works.
    pub fn went(&mut self, what: &str, result: &Result<(), String>, problems: &mut Vec<String>) {
        let failed = result.as_ref().err();
        self.since = failed.map(|_| Instant::now());
        if self.failed.as_ref() == failed {
            return;
        }
        if let Some(old) = self.failed.take() {
            problems.retain(|p| *p != old);
        }
        if let Some(new) = failed {
            eprintln!("{what}: {new}");
            problems.push(new.clone());
            self.failed = Some(new.clone());
        }
    }
}
