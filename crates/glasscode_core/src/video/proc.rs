//! One program of a film (the engine under Node.js, npm, ffmpeg's own check), run to its end from a
//! background task. Shaped like the brain's process (`runtime::driver`), with what differs here:
//!
//! - **Its progress has no line ends.** The engine writes `\r12% \r15% `, so its stderr is split
//!   at carriage returns as well, and each piece is given on while the program still runs.
//! - **It is stopped with everything it started.** A render has an ffmpeg under it, which a kill of
//!   Node.js alone would leave running.
//! - **Its environment is made for it** ([`environment`]): the person's own, without the keys of
//!   their shell. The one key a film may use is handed over on purpose or not at all.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::ops::job::Job;

/// The variable the engine reads the Gemini key from.
pub const GEMINI_KEY: &str = "GEMINI_API_KEY";
/// The keys that never come from the person's shell: only the key saved in Glasscode is used, and
/// a key for another service would send the narration there.
pub const KEYS: [&str; 3] = [GEMINI_KEY, "OPENROUTER_API_KEY", "SHOW_ME_HOW_GEMINI_KEY"];
/// Where the engine looks for ffmpeg first.
pub const FFMPEG: &str = "FFMPEG_PATH";

/// How often a running program is looked at (its end, the stop, the time).
const LOOK: Duration = Duration::from_millis(50);
/// How long the pipes of a program that ended are still read: one it left behind may hold them.
const LAST_WORDS: Duration = Duration::from_secs(2);
/// How much of the end of its stderr is kept.
const TAIL: usize = 2000;

/// What a program is started with. It has no `Debug`: its environment can hold the key.
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The folder it runs in: never a worktree, whose files Node.js and npm would read.
    pub cwd: PathBuf,
    /// All of its environment ([`environment`]).
    pub env: HashMap<String, String>,
    /// It is ended after this long; none for a render, which the person can cancel.
    pub limit: Option<Duration>,
}

/// How a program ended by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    /// None when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    /// The end of its stderr, a line for each piece.
    pub tail: String,
}

/// Why there is no [`Done`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unfinished {
    #[error("stopped as asked")]
    Stopped,
    #[error("{program} did not end in {seconds} seconds, so it was stopped")]
    TooLong { program: String, seconds: u64 },
    #[error("could not start {program} ({why})")]
    NotStarted { program: String, why: String },
}

/// The environment of a film's program: the login environment without [`KEYS`], the ffmpeg
/// Glasscode chose, and the narrator's key when this run may use it. Names are compared without
/// case, as Windows reads them.
pub fn environment(login: &HashMap<String, String>, ffmpeg: Option<&Path>, key: Option<&str>) -> HashMap<String, String> {
    let ours = |name: &str| KEYS.iter().chain([&FFMPEG]).any(|own| name.eq_ignore_ascii_case(own));
    let mut env: HashMap<String, String> = login.iter().filter(|(name, _)| !ours(name)).map(|(name, value)| (name.clone(), value.clone())).collect();
    if let Some(ffmpeg) = ffmpeg {
        env.insert(FFMPEG.into(), ffmpeg.to_string_lossy().into_owned());
    }
    if let Some(key) = key {
        env.insert(GEMINI_KEY.into(), key.into());
    }
    env
}

