//! Work that has to be done now, on several threads and without a pool.
use std::sync::atomic::{AtomicUsize, Ordering};

/// `work` on every item, on up to `threads` threads (`None`: one per
/// processor). Results keep the items' order. With one thread it runs on the
/// caller's. Starting threads takes about 0.1 ms: this is for work that takes
/// longer.
///
/// ```
/// let squares = quasar_jobs::parallel(None, vec![1, 2, 3], |n| n * n);
/// assert_eq!(squares, [1, 4, 9]);
/// ```
pub fn parallel<T: Send, R: Send>(
    threads: Option<usize>,
    items: Vec<T>,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let threads =
        threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    let threads = threads.min(items.len());
    if threads < 2 {
        return items.into_iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let items: Vec<_> = items
        .into_iter()
        .map(|item| std::sync::Mutex::new(Some(item)))
        .collect();
    let run = || {
        let mut results = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(slot) = items.get(i) else {
                return results;
            };
            let item = slot.lock().expect("taken once").take();
            results.push((i, work(item.expect("taken once"))));
        }
    };
    let mut results = std::thread::scope(|scope| {
        // The caller works too: its thread would only wait.
        let workers: Vec<_> = (1..threads).map(|_| scope.spawn(run)).collect();
        let mut results = run();
        for worker in workers {
            match worker.join() {
                Ok(more) => results.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        results
    });
    results.sort_unstable_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_work_keeps_its_order_and_its_limit() {
        for threads in [None, Some(1), Some(3), Some(100)] {
            let busy = AtomicUsize::new(0);
            let results = parallel(threads, (0..200).collect(), |i: usize| {
                let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                assert!(threads.is_none_or(|most| now <= most));
                std::thread::yield_now();
                busy.fetch_sub(1, Ordering::SeqCst);
                i * 2
            });
            assert!(results.into_iter().eq((0..200).map(|i| i * 2)));
        }
        let caller = std::thread::current().id();
        let on = parallel(Some(1), vec![(); 4], |()| std::thread::current().id());
        assert!(on.into_iter().all(|thread| thread == caller));
    }
}
