#![doc = include_str!("../README.md")]
mod run;
pub use run::{Ended, Finished, Run, Running, Stopper, Stream};

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};

/// Variables that tie `git` to one repository. A program started from a git
/// hook has them, and passed on they would point `git` at the wrong one.
const REPOSITORY_ENV: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// The search path when none that can be used is inherited.
#[cfg(unix)]
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
#[cfg(not(unix))]
const DEFAULT_PATH: &str = r"C:\Windows\System32;C:\Windows";

/// What a program should not inherit, as (name, new value or none): the
/// variables that tie `git` to a repository, and folders on the search path
/// that depend on the current folder. With those, opening a stranger's
/// project could run the programs in it.
///
/// [`prepare`] does this for a [`Command`]; use it for other ways to start a
/// program, such as a terminal.
pub fn clean_environment() -> Vec<(OsString, Option<OsString>)> {
    let mut out: Vec<(OsString, Option<OsString>)> = REPOSITORY_ENV
        .iter()
        .filter(|name| std::env::var_os(name).is_some())
        .map(|name| (OsString::from(name), None))
        .collect();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(path) = absolute_entries(&path) {
        out.push(("PATH".into(), Some(path)));
    }
    out
}

/// The search path without relative entries; `None` when it has none.
fn absolute_entries(path: &OsStr) -> Option<OsString> {
    let entries: Vec<PathBuf> = std::env::split_paths(path).collect();
    if !path.is_empty() && entries.iter().all(|e| e.is_absolute()) {
        return None;
    }
    let absolute: Vec<_> = entries.into_iter().filter(|e| e.is_absolute()).collect();
    if absolute.is_empty() {
        return Some(DEFAULT_PATH.into());
    }
    std::env::join_paths(absolute)
        .ok()
        .or_else(|| Some(DEFAULT_PATH.into()))
}

/// Gives a command a [clean environment](clean_environment) and, on Unix,
/// a process group of its own, so that [`stop`] also reaches what it starts.
pub fn prepare(command: &mut Command) -> &mut Command {
    for (name, value) in clean_environment() {
        // What the caller set for this command stays.
        if command.get_envs().any(|(set, _)| set == name) {
            continue;
        }
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console window of its own.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Stops a program started with [`prepare`], and what it started. It is
/// asked first and has `grace` to end by itself.
///
/// When it has ended, what it left behind is still stopped. After it was
/// waited for (`wait`, or a `try_wait` that found its end) nothing happens,
/// as its number may be another program's by then; use [`has_ended`] to look
/// without that.
pub fn stop(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    if ended(child.id(), false).is_err() {
        return;
    }
    ask_to_stop(child.id());
    let until = Instant::now() + grace;
    while Instant::now() < until && !has_ended(child) {
        std::thread::sleep(Duration::from_millis(5));
    }
    kill_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// Whether a program has ended. Unlike `try_wait`, this leaves it to be
/// waited for, so that [`stop`] still reaches what it started.
pub fn has_ended(child: &mut Child) -> bool {
    #[cfg(unix)]
    return ended(child.id(), false).unwrap_or(true);
    // Its number stays its own as long as `child` is there.
    #[cfg(not(unix))]
    matches!(child.try_wait(), Ok(Some(_)))
}

/// Whether the child process `id` has ended, or, with `wait`, once it has.
/// It is left to be waited for: until then its number, and its group's,
/// belongs to nobody else. An error means that it was waited for before.
#[cfg(unix)]
fn ended(id: u32, wait: bool) -> std::io::Result<bool> {
    let look = libc::WEXITED | libc::WNOWAIT | if wait { 0 } else { libc::WNOHANG };
    loop {
        // SAFETY: `info` is plain numbers and lives through the call.
        let (result, info) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let result = libc::waitid(libc::P_PID, id as libc::id_t, &mut info, look);
            (result, info)
        };
        if result == 0 {
            // Without an end to report, `info` stays zero.
            return Ok(info.si_signo != 0);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Asks the process group `id` to end (`SIGTERM`). Windows has no such
/// request, so nothing happens there.
pub fn ask_to_stop(id: u32) {
    #[cfg(unix)]
    signal(id, libc::SIGTERM);
    #[cfg(not(unix))]
    let _ = id;
}

/// Tells the process group `id` that its terminal is gone (`SIGHUP`), which
/// also ends shells that ignore being asked. Nothing happens on Windows.
pub fn hang_up(id: u32) {
    #[cfg(unix)]
    signal(id, libc::SIGHUP);
    #[cfg(not(unix))]
    let _ = id;
}

/// Ends the process group `id` at once. On Windows, the process and those
/// it started.
pub fn kill_group(id: u32) {
    #[cfg(unix)]
    signal(id, libc::SIGKILL);
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        let _ = prepare(command.args(["/T", "/F", "/PID", &id.to_string()]))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = id;
}

#[cfg(unix)]
fn signal(id: u32, signal: i32) {
    // 0 and 1 would mean this program's own group and every process.
    if let Ok(id) = i32::try_from(id)
        && id > 1
    {
        // SAFETY: `kill` takes two numbers and touches no memory.
        unsafe { libc::kill(-id, signal) };
    }
}

/// Where a program is: a path is looked at as it is, and a name is looked
/// for on the search path, only in folders that do not depend on the
/// current one.
pub fn find_program(name: impl AsRef<Path>) -> Option<PathBuf> {
    let name = name.as_ref();
    if name.components().count() > 1 {
        return runnable(name);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .find_map(|folder| runnable(&folder.join(name)))
}

fn runnable(path: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = path.metadata().ok()?;
        (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then(|| path.to_owned())
    }
    #[cfg(not(unix))]
    {
        if path.extension().is_some() && path.is_file() {
            return Some(path.to_owned());
        }
        ["exe", "cmd", "bat"]
            .iter()
            .map(|e| path.with_extension(e))
            .find(|p| p.is_file())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_search_path_keeps_only_absolute_folders() {
        let kept =
            |path: &str| absolute_entries(OsStr::new(path)).map(|p| p.into_string().unwrap());
        assert_eq!(kept("/usr/bin:/bin"), None, "nothing to change");
        assert_eq!(kept("/usr/bin:.:bin:/bin").unwrap(), "/usr/bin:/bin");
        assert_eq!(
            kept("/bin:").unwrap(),
            "/bin",
            "an empty entry is the current folder"
        );
        assert_eq!(kept("").unwrap(), DEFAULT_PATH);
        assert_eq!(kept(".").unwrap(), DEFAULT_PATH);
    }
}
