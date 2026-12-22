//! Files of the asset folder that are read again when they change.
use crate::drafts;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// How long a file is trusted before it is looked at again.
const RECHECK: Duration = Duration::from_secs(1);

struct File<T> {
    changed: Option<SystemTime>,
    /// The draft it was read from, see [`drafts`].
    draft: u64,
    looked: Instant,
    /// [`drafts::changes`] when it was looked at.
    drafts: u64,
    content: Result<T, String>,
}

pub(crate) struct Files<T> {
    files: HashMap<String, File<T>>,
}

impl<T> Default for Files<T> {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
        }
    }
}

impl<T> Files<T> {
    /// What `read` makes of the text of `name`. `what` is what the files are
    /// called when one can't be used, which is printed once.
    pub fn get(
        &mut self,
        root: &Path,
        name: &str,
        what: &str,
        read: impl FnOnce(&str) -> Result<T, String>,
    ) -> Option<&T> {
        let now = Instant::now();
        let old = self.files.get(name);
        let drafts = drafts::changes();
        if old.is_none_or(|f| f.drafts != drafts || now - f.looked >= RECHECK) {
            let path = root.join(name);
            let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let draft = drafts::version(&path);
            // One that could not be used may need another file that is there
            // by now.
            let there = changed.is_some() || draft > 0;
            let same = old.is_some_and(|f| {
                f.changed == changed && f.draft == draft && there && f.content.is_ok()
            });
            if same {
                self.files
                    .entry(name.to_owned())
                    .and_modify(|f| (f.looked, f.drafts) = (now, drafts));
            } else {
                let content = drafts::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|text| read(&text));
                if let Err(e) = &content
                    && old.is_none_or(|f| f.content.as_ref().err() != Some(e))
                {
                    eprintln!("{what}: {name}: {e}");
                }
                let file = File {
                    changed,
                    draft,
                    looked: now,
                    drafts,
                    content,
                };
                self.files.insert(name.to_owned(), file);
            }
        }
        self.files[name].content.as_ref().ok()
    }

    /// Why files could not be used, by file.
    #[cfg(any(feature = "particles", feature = "sprites"))]
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files
            .iter()
            .filter_map(|(name, f)| Some((name.as_str(), f.content.as_ref().err()?.as_str())))
    }
}