/// Run a program to its end. `on_line` gets each piece of its stderr as it comes, on this thread.
/// When `job` is asked to stop, or the time is up, the program and all it started are ended.
pub fn run(spec: &Spec, job: Option<&Job>, on_line: &mut dyn FnMut(&str)) -> Result<Done, Unfinished> {
    if job.is_some_and(Job::cancelled) {
        return Err(Unfinished::Stopped);
    }
    let started = Instant::now();
    let mut proc = Proc::start(spec)?;
    let mut stdout = Vec::new();
    let mut tail = String::new();
    let mut ended: Option<(ExitStatus, Instant)> = None;
    loop {
        let said = proc.said.recv_timeout(LOOK);
        match &said {
            Ok(Said::Out(bytes)) => stdout.extend_from_slice(bytes),
            Ok(Said::Line(line)) => {
                on_line(line);
                keep_tail(&mut tail, line);
            }
            Err(RecvTimeoutError::Timeout) => {}
            // Both pipes are closed and it still runs: the wait is on its end alone.
            Err(RecvTimeoutError::Disconnected) if ended.is_none() => std::thread::sleep(LOOK),
            Err(RecvTimeoutError::Disconnected) => {}
        }
        if let Some((status, at)) = ended {
            if matches!(said, Err(RecvTimeoutError::Disconnected)) || at.elapsed() > LAST_WORDS {
                return Ok(Done { code: status.code(), stdout: String::from_utf8_lossy(&stdout).into_owned(), tail });
            }
            continue;
        }
        if job.is_some_and(Job::cancelled) {
            proc.end();
            return Err(Unfinished::Stopped);
        }
        if let Some(limit) = spec.limit.filter(|limit| started.elapsed() > *limit) {
            proc.end();
            return Err(Unfinished::TooLong { program: name(&spec.program), seconds: limit.as_secs() });
        }
        if let Ok(Some(status)) = proc.child.try_wait() {
            ended = Some((status, Instant::now()));
        }
    }
}

/// What a program said, in the order each pipe gave it.
enum Said {
    Out(Vec<u8>),
    Line(String),
}

/// A running program and what it says. It is ended when dropped.
struct Proc {
    child: Child,
    said: mpsc::Receiver<Said>,
}

impl Proc {
    fn start(spec: &Spec) -> Result<Proc, Unfinished> {
        let not_started = |why: String| Unfinished::NotStarted { program: name(&spec.program), why };
        let mut cmd = crate::sys::command(&spec.program);
        cmd.args(&spec.args).current_dir(&spec.cwd).env_clear().envs(&spec.env);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| not_started(e.to_string()))?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let (tx, said) = mpsc::channel();
        let proc = Proc { child, said };
        let (Some(stdout), Some(stderr)) = (stdout, stderr) else { return Err(not_started("it has no output to read".into())) };
        let out = tx.clone();
        let reader = |name: &str| std::thread::Builder::new().name(name.into());
        reader("film-out").spawn(move || pieces(stdout, |bytes| out.send(Said::Out(bytes.to_vec())).is_ok())).map_err(|e| not_started(e.to_string()))?;
        reader("film-err")
            .spawn(move || {
                let mut lines = Lines::default();
                pieces(stderr, |bytes| lines.add(bytes).into_iter().all(|line| tx.send(Said::Line(line)).is_ok()));
                if let Some(line) = lines.rest() {
                    let _ = tx.send(Said::Line(line));
                }
            })
            .map_err(|e| not_started(e.to_string()))?;
        Ok(proc)
    }

    /// End it and all it started. Its number is its own until it is waited for here, so this never
    /// reaches another program.
    fn end(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        if let Err(error) = crate::sys::end_tree(self.child.id())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("films: {error}");
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.end();
    }
}

/// Read a pipe as it comes, until it closes or `take` wants no more.
fn pieces(mut pipe: impl Read, mut take: impl FnMut(&[u8]) -> bool) {
    let mut buffer = [0u8; 8192];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) if !take(&buffer[..n]) => return,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Bytes cut into lines at `\n` and at `\r`; blank ones are left out.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn add(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut whole = Vec::new();
        for &byte in bytes {
            if byte == b'\r' || byte == b'\n' {
                whole.extend(self.rest());
            } else {
                self.0.push(byte);
            }
        }
        whole
    }

    /// What came after the last line end.
    fn rest(&mut self) -> Option<String> {
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.0)).into_owned();
        (!line.trim().is_empty()).then_some(line)
    }
}

fn keep_tail(tail: &mut String, line: &str) {
    tail.push_str(line);
    tail.push('\n');
    if tail.len() > 2 * TAIL {
        let cut = (tail.len() - TAIL..tail.len()).find(|at| tail.is_char_boundary(*at)).unwrap_or(tail.len());
        tail.drain(..cut);
    }
}

