//! What the editor measures about itself, for the Profiler and Memory
//! panels and the `stats` action: frame times the window reports, how
//! long each action took, and heap use when the editor binary counts its
//! allocations (`quasar_memory::CountingAllocator`).
use quasar_profile::Distribution;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;

/// Frames and actions kept.
pub const WINDOW: usize = 240;

/// Heap use at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemorySample {
    pub live_bytes: u64,
    pub peak_bytes: u64,
    pub allocations: u64,
}

/// Reads heap use (set by binaries that install a counting allocator).
pub type MemoryProbe = Arc<dyn Fn() -> MemorySample + Send + Sync>;

/// See the module docs.
#[derive(Clone, Default)]
pub struct EditorStats {
    frames: VecDeque<u64>,
    actions: VecDeque<(String, u64)>,
    redraws: u64,
    frames_seen: u64,
    pub(crate) memory: Option<MemoryProbe>,
}

impl std::fmt::Debug for EditorStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorStats")
            .field("frames", &self.frames.len())
            .field("actions", &self.actions.len())
            .finish_non_exhaustive()
    }
}

fn push<T>(q: &mut VecDeque<T>, v: T) {
    if q.len() == WINDOW {
        q.pop_front();
    }
    q.push_back(v);
}

impl EditorStats {
    /// One window frame's CPU time in microseconds, and whether it drew.
    pub fn record_frame(&mut self, micros: u64, drew: bool) {
        push(&mut self.frames, micros);
        self.frames_seen += 1;
        self.redraws += u64::from(drew);
    }

    pub(crate) fn record_action(&mut self, name: &str, micros: u64) {
        push(&mut self.actions, (name.to_owned(), micros));
    }

    /// Frame CPU times (microseconds) over the window.
    pub fn frames(&self) -> Distribution {
        Distribution::from_values(self.frames.iter().copied())
    }

    /// Action times (microseconds) over the window.
    pub fn actions(&self) -> Distribution {
        Distribution::from_values(self.actions.iter().map(|(_, t)| *t))
    }

    /// The latest actions with their times, newest first.
    pub fn recent_actions(&self, n: usize) -> Vec<(String, u64)> {
        self.actions.iter().rev().take(n).cloned().collect()
    }

    /// Frames the window ran and how many of them drew.
    pub fn redraws(&self) -> (u64, u64) {
        (self.frames_seen, self.redraws)
    }

    pub fn memory(&self) -> Option<MemorySample> {
        self.memory.as_ref().map(|m| m())
    }

    /// The `stats` action's result.
    pub fn to_json(&self) -> Value {
        let d = |d: Distribution| json!({"samples": d.samples, "mean_us": d.mean.round(), "p50_us": d.p50, "p99_us": d.p99, "max_us": d.max});
        let recent: Vec<Value> = self
            .recent_actions(10)
            .into_iter()
            .map(|(n, t)| json!({"action": n, "us": t}))
            .collect();
        json!({
            "frames": d(self.frames()),
            "actions": d(self.actions()),
            "recent_actions": recent,
            "window_frames": self.frames_seen,
            "redraws": self.redraws,
            "memory": self.memory().map(|m| json!({"live_bytes": m.live_bytes, "peak_bytes": m.peak_bytes, "allocations": m.allocations})),
        })
    }
}

/// Bytes as a short text (`12.3 MB`).
pub fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.2} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

/// A probe reading `allocator`, the binary's `#[global_allocator]`.
///
/// ```ignore
/// #[global_allocator]
/// static ALLOC: quasar_memory::CountingAllocator = quasar_memory::CountingAllocator::new();
/// editor.set_memory_probe(Some(quasar_editor::stats::counting_probe(&ALLOC)));
/// ```
#[cfg(feature = "memory-stats")]
pub fn counting_probe(allocator: &'static quasar_memory::CountingAllocator) -> MemoryProbe {
    Arc::new(move || {
        let s = allocator.stats();
        MemorySample {
            live_bytes: s.live_bytes,
            peak_bytes: s.peak_bytes,
            allocations: s.allocations,
        }
    })
}
