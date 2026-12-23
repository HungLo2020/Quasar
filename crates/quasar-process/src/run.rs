//! Running a program to its end: output, a time limit and cancelling.
use crate::{ask_to_stop, kill_group, prepare};
use std::{
    borrow::Cow,
    fmt,
    io::{self, Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// A line longer than this is given in pieces.
const LINE_LIMIT: usize = 64 * 1024;
/// How long output may still come after the program ended. A program it left
/// running in the background can keep the pipe open for ever.
const LAST_OUTPUT: Duration = Duration::from_millis(500);

/// Where a program wrote something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    Out,
    Err,
}

type OnLine = Arc<dyn Fn(Stream, &str) + Send + Sync>;

/// A program to run to its end, with a time limit, its output as it comes,
/// and a way to cancel it. Being cancelled, or out of time, also stops
/// everything the program started.
///
/// ```no_run
/// use quasar_process::Run;
/// use std::{process::Command, time::Duration};
///
/// let mut git = Command::new("git");
/// git.args(["status", "--short"]);
/// let status = Run::new(git).time_limit(Duration::from_secs(10)).run()?;
/// if status.success() {
///     println!("{}", status.out_text());
/// }
/// # Ok::<(), std::io::Error>(())
/// ```
#[must_use = "nothing runs before `start` or `run`"]
pub struct Run {
    command: Command,
    input: Option<Vec<u8>>,
    time_limit: Option<Duration>,
    grace: Duration,
    output_limit: usize,
    on_line: Option<OnLine>,
    on_end: Option<Box<dyn FnOnce() + Send>>,
}

impl Run {
    /// The command gets [`prepare`]d; its input and output are set here.
    pub fn new(command: Command) -> Self {
        Self {
            command,
            input: None,
            time_limit: None,
            grace: Duration::from_secs(1),
            output_limit: 16 * 1024 * 1024,
            on_line: None,
            on_end: None,
        }
    }

    /// What the program reads. Without it, it has nothing to read.
    pub fn input(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.input = Some(bytes.into());
        self
    }

    /// Stops the program when it runs longer.
    pub fn time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
        self
    }

    /// How long a program that is to stop may take to end by itself: one
    /// second, unless changed here.
    pub fn grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// How many bytes are kept of each of the two outputs: 16 MiB, unless
    /// changed here. The rest is read and dropped, and still reaches
    /// [`on_line`](Self::on_line).
    pub fn output_limit(mut self, bytes: usize) -> Self {
        self.output_limit = bytes;
        self
    }

    /// Gets each line as the program writes it, on another thread. The end
    /// of a line can also be a carriage return, as progress bars write it.
    pub fn on_line(mut self, f: impl Fn(Stream, &str) + Send + Sync + 'static) -> Self {
        self.on_line = Some(Arc::new(f));
        self
    }

    /// Called on another thread once [`Running::finished`] has the result,
    /// for example to wake an event loop.
    pub fn on_end(mut self, f: impl FnOnce() + Send + 'static) -> Self {
        self.on_end = Some(Box::new(f));
        self
    }

    /// Runs the program and waits for its end.
    pub fn run(mut self) -> io::Result<Finished> {
        let finished = self.spawn()?.0.watch();
        if let Some(f) = self.on_end.take() {
            f();
        }
        Ok(finished)
    }

    /// Starts the program and returns at once.
    pub fn start(mut self) -> io::Result<Running> {
        let (watcher, events) = self.spawn()?;
        let id = watcher.child.id();
        let finished = Arc::new(OnceLock::new());
        let result = Arc::clone(&finished);
        thread::spawn(move || {
            let _ = result.set(watcher.watch());
            if let Some(f) = self.on_end.take() {
                f();
            }
        });
        Ok(Running {
            id,
            finished,
            stopper: Stopper { events },
        })
    }

    fn spawn(&mut self) -> io::Result<(Watcher, Sender<Event>)> {
        let command = prepare(&mut self.command)
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let (events, incoming) = channel();
        if let (Some(input), Some(mut stdin)) = (self.input.take(), child.stdin.take()) {
            // A program that stops reading early is not an error.
            thread::spawn(move || stdin.write_all(&input));
        }
        let outputs = [Arc::default(), Arc::default()];
        let pipes: [(Stream, Option<Box<dyn Read + Send>>); 2] = [
            (Stream::Out, child.stdout.take().map(|p| Box::new(p) as _)),
            (Stream::Err, child.stderr.take().map(|p| Box::new(p) as _)),
        ];
        for ((stream, pipe), output) in pipes.into_iter().zip(&outputs) {
            let reader = Reader {
                stream,
                output: Arc::clone(output),
                limit: self.output_limit,
                on_line: self.on_line.clone(),
            };
            let events = events.clone();
            thread::spawn(move || {
                if let Some(pipe) = pipe {
                    reader.read(pipe);
                }
                let _ = events.send(Event::OutputEnded);
            });
        }
        #[cfg(unix)]
        {
            let (id, events) = (child.id(), events.clone());
            thread::spawn(move || {
                let _ = crate::ended(id, true);
                let _ = events.send(Event::Exited);
            });
        }
        let watcher = Watcher {
            child,
            incoming,
            outputs,
            grace: self.grace,
            time_limit: self.time_limit,
        };
        Ok((watcher, events))
    }
}

