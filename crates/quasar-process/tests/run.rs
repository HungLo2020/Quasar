//! Programs run to their end, out of time, and cancelled.
#![cfg(unix)]
use quasar_process::*;
use std::{
    process::Command,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

fn sh(script: &str) -> Run {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    Run::new(command)
}

/// Whether a process runs; one that ended and was not waited for does not.
fn alive(pid: &str) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let out = out.unwrap().stdout;
    !out.is_empty() && !out.starts_with(b"Z")
}

fn ends(pid: &str) {
    let until = Instant::now() + Duration::from_secs(20);
    while alive(pid) {
        assert!(Instant::now() < until, "{pid} still runs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn input_goes_in_and_both_outputs_come_out() {
    // More than a pipe holds, in both directions at once.
    let text = "0123456789abcdef".repeat(60_000);
    let done = sh("cat; echo oops >&2; exit 3")
        .input(text.as_bytes())
        .run();
    let done = done.unwrap();
    assert!(done.out_text() == text, "the output is the input");
    assert_eq!(done.err_text(), "oops\n");
    assert_eq!(done.ended, Ended::Exited);
    assert_eq!(done.status.unwrap().code(), Some(3));
    assert!(!done.success() && !done.cut);
    assert_eq!(done.to_string(), "ended with exit status: 3");

    assert!(sh("cat").run().unwrap().success(), "nothing to read");
    assert!(sh("exit 0").input(text).run().unwrap().success(), "unread");
    assert!(Run::new(Command::new("no-such-program")).run().is_err());
}

#[test]
fn lines_come_while_the_program_runs() {
    let (lines, incoming) = mpsc::channel();
    let (ended, end) = mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let run = sh(&format!(
        "echo first; echo second >&2; while [ ! -e '{}' ]; do sleep 0.05; done",
        go.display()
    ))
    .on_line(move |stream, line| lines.send((stream, line.to_owned())).unwrap())
    .on_end(move || ended.send(()).unwrap());
    let run = run.start().unwrap();
    let mut got: Vec<_> = (0..2)
        .map(|_| incoming.recv_timeout(Duration::from_secs(20)).unwrap())
        .collect();
    got.sort_by_key(|(stream, _)| *stream == Stream::Err);
    assert_eq!(
        got,
        [
            (Stream::Out, "first".to_owned()),
            (Stream::Err, "second".to_owned())
        ]
    );
    assert!(run.finished().is_none(), "it waits for the file");
    std::fs::write(&go, "").unwrap();
    end.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(run.finished().is_some());
}

#[test]
fn output_past_the_limit_is_dropped_but_still_read() {
    let count = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&count);
    let done = sh("seq 1 200000")
        .output_limit(1000)
        .on_line(move |_, _| *counted.lock().unwrap() += 1)
        .run()
        .unwrap();
    assert!(done.success() && done.cut);
    assert_eq!(done.out.len(), 1000);
    assert_eq!(*count.lock().unwrap(), 200_000);
}

#[test]
fn a_slow_reader_of_lines_still_gets_them_all() {
    // Three buffers full, and more time spent on lines than is waited for
    // output after the end.
    let done = sh("head -c 40000 /dev/zero | tr '\\0' x | fold -w 999; echo")
        .on_line(|_, _| std::thread::sleep(Duration::from_millis(20)))
        .run()
        .unwrap();
    assert!(done.success() && !done.cut);
    assert_eq!(done.out.len(), 40_000 + 40 + 1);
}

#[test]
fn output_that_nobody_takes_is_given_up_and_said_to_be_missing() {
    let (free, stuck) = mpsc::channel::<()>();
    let stuck = Mutex::new(stuck);
    let started = Instant::now();
    let done = sh("echo one; echo two")
        .on_line(move |_, _| {
            let _ = stuck.lock().unwrap().recv();
        })
        .run()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(done.success() && done.cut);
    drop(free);
}

#[test]
fn a_time_limit_stops_everything_the_program_started() {
    // The helper ignores the request to end.
    let started = Instant::now();
    let done = sh("(trap '' TERM; while :; do sleep 0.1; done) & echo $!; wait")
        .time_limit(Duration::from_millis(500))
        .grace(Duration::from_millis(100))
        .run()
        .unwrap();
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert_eq!(done.ended, Ended::TimedOut);
    assert!(!done.success());
    assert_eq!(done.to_string(), "took too long and was stopped");
    ends(done.out_text().trim());
}

#[test]
fn cancelling_from_another_thread_ends_the_wait() {
    let (lines, incoming) = mpsc::channel();
    let run = sh("sleep 1000 & echo $!; trap 'echo bye; exit 0' TERM; wait")
        .on_line(move |_, line| drop(lines.send(line.to_owned())))
        .start()
        .unwrap();
    let helper = incoming.recv_timeout(Duration::from_secs(20)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(run.finished().is_none());
    let stopper = run.stopper();
    let done = std::thread::scope(|s| {
        s.spawn(|| stopper.stop());
        run.wait()
    });
    assert_eq!(done.ended, Ended::Cancelled);
    assert!(!done.success(), "it said 0, but did not finish its work");
    assert!(done.out_text().ends_with("bye\n"), "it could tidy up");
    ends(&helper);
    stopper.stop();
}

#[test]
fn dropping_stops_at_once() {
    let started = Instant::now();
    let run = sh("trap '' TERM; while :; do sleep 0.1; done")
        .grace(Duration::from_secs(100))
        .start()
        .unwrap();
    let id = run.id().to_string();
    assert!(alive(&id));
    // A stop that waits for the program is cut short too.
    run.stopper().stop();
    drop(run);
    assert!(!alive(&id));
    assert!(started.elapsed() < Duration::from_secs(50));
}

#[test]
fn a_program_left_in_the_background_is_not_waited_for() {
    let started = Instant::now();
    let done = sh("sleep 60 & echo $!").run().unwrap();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(done.success());
    let helper = done.out_text().trim().to_owned();
    assert!(alive(&helper), "it was left running on purpose");
    let _ = Command::new("kill").arg(&helper).status();
}
