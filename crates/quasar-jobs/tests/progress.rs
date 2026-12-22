use quasar_jobs::{JobErrorKind, JobPool, JobPoolConfig, JobStatus, ProgressUnit};
use std::convert::Infallible;
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::time::Duration;

const NEVER: Duration = Duration::from_secs(3600);

#[test]
fn a_job_reports_steps_with_and_without_a_total() {
    let pool = JobPool::manual();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let job = pool
        .spawn(|context| {
            context.step("Looking for files");
            context.step_of("Copying", 4, ProgressUnit::Bytes);
            context.advance(1);
            context.describe("Copying a.txt");
            Ok::<_, Infallible>(())
        })
        .unwrap();
    assert_eq!(job.progress(), None);
    let sink = seen.clone();
    job.on_update(Duration::ZERO, move |update| {
        let progress = update.progress.clone().unwrap_or_default();
        let line = (update.status, progress.message.clone(), progress.fraction());
        sink.lock().unwrap().push(line);
    });
    pool.run_all();
    let line = |status, text: &str, fraction| (status, text.to_owned(), fraction);
    use JobStatus::{Completed, Queued, Running};
    assert_eq!(
        *seen.lock().unwrap(),
        [
            line(Queued, "", None),
            line(Running, "", None),
            line(Running, "Looking for files", None),
            line(Running, "Copying", Some(0.0)),
            line(Running, "Copying", Some(0.25)),
            line(Running, "Copying a.txt", Some(0.25)),
            line(Completed, "Copying a.txt", Some(0.25)),
        ]
    );
    let last = job.progress().unwrap();
    assert_eq!((last.done, last.total), (1, Some(4)));
    assert_eq!(last.unit, ProgressUnit::Bytes);
}

#[test]
fn reports_in_between_are_limited_and_the_numbers_stay_exact() {
    let pool = JobPool::new(JobPoolConfig::new(2, 16)).unwrap();
    let job = pool
        .spawn(|context| {
            context.step_of("Counting", 100_000, ProgressUnit::Items);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| (0..25_000).for_each(|_| context.advance(1)));
                }
            });
            Ok::<_, Infallible>(())
        })
        .unwrap();
    let (sender, updates) = mpsc::channel();
    job.on_update(NEVER, move |update| {
        let _ = sender.send(update.status);
    });
    job.wait().unwrap();
    pool.shutdown().unwrap();
    assert_eq!(job.progress().unwrap().done, 100_000);
    // Setting it, starting, the step and the end, whichever came after.
    let updates: Vec<_> = updates.try_iter().collect();
    assert!(updates.len() <= 4, "{updates:?}");
    assert_eq!(updates.last(), Some(&JobStatus::Completed));
}

#[test]
fn a_cancel_waits_for_an_uncancellable_stretch() {
    let pool = JobPool::new(JobPoolConfig::new(1, 16)).unwrap();
    let run = |check_after: bool| {
        let gate = Arc::new(Barrier::new(2));
        let inside = gate.clone();
        let job = pool
            .spawn(move |context| {
                context.uncancellable(|| {
                    inside.wait();
                    inside.wait();
                    assert!(!context.is_cancelled());
                });
                if check_after {
                    context.check_cancelled()?;
                }
                Ok::<_, quasar_jobs::JobError>("installed")
            })
            .unwrap();
        gate.wait();
        assert!(!job.can_cancel());
        job.cancel();
        gate.wait();
        job.wait()
    };
    assert_eq!(run(false).unwrap(), "installed");
    assert_eq!(run(true).unwrap_err().kind(), JobErrorKind::Cancelled);
}

#[test]
fn an_uncancellable_stretch_that_panics_still_ends() {
    let pool = JobPool::manual();
    let job = pool
        .spawn(|context| {
            let stretch = std::panic::AssertUnwindSafe(|| {
                context.uncancellable(|| panic!("inside"));
            });
            assert!(std::panic::catch_unwind(stretch).is_err());
            Ok::<_, Infallible>(context.is_cancelled())
        })
        .unwrap();
    pool.run_all();
    assert!(!job.wait().unwrap());
}

#[test]
fn watchers_hear_of_every_way_a_job_ends() {
    let pool = JobPool::manual();
    let watch = |job: &quasar_jobs::JobHandle<()>| {
        let last = Arc::new(Mutex::new(None));
        let sink = last.clone();
        job.on_update(NEVER, move |update| {
            *sink.lock().unwrap() = Some(update.status);
        });
        last
    };
    let ok = |_: &_| Ok::<_, Infallible>(());
    let done = pool.spawn(ok).unwrap();
    pool.run_all();
    // Watched only after it ended.
    assert_eq!(*watch(&done).lock().unwrap(), Some(JobStatus::Completed));

    let cancelled = pool.spawn(ok).unwrap();
    let child = pool
        .spawn_with_dependencies(&[cancelled.dependency()], ok)
        .unwrap();
    let (cancelled_end, child_end) = (watch(&cancelled), watch(&child));
    cancelled.cancel();
    assert_eq!(*cancelled_end.lock().unwrap(), Some(JobStatus::Cancelled));
    assert_eq!(*child_end.lock().unwrap(), Some(JobStatus::Failed));

    let left = pool.spawn(ok).unwrap();
    let left_end = watch(&left);
    drop(pool);
    assert_eq!(*left_end.lock().unwrap(), Some(JobStatus::Cancelled));
}

#[test]
fn a_watcher_that_panics_is_dropped_and_the_job_goes_on() {
    let pool = JobPool::new(JobPoolConfig::new(1, 4)).unwrap();
    let gate = Arc::new(Barrier::new(2));
    let inside = gate.clone();
    let job = pool
        .spawn(move |context| {
            inside.wait();
            context.step("Working");
            Ok::<_, Infallible>(7)
        })
        .unwrap();
    job.on_update(NEVER, |update| {
        assert!(update.progress.is_none(), "expected in this test");
    });
    gate.wait();
    assert_eq!(job.wait().unwrap(), 7);
}