/// How a program's run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// By itself, well or not.
    Exited,
    /// It was stopped after its time limit.
    TimedOut,
    /// It was stopped through [`Stopper::stop`].
    Cancelled,
}

/// What a program left behind.
#[derive(Clone, Debug)]
pub struct Finished {
    pub ended: Ended,
    /// What the system says about its end, if it says anything.
    pub status: Option<ExitStatus>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    /// Whether output is missing: it was dropped at [`Run::output_limit`], or
    /// [`Run::on_line`] still held up the rest long after the end.
    pub cut: bool,
}

impl Finished {
    /// Whether the program ended by itself and without an error.
    pub fn success(&self) -> bool {
        self.ended == Ended::Exited && self.status.is_some_and(|s| s.success())
    }

    /// The output as text, with a mark in place of bytes that are none.
    pub fn out_text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.out)
    }

    /// The messages as text.
    pub fn err_text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.err)
    }
}

/// In words: "took too long and was stopped", "ended with exit status: 1".
impl fmt::Display for Finished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.ended, self.status) {
            (Ended::TimedOut, _) => f.write_str("took too long and was stopped"),
            (Ended::Cancelled, _) => f.write_str("was cancelled"),
            (Ended::Exited, Some(status)) => write!(f, "ended with {status}"),
            (Ended::Exited, None) => f.write_str("ended"),
        }
    }
}

/// A program that runs. Dropping it stops the program at once, with
/// everything it started.
pub struct Running {
    id: u32,
    finished: Arc<OnceLock<Finished>>,
    stopper: Stopper,
}

impl Running {
    /// The system's number for the program.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Stops this program from anywhere, also while another thread waits.
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    /// The result, once the program has ended.
    pub fn finished(&self) -> Option<&Finished> {
        self.finished.get()
    }

    /// Waits for the end.
    pub fn wait(&self) -> &Finished {
        self.finished.wait()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stopper.events.send(Event::StopNow);
        self.wait();
    }
}

/// Stops a [`Running`] program.
#[derive(Clone)]
pub struct Stopper {
    events: Sender<Event>,
}

impl Stopper {
    /// Asks the program to end, and ends it when it does not. This returns
    /// at once; the result follows as [`Ended::Cancelled`]. Nothing happens
    /// when the program has ended.
    pub fn stop(&self) {
        let _ = self.events.send(Event::Stop);
    }
}

enum Event {
    #[cfg(unix)]
    Exited,
    OutputEnded,
    Stop,
    StopNow,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What was read of one output, and whether some was dropped.
#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    cut: bool,
    /// Whether [`Run::on_line`] has a line now, and how long it took for all
    /// lines before. Nothing is read meanwhile.
    giving: bool,
    given: Duration,
}

struct Watcher {
    child: Child,
    incoming: Receiver<Event>,
    outputs: [Arc<Mutex<Output>>; 2],
    grace: Duration,
    time_limit: Option<Duration>,
}

impl Watcher {
    fn given(&self) -> Duration {
        self.outputs.iter().map(|output| lock(output).given).sum()
    }

