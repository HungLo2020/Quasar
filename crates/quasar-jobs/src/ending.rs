use crate::state::Ending;
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Where a job leaves how it ended, for its handle. Whoever waits gives up the
/// lock meanwhile, so nobody has to wait for another waiter.
#[derive(Default)]
struct Slot {
    place: Mutex<Place>,
    changed: Condvar,
}

#[derive(Default)]
enum Place {
    #[default]
    Pending,
    Here(Ending),
    Taken,
    /// The job went away without an ending.
    Lost,
}

/// What a handle finds.
pub(crate) enum Found {
    Ending(Ending),
    Pending,
    Taken,
    Lost,
}

pub(crate) fn pair() -> (EndingSender, EndingReceiver) {
    let slot = Arc::new(Slot::default());
    (EndingSender(Arc::clone(&slot)), EndingReceiver(slot))
}

/// The job's side.
pub(crate) struct EndingSender(Arc<Slot>);
impl EndingSender {
    /// Hands the ending over. Gives it back when nobody has the handle.
    pub(crate) fn send(&self, ending: Ending) -> Option<Ending> {
        if Arc::strong_count(&self.0) == 1 {
            return Some(ending);
        }
        self.0.set(Place::Here(ending));
        None
    }
}
impl Drop for EndingSender {
    fn drop(&mut self) {
        let pending = matches!(*self.0.lock(), Place::Pending);
        if pending {
            self.0.set(Place::Lost);
        }
    }
}

impl Slot {
    fn lock(&self) -> std::sync::MutexGuard<'_, Place> {
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn set(&self, place: Place) {
        *self.lock() = place;
        self.changed.notify_all();
    }
}

/// The handle's side.
pub(crate) struct EndingReceiver(Arc<Slot>);
impl EndingReceiver {
    /// Takes the ending, waiting for it at most `timeout`, or as long as it
    /// takes with `None`.
    pub(crate) fn take(&self, timeout: Option<Duration>) -> Found {
        // A time too far away to be told is as good as no limit.
        let end = timeout.map(|timeout| Instant::now().checked_add(timeout));
        let mut place = self.0.lock();
        loop {
            match std::mem::replace(&mut *place, Place::Taken) {
                Place::Here(ending) => {
                    // `set` woke every waiter; the others find `Taken`.
                    return Found::Ending(ending);
                }
                Place::Taken => return Found::Taken,
                Place::Lost => {
                    *place = Place::Lost;
                    return Found::Lost;
                }
                Place::Pending => *place = Place::Pending,
            }
            place = if let Some(Some(end)) = end {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Found::Pending;
                }
                let woken = self.0.changed.wait_timeout(place, left);
                woken.unwrap_or_else(PoisonError::into_inner).0
            } else {
                let woken = self.0.changed.wait(place);
                woken.unwrap_or_else(PoisonError::into_inner)
            };
        }
    }
}
