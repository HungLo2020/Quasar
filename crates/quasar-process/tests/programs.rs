#![cfg(unix)]
use quasar_process::find_program;

#[cfg(target_os = "linux")]
fn alive(pid: i32) -> bool {
    // A process that has ended but was not waited for still counts, so its
    // state is looked at.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        !s.rsplit(')')
            .next()
            .unwrap_or("")
            .trim_start()
            .starts_with('Z')
    })
}

#[test]
#[cfg(target_os = "linux")]
fn stopping_a_program_stops_what_it_started() {
    use quasar_process::{prepare, stop};
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    // The helper ignores the request to end; the group is killed then.
    let script = format!(
        "(trap '' TERM; echo $BASHPID > {0}.tmp; mv {0}.tmp {0}; while :; do sleep 1; done) & wait",
        file.display()
    );
    let mut child = prepare(Command::new("bash").arg("-c").arg(script))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while !file.exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let helper: i32 = std::fs::read_to_string(&file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(helper));
    stop(&mut child, Duration::from_millis(100));
    while alive(helper) {
        assert!(Instant::now() < until, "the helper still runs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[cfg(target_os = "linux")]
fn only_a_program_that_was_not_waited_for_is_stopped() {
    use quasar_process::{has_ended, kill_group, prepare, stop};
    use std::{io::Read, process::*, time::Duration};
    for waited_for in [false, true] {
        // It ends at once and leaves a helper behind in its group.
        let mut child = prepare(Command::new("sh").args(["-c", "sleep 60 >&2 & echo $!"]))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut helper = String::new();
        let mut out = child.stdout.take().unwrap();
        out.read_to_string(&mut helper).unwrap();
        let helper = helper.trim().parse().unwrap();
        while !has_ended(&mut child) {
            std::thread::yield_now();
        }
        if waited_for {
            // From here on the number may be another program's.
            assert!(child.wait().unwrap().success());
            assert!(has_ended(&mut child));
        }
        stop(&mut child, Duration::from_secs(20));
        if waited_for {
            std::thread::sleep(Duration::from_millis(20));
            assert!(
                alive(helper),
                "signalled a number that is no longer its own"
            );
            kill_group(child.id());
        }
        while alive(helper) {
            std::thread::yield_now();
        }
    }
}

#[test]
fn programs_are_found_by_name_or_path() {
    let sh = find_program("sh").expect("a shell");
    assert!(sh.is_absolute());
    assert_eq!(find_program(&sh), Some(sh));
    assert_eq!(find_program("no-such-program-here"), None);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes");
    std::fs::write(&file, "text").unwrap();
    assert_eq!(find_program(&file), None, "not a program");
}