    /// Waits for the end, or brings it about.
    fn watch(mut self) -> Finished {
        let after = |time: Duration| Instant::now().checked_add(time);
        // Without `waitid`, the program is looked at now and then.
        let mut look = cfg!(not(unix));
        let mut until = self.time_limit.and_then(after);
        let mut ended = Ended::Exited;
        let mut killed = false;
        let (mut exited, mut open) = (false, 2);
        // Set at the end of the program.
        let mut given = None;
        while !exited || open > 0 {
            let wait = until.map(|t| t.saturating_duration_since(Instant::now()));
            let wait = if look && !exited {
                let pause = Duration::from_millis(20);
                Some(wait.map_or(pause, |w| w.min(pause)))
            } else {
                wait
            };
            let event = match wait {
                Some(wait) => self.incoming.recv_timeout(wait),
                None => self
                    .incoming
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            let late = until.is_some_and(|t| Instant::now() >= t);
            let mut kill = false;
            match event {
                #[cfg(unix)]
                Ok(Event::Exited) => exited = true,
                Ok(Event::OutputEnded) => open -= 1,
                Ok(Event::Stop) if ended == Ended::Exited && !exited => {
                    ended = Ended::Cancelled;
                    ask_to_stop(self.child.id());
                    until = after(self.grace);
                    // There is no asking on Windows.
                    kill = cfg!(not(unix));
                }
                Ok(Event::Stop) => {}
                Ok(Event::StopNow) => {
                    if ended == Ended::Exited {
                        ended = Ended::Cancelled;
                    }
                    kill = true;
                }
                Err(RecvTimeoutError::Timeout) if exited && late => {
                    // Time that went into giving lines was none to read in.
                    let now = self.given();
                    let more = now - given.replace(now).unwrap_or(now);
                    if ended != Ended::Exited || more.is_zero() {
                        break;
                    }
                    until = after(more);
                }
                Err(RecvTimeoutError::Timeout) if late && ended == Ended::Exited => {
                    ended = Ended::TimedOut;
                    ask_to_stop(self.child.id());
                    until = after(self.grace);
                    kill = cfg!(not(unix));
                }
                Err(RecvTimeoutError::Timeout) if late => kill = true,
                Err(RecvTimeoutError::Timeout) => {
                    if look && matches!(self.child.try_wait(), Ok(Some(_))) {
                        (exited, look) = (true, false);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
            // The program is still unwaited for, so its number is its own.
            // What it started may have outlived it.
            if !killed && (kill || (exited && ended != Ended::Exited)) {
                killed = true;
                kill_group(self.child.id());
                let _ = self.child.kill();
                until = None;
            }
            if exited && given.is_none() {
                given = Some(self.given());
            }
            if exited && until.is_none_or(|t| t > Instant::now() + LAST_OUTPUT) {
                until = after(LAST_OUTPUT);
            }
        }
        let status = self.child.wait().ok();
        let [out, err] = self
            .outputs
            .map(|output| std::mem::take(&mut *lock(&output)));
        Finished {
            ended,
            status,
            cut: [&out, &err]
                .iter()
                .any(|output| output.cut || output.giving),
            out: out.bytes,
            err: err.bytes,
        }
    }
}

struct Reader {
    stream: Stream,
    output: Arc<Mutex<Output>>,
    limit: usize,
    on_line: Option<OnLine>,
}

impl Reader {
    fn read(self, mut pipe: impl Read) {
        let mut buffer = vec![0; 16 * 1024];
        let mut lines = Lines::default();
        loop {
            let read = match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => &buffer[..n],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            {
                let mut output = lock(&self.output);
                let room = self.limit.saturating_sub(output.bytes.len());
                output
                    .bytes
                    .extend_from_slice(&read[..read.len().min(room)]);
                output.cut |= read.len() > room;
            }
            if let Some(f) = &self.on_line {
                lines.add(read, |line| self.give(f, line));
            }
        }
        if let Some(f) = &self.on_line {
            lines.end(|line| self.give(f, line));
        }
    }

    fn give(&self, f: &OnLine, line: &str) {
        lock(&self.output).giving = true;
        let start = Instant::now();
        f(self.stream, line);
        let mut output = lock(&self.output);
        output.giving = false;
        output.given += start.elapsed();
    }
}

/// Cuts output into lines.
#[derive(Default)]
struct Lines {
    line: Vec<u8>,
    after_return: bool,
}

impl Lines {
    fn add(&mut self, bytes: &[u8], mut give: impl FnMut(&str)) {
        for &byte in bytes {
            let second_half = std::mem::take(&mut self.after_return) && byte == b'\n';
            match byte {
                _ if second_half => {}
                b'\n' | b'\r' => {
                    self.after_return = byte == b'\r';
                    self.give(&mut give);
                }
                _ => {
                    // Between two characters, where that can be told.
                    if self.line.len() >= LINE_LIMIT
                        && (byte & 0xc0 != 0x80 || self.line.len() >= LINE_LIMIT + 3)
                    {
                        self.give(&mut give);
                    }
                    self.line.push(byte);
                }
            }
        }
    }

    fn end(&mut self, mut give: impl FnMut(&str)) {
        if !self.line.is_empty() {
            self.give(&mut give);
        }
    }

    fn give(&mut self, give: &mut impl FnMut(&str)) {
        give(&String::from_utf8_lossy(&self.line));
        self.line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_in_three_ways_and_long_ones_are_cut() {
        let mut lines = Lines::default();
        let mut got = Vec::new();
        for part in ["one\r", "\ntwo\n", "\n10%\r20", "%\rlast"] {
            lines.add(part.as_bytes(), |l| got.push(l.to_owned()));
        }
        lines.end(|l| got.push(l.to_owned()));
        assert_eq!(got, ["one", "two", "", "10%", "20%", "last"]);

        let long = format!("{}é!", "x".repeat(LINE_LIMIT - 1));
        got.clear();
        lines.add(long.as_bytes(), |l| got.push(l.to_owned()));
        lines.end(|l| got.push(l.to_owned()));
        assert_eq!(got.concat(), long);
        assert_eq!(got.len(), 2);
    }
}
