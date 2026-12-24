//! Waking an idle application: from another thread ([`WakeHandle`]) or
//! after a time ([`crate::AppContext::wake_after`]).
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Wakes the application's loop from any thread, so that a frame runs soon.
///
/// Get one from [`crate::AppContext::wake_handle`], give clones to background
/// work, and call [`wake`](Self::wake) after putting a result where
/// [`crate::Application::frame_update`] looks for it. Wake-ups that arrive
/// before the frame starts share that frame. Waking an application that has
/// ended, or a headless one (which never sleeps), does nothing.
#[derive(Clone, Default)]
pub struct WakeHandle {
    pending: Arc<AtomicBool>,
    #[cfg(feature = "desktop")]
    proxy: Option<quasar_window::winit::event_loop::EventLoopProxy<()>>,
}

impl std::fmt::Debug for WakeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WakeHandle").finish_non_exhaustive()
    }
}

impl WakeHandle {
    /// Asks for a frame. Cheap to call often.
    pub fn wake(&self) {
        // Only the first call since the last frame has to reach the loop.
        let first = !self.pending.swap(true, Ordering::AcqRel);
        #[cfg(feature = "desktop")]
        if let (true, Some(proxy)) = (first, &self.proxy) {
            let _ = proxy.send_event(());
        }
        #[cfg(not(feature = "desktop"))]
        let _ = first;
    }
}

/// What the runner keeps to know when to wake next.
#[derive(Default)]
pub(crate) struct Wakes {
    pub handle: WakeHandle,
    deadline: Cell<Option<Instant>>,
    /// The least time from the start of one frame to the next; never zero.
    interval: Cell<Option<Duration>>,
    /// During a frame: whether a redraw was asked for. It is asked of the
    /// window once, at the end of the frame.
    #[cfg(feature = "desktop")]
    redraw: Cell<Option<bool>>,
}

impl Wakes {
    #[cfg(feature = "desktop")]
    pub fn new(
        proxy: quasar_window::winit::event_loop::EventLoopProxy<()>,
        interval: Option<Duration>,
    ) -> Self {
        Self {
            handle: WakeHandle {
                proxy: Some(proxy),
                ..WakeHandle::default()
            },
            deadline: Cell::new(None),
            interval: Cell::new(interval),
            redraw: Cell::new(None),
        }
    }

    pub fn frame_interval(&self) -> Option<Duration> {
        self.interval.get()
    }

    pub fn set_frame_interval(&self, interval: Option<Duration>) {
        self.interval.set(interval.filter(|i| !i.is_zero()));
    }

    /// The earliest request wins; a time too far away to represent is never.
    pub fn after(&self, now: Instant, delay: Duration) {
        if let Some(at) = now.checked_add(delay) {
            self.deadline
                .set(Some(self.deadline.get().map_or(at, |old| old.min(at))));
        }
    }

    /// A frame starts: wake-ups from now on ask for another one.
    #[cfg(feature = "desktop")]
    pub fn begin_frame(&self, now: Instant) {
        // Acquire: results stored before a shared wake-up are visible now.
        self.handle.pending.swap(false, Ordering::AcqRel);
        self.redraw.set(Some(false));
        if self.deadline.get().is_some_and(|at| at <= now) {
            self.deadline.set(None);
        }
    }

    /// Notes that a redraw is wanted. False outside of a frame, where it has to
    /// be asked for at once.
    #[cfg(feature = "desktop")]
    pub fn redraw(&self) -> bool {
        let in_frame = self.redraw.get().is_some();
        if in_frame {
            self.redraw.set(Some(true));
        }
        in_frame
    }

    /// The frame ends. Whether it asked for a redraw.
    #[cfg(feature = "desktop")]
    pub fn end_frame(&self) -> bool {
        self.redraw.take() == Some(true)
    }

    /// Time until the asked-for frame, if one was asked for.
    #[cfg(feature = "desktop")]
    pub fn until(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .get()
            .map(|at| at.saturating_duration_since(now))
    }
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_timer_wins_and_clears_when_it_is_due() {
        let wakes = Wakes::default();
        let now = Instant::now();
        assert_eq!(wakes.until(now), None);
        wakes.after(now, Duration::from_secs(5));
        wakes.after(now, Duration::from_secs(2));
        wakes.after(now, Duration::from_secs(9));
        wakes.after(now, Duration::MAX);
        assert_eq!(wakes.until(now), Some(Duration::from_secs(2)));
        // An earlier frame leaves the timer running.
        wakes.begin_frame(now + Duration::from_secs(1));
        assert_eq!(
            wakes.until(now + Duration::from_secs(1)),
            Some(Duration::from_secs(1))
        );
        wakes.begin_frame(now + Duration::from_secs(2));
        assert_eq!(wakes.until(now), None);
    }

    #[test]
    fn a_frame_asks_for_one_redraw_at_its_end() {
        let wakes = Wakes::default();
        assert!(
            !wakes.redraw(),
            "outside of a frame it is asked for at once"
        );
        wakes.begin_frame(Instant::now());
        assert!(wakes.redraw() && wakes.redraw());
        assert!(wakes.end_frame());
        assert!(!wakes.redraw());
        wakes.begin_frame(Instant::now());
        assert!(!wakes.end_frame());
    }
}