/// A program as an error names it: its file, not its whole path.
fn name(program: &Path) -> String {
    program.file_name().unwrap_or(program.as_os_str()).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::video::stand_in::StandIn;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }

    /// Not a zombie: in a container nobody may read how an orphan ended.
    fn runs(pid: u32) -> bool {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
        let pid = Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
        system.process(pid).is_some_and(|process| process.status() != ProcessStatus::Zombie)
    }

    #[test]
    fn progress_without_line_ends_is_cut_into_pieces() {
        let mut lines = Lines::default();
        assert_eq!(lines.add(b"\r12% \r1"), ["12% "]);
        assert_eq!(lines.add(b"5% \r\nnot "), ["15% "]);
        assert_eq!(lines.add("caf\u{e9}".as_bytes()), Vec::<String>::new());
        assert_eq!(lines.rest().as_deref(), Some("not caf\u{e9}"));
        assert_eq!(lines.rest(), None);
    }

    #[test]
    fn only_the_end_of_a_long_stderr_is_kept() {
        let mut tail = String::new();
        for n in 0..2000 {
            keep_tail(&mut tail, &format!("line {n} \u{e9}"));
        }
        assert!(tail.len() <= 2 * TAIL && tail.ends_with("line 1999 \u{e9}\n"), "{}", tail.len());
    }

    #[test]
    fn the_environment_has_no_key_the_caller_did_not_give() {
        let login = vars(&[("PATH", "/bin"), ("GEMINI_API_KEY", "shell"), ("Openrouter_Api_Key", "shell"), ("SHOW_ME_HOW_GEMINI_KEY", "shell"), ("ffmpeg_path", "/old")]);
        assert_eq!(environment(&login, None, None), vars(&[("PATH", "/bin")]));
        assert_eq!(environment(&login, Some(Path::new("/f/ffmpeg")), Some("saved")), vars(&[("PATH", "/bin"), ("FFMPEG_PATH", "/f/ffmpeg"), ("GEMINI_API_KEY", "saved")]));
    }

    #[test]
    fn a_program_that_is_not_there_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let spec = Spec { program: dir.path().join("no-such-program"), args: Vec::new(), cwd: dir.path().into(), env: HashMap::new(), limit: None };
        let error = run(&spec, None, &mut |_| {}).unwrap_err();
        assert!(matches!(&error, Unfinished::NotStarted { program, .. } if program == "no-such-program"), "{error:?}");
    }

    #[test]
    fn a_running_program_is_stopped_with_what_it_started() {
        let stand_in = StandIn::new();
        stand_in.answers(json!([{ "args": ["video.mjs", "render"], "stderr": "\r3% \r6% \r", "sleep": 120 }]));
        let spec = stand_in.spec(&["video.mjs", "render"], None);
        let job = Job::new();
        let mut seen = Vec::new();
        let started = Instant::now();
        let ended = run(&spec, Some(&job), &mut |line| {
            seen.push(line.trim().to_string());
            if seen.len() == 2 {
                job.cancel();
            }
        });
        assert_eq!(ended, Err(Unfinished::Stopped));
        assert_eq!(seen, ["3%", "6%"], "the pieces came while it ran");
        assert!(started.elapsed() < Duration::from_secs(60), "{:?}", started.elapsed());
        for pid in stand_in.pids() {
            let deadline = Instant::now() + Duration::from_secs(20);
            while runs(pid) {
                assert!(Instant::now() < deadline, "process {pid} still runs");
                std::thread::sleep(LOOK);
            }
        }
        assert_eq!(run(&spec, Some(&job), &mut |_| {}), Err(Unfinished::Stopped), "a job that was stopped starts nothing");
        assert_eq!(stand_in.calls().len(), 1);
    }

    #[test]
    fn a_program_that_takes_too_long_is_ended() {
        let stand_in = StandIn::new();
        stand_in.answers(json!([{ "args": ["video.mjs", "lint"], "sleep": 120 }]));
        let spec = stand_in.spec(&["video.mjs", "lint"], Some(Duration::from_secs(1)));
        assert!(matches!(run(&spec, None, &mut |_| {}), Err(Unfinished::TooLong { seconds: 1, .. })));
    }
}
