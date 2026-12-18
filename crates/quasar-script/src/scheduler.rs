//! Deterministic script threads with GSC-style waits and notifies.
use std::collections::BTreeMap;

use crate::{ObjectKey, Value};

/// A script thread. IDs grow from 1 and are never reused, and threads always
/// run in ID order, so scheduling never depends on timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThreadId(pub u32);

/// What a thread is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum ThreadState {
    /// Runs at the next opportunity.
    Ready,
    /// Sleeps until level time `until` (`wait`). A thread never wakes in
    /// the step it went to sleep, so `wait 0` yields to the next step.
    Sleeping {
        /// Level time (ms) to wake at.
        until: u64,
        /// The step it fell asleep in.
        since: u64,
    },
    /// Waits for `event` on `object` (`waittill`).
    Waiting {
        /// The object it listens on.
        object: ObjectKey,
        /// The event name.
        event: String,
    },
}

/// A thread woken by a notify, with the notify's arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct Wake {
    /// The thread.
    pub thread: ThreadId,
    /// The notify's arguments.
    pub args: Vec<Value>,
}

#[derive(Clone, Debug)]
struct Entry {
    state: ThreadState,
    /// `endon` conditions: the thread dies when one is notified.
    endon: Vec<(ObjectKey, String)>,
    /// Arguments of the notify that woke it, until taken.
    args: Vec<Value>,
}

/// The thread table a VM keeps its threads' scheduling in. The VM keeps
/// each thread's own state (program counter, locals) keyed by [`ThreadId`].
#[derive(Clone, Debug, Default)]
pub struct Scheduler {
    threads: BTreeMap<ThreadId, Entry>,
    next: u32,
    step: u64,
    now: u64,
    ended: Vec<ThreadId>,
}

impl Scheduler {
    /// An empty scheduler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a step at level time `now` (ms). Call once per tick before
    /// asking for [`runnable`](Self::runnable) threads.
    pub fn begin_step(&mut self, now: u64) {
        self.step += 1;
        self.now = now;
    }

    /// The level time of the current step.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// A new ready thread.
    pub fn spawn(&mut self) -> ThreadId {
        self.next += 1;
        let id = ThreadId(self.next);
        self.threads.insert(
            id,
            Entry {
                state: ThreadState::Ready,
                endon: Vec::new(),
                args: Vec::new(),
            },
        );
        id
    }

    /// Puts a thread to sleep for `ms` of level time.
    pub fn wait(&mut self, id: ThreadId, ms: u64) {
        let (until, since) = (self.now + ms, self.step);
        self.set(id, ThreadState::Sleeping { until, since });
    }

    /// Makes a thread wait for `event` on `object`.
    pub fn waittill(&mut self, id: ThreadId, object: ObjectKey, event: &str) {
        self.set(
            id,
            ThreadState::Waiting {
                object,
                event: event.to_string(),
            },
        );
    }

    /// Kills the thread when `event` is notified on `object`.
    pub fn endon(&mut self, id: ThreadId, object: ObjectKey, event: &str) {
        if let Some(t) = self.threads.get_mut(&id) {
            t.endon.push((object, event.to_string()));
        }
    }

    /// Ends a thread (it returned, or was killed).
    pub fn end(&mut self, id: ThreadId) {
        if self.threads.remove(&id).is_some() {
            self.ended.push(id);
        }
    }

    /// Threads ended since the last call (killed by `endon` or ended), so
    /// the VM can drop their state.
    pub fn take_ended(&mut self) -> Vec<ThreadId> {
        std::mem::take(&mut self.ended)
    }

    fn set(&mut self, id: ThreadId, state: ThreadState) {
        if let Some(t) = self.threads.get_mut(&id) {
            t.state = state;
        }
    }

    /// Notifies `event` on `object`: kills threads with a matching `endon`,
    /// then wakes every thread waiting for it, in ID order. Returns the
    /// woken threads.
    pub fn notify(&mut self, object: ObjectKey, event: &str, args: &[Value]) -> Vec<ThreadId> {
        let killed: Vec<ThreadId> = self
            .threads
            .iter()
            .filter(|(_, t)| t.endon.iter().any(|(o, e)| *o == object && e == event))
            .map(|(id, _)| *id)
            .collect();
        for id in killed {
            self.end(id);
        }
        let mut woken = Vec::new();
        for (id, t) in &mut self.threads {
            if matches!(&t.state, ThreadState::Waiting { object: o, event: e } if *o == object && e == event)
            {
                t.state = ThreadState::Ready;
                t.args = args.to_vec();
                woken.push(*id);
            }
        }
        woken
    }

    /// Ready threads, in ID order. Sleepers whose time has come (and that
    /// fell asleep in an earlier step) become ready first.
    pub fn runnable(&mut self) -> Vec<ThreadId> {
        let (now, step) = (self.now, self.step);
        self.threads
            .iter_mut()
            .filter_map(|(id, t)| {
                if let ThreadState::Sleeping { until, since } = t.state
                    && until <= now
                    && since < step
                {
                    t.state = ThreadState::Ready;
                }
                (t.state == ThreadState::Ready).then_some(*id)
            })
            .collect()
    }

    /// Whether a thread is ready to run now.
    pub fn is_ready(&self, id: ThreadId) -> bool {
        self.threads
            .get(&id)
            .is_some_and(|t| t.state == ThreadState::Ready)
    }

    /// Takes the arguments of the notify that woke a thread.
    pub fn take_args(&mut self, id: ThreadId) -> Vec<Value> {
        self.threads
            .get_mut(&id)
            .map(|t| std::mem::take(&mut t.args))
            .unwrap_or_default()
    }

    /// A thread's state (`None` once ended).
    pub fn state(&self, id: ThreadId) -> Option<&ThreadState> {
        self.threads.get(&id).map(|t| &t.state)
    }

    /// Live threads.
    pub fn len(&self) -> usize {
        self.threads.len()
    }

    /// Whether no thread is alive.
    pub fn is_empty(&self) -> bool {
        self.threads.is_empty()
    }

    /// Live threads with their states, in ID order (for debuggers and
    /// consoles).
    pub fn threads(&self) -> impl Iterator<Item = (ThreadId, &ThreadState)> {
        self.threads.iter().map(|(id, t)| (*id, &t.state))
    }
}
