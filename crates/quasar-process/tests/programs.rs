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
