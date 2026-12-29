//! Films: a narrated cartoon of a session, a pull request or a topic, made by the show-me-how
//! engine (docs/show-me-how-design.md). This file is the contract with the engine (section 5):
//! one call per command, and what each answers. [`engine`] gets it onto this computer, [`proc`]
//! runs it. [`storyboard`] says which file a command may name, [`work`] is the folder the engine
//! gets it in, [`make`] draws and films it, [`films`] keeps the films, [`guide`] is what the agent
//! that writes one follows, and [`digest`] is what that agent is told about a session. [`voice`]
//! says who reads a film, and keeps the key of the narrator that needs one. [`start`] gets a film
//! session its worktree, its brief and its first prompt. [`tab`] is what the app's tab says of one,
//! and [`shelf`] what its Films page, its strips and its pull requests do. [`first_look`] waits for the
//! person before a film is recorded, and [`catch_up`] knows what they have not seen of a session.
//!
//! The engine is a Node.js program that prints one JSON line per command. Nothing outside this
//! module knows its flags or its fields, so that it can be replaced.
//!
//! Every call starts a process and waits for it: make them from a background task.

pub mod answers;
pub mod catch_up;
pub mod digest;
pub mod engine;
pub mod films;
pub mod first_look;
pub mod guide;
pub mod make;
pub mod proc;
pub mod shelf;
pub mod start;
pub mod storyboard;
pub mod tab;
pub mod voice;
pub mod work;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ops::job::Job;
use proc::{Done, Spec, Unfinished};

/// How long a call that draws nothing may take.
const QUICK: Duration = Duration::from_secs(2 * 60);
/// How long a contact sheet may take: it plays the whole film once.
const SHEET: Duration = Duration::from_secs(10 * 60);
/// A slug comes from the first words of a topic; Windows refuses a very long command line.
const TOPIC: usize = 500;

/// Who reads the script. The key is part of the choice, so that no other voice can have one.
#[derive(Clone, PartialEq, Eq)]
pub enum Tts {
    Gemini { key: String },
    /// This computer's own voice.
    System,
    /// Text on screen, and music.
    Silent,
}

impl Tts {
    /// The engine's `--tts`.
    pub fn name(&self) -> &'static str {
        match self {
            Tts::Gemini { .. } => "gemini-api",
            Tts::System => "system",
            Tts::Silent => "silent",
        }
    }

    /// Without the white space around it, as the engine sends it.
    fn key(&self) -> Option<&str> {
        match self {
            Tts::Gemini { key } => Some(key.trim()).filter(|key| !key.is_empty()),
            _ => None,
        }
    }
}

/// Without the key: a voice is written to logs and to failed tests.
impl std::fmt::Debug for Tts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

// ----- what the engine answers -----------------------------------------------------------------

/// `check`. Not ok when no ffmpeg can write a film.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub ok: bool,
    /// What it says of ffmpeg.
    pub ffmpeg: String,
    /// The narrator, in words.
    pub voice: String,
    pub backend: String,
    #[serde(default)]
    pub needs_key: bool,
    /// The tone of the repo's `show-me-how.md`, when it names one.
    #[serde(default)]
    pub tone: Option<String>,
}

/// `lint`. Not ok when the storyboard has errors.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Lint {
    pub ok: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `preview`: the contact sheet.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Preview {
    pub out: PathBuf,
    /// How long the film will be, with a guess for the lines that are not recorded.
    pub seconds: f64,
    /// The moment of each picture.
    #[serde(default)]
    pub times: Vec<f64>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `render`: the film.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Render {
    pub out: PathBuf,
    /// The subtitles, a file beside the film, when they are not in the picture.
    #[serde(default)]
    pub srt: Option<PathBuf>,
    pub seconds: f64,
    pub bytes: u64,
    pub backend: String,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub tone: Option<String>,
    #[serde(default)]
    pub estimated_usd: f64,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A line of the script the narrator could not record.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Unrecorded {
    #[serde(default)]
    pub text: String,
    #[serde(default, rename = "stderr")]
    pub why: String,
}

/// Why a call has no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// Its job was asked to stop.
    #[error("stopped as asked")]
    Stopped,
    /// `preview` and `render` of a storyboard that `lint` refuses.
    #[error("the storyboard has errors: {}", errors.join("; "))]
    Storyboard { errors: Vec<String>, warnings: Vec<String> },
    /// No film was written; another voice may still make it.
    #[error("the narrator could not record: {why}")]
    Narrator { why: String, failed: Vec<Unrecorded> },
    /// The engine said no, in its own words.
    #[error("{0}")]
    Refused(String),
    /// It did not run to an answer.
    #[error("{0}")]
    NoAnswer(String),
}

impl From<Unfinished> for Failure {
    fn from(why: Unfinished) -> Failure {
        match why {
            Unfinished::Stopped => Failure::Stopped,
            other => Failure::NoAnswer(other.to_string()),
        }
    }
}

/// The one JSON line of a command.
fn line(done: &Done) -> Result<Value, Failure> {
    let object = |line: &str| serde_json::from_str::<Value>(line.trim()).ok().filter(Value::is_object);
    done.stdout.lines().rev().find_map(object).ok_or_else(|| no_answer(done))
}

/// It ended without an answer: what it said instead, without its progress.
fn no_answer(done: &Done) -> Failure {
    let said: Vec<&str> = done.tail.lines().map(str::trim).filter(|line| !line.is_empty() && percent(line).is_none()).collect();
    let end = done.code.map_or("was ended".to_string(), |code| format!("ended with code {code}"));
    Failure::NoAnswer(if said.is_empty() { format!("the engine {end} and gave no answer") } else { format!("the engine {end}: {}", said.join("\n")) })
}

/// The answer of a command that has one only when it went well (`preview`, `render`, `work`).
fn success<T: DeserializeOwned>(done: &Done) -> Result<T, Failure> {
    let line = line(done)?;
    if line["ok"] == true { read(line) } else { Err(refusal(&line)) }
}

/// The answer of a command whose "not ok" is an answer too (`check`, `lint`); a failure is the
/// line with `stderr`.
fn verdict<T: DeserializeOwned>(done: &Done) -> Result<T, Failure> {
    let line = line(done)?;
    if line["ok"] == true || line["stderr"].is_null() { read(line) } else { Err(refusal(&line)) }
}

fn read<T: DeserializeOwned>(line: Value) -> Result<T, Failure> {
    serde_json::from_value(line).map_err(|error| Failure::NoAnswer(format!("the engine's answer was not understood: {error}")))
}

fn refusal(line: &Value) -> Failure {
    let list = |name: &str| line[name].as_array().into_iter().flatten().filter_map(|text| text.as_str().map(str::to_string)).collect::<Vec<_>>();
    let why = line["stderr"].as_str().unwrap_or("the engine refused and did not say why").to_string();
    if let Ok(failed) = serde_json::from_value::<Vec<Unrecorded>>(line["failed"].clone())
        && !failed.is_empty()
    {
        return Failure::Narrator { why, failed };
    }
    let errors = list("errors");
    if errors.is_empty() { Failure::Refused(why) } else { Failure::Storyboard { errors, warnings: list("warnings") } }
}

/// Whether a warning says that a script is too long, though it fits a film of `length` seconds. The
/// engine says it of every script over 180 words ("length: 270 spoken words make about 180 seconds; a
/// cartoon that long loses people. Aim for 90-100 words"), whatever its storyboard aims for, and an
/// agent that listens cuts the explanation. Its seconds are a guess at one and a half words for each,
/// and a film that explains says two or more, so it is a quarter shorter than that. `preview` compares
/// with the storyboard's own length: a quarter over it is still right there, and here.
fn says_too_long(warning: &str, length: f64) -> bool {
    let after = warning.strip_prefix("length: ").and_then(|rest| rest.split_once(" spoken words make about "));
    after.and_then(|(_, rest)| rest.split(' ').next()?.parse::<f64>().ok()).is_some_and(|seconds| seconds * 0.75 <= length * 1.25)
}

/// How far a render is, from a piece of its stderr (`12% `).
fn percent(piece: &str) -> Option<u8> {
    piece.trim().strip_suffix('%')?.parse().ok().filter(|percent| *percent <= 100)
}

// ----- the engine, ready to be asked -----------------------------------------------------------

/// What is missing before a film can be made, in the order it is set up.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Needs {
    /// The person installs it; the version is the one that is too old.
    #[error("films need Node.js {} or newer", engine::OLDEST_NODE)]
    Node { have: Option<engine::Version> },
    /// `engine::fetch` gets it.
    #[error("the film engine is not on this computer yet")]
    Engine,
    /// `engine::fetch_ffmpeg` gets it.
    #[error("films need an ffmpeg that writes H.264")]
    Ffmpeg,
}

/// The engine with all it needs. It has no `Debug`: the environment is the person's.
pub struct Engine {
    node: PathBuf,
    /// Its folder, with the reference files the guide quotes.
    pub dir: PathBuf,
    /// None for one that is only asked for words and pictures.
    ffmpeg: Option<PathBuf>,
    env: HashMap<String, String>,
}

/// The files and the voice of a `preview` or a `render`.
#[derive(Clone, Copy, Debug)]
pub struct Take<'a> {
    pub storyboard: &'a Path,
    /// Where recordings and half-made files go.
    pub scratch: &'a Path,
    pub out: &'a Path,
    /// The folder whose `show-me-how.md` (mascot, font, colours) is used.
    pub cwd: &'a Path,
    pub tts: &'a Tts,
}

impl Engine {
    /// The engine under the Glasscode folder `root`, or the first thing that is missing. `env` is
    /// the login environment.
    pub fn open(root: &Path, env: &HashMap<String, String>) -> Result<Engine, Needs> {
        let engine = Engine::open_to_look(root, env)?;
        let engine::Ffmpeg::Ready(ffmpeg) = engine::ffmpeg(root, env) else { return Err(Needs::Ffmpeg) };
        Ok(Engine { ffmpeg: Some(ffmpeg), ..engine })
    }

    /// The engine for everything but a film: `lint`, `preview` and the guide need no ffmpeg.
    pub fn open_to_look(root: &Path, env: &HashMap<String, String>) -> Result<Engine, Needs> {
        let node = match engine::node(env) {
            engine::Node::Ready { path, .. } => path,
            engine::Node::TooOld(version) => return Err(Needs::Node { have: Some(version) }),
            engine::Node::Missing => return Err(Needs::Node { have: None }),
        };
        let engine::State::Ready(dir) = engine::state(root) else { return Err(Needs::Engine) };
        Ok(Engine { node, dir, ffmpeg: None, env: env.clone() })
    }

    /// Whether a film can be made with this voice, for the repo at `cwd`.
    pub fn check(&self, cwd: &Path, tts: &Tts) -> Result<Check, Failure> {
        verdict(&self.quick("video.mjs", vec!["check".into(), "--cwd".into(), cwd.into(), "--tts".into(), tts.name().into()], tts.key())?)
    }

    /// Every act, prop, mood and sound a storyboard can use, as text.
    pub fn catalog(&self) -> Result<String, Failure> {
        self.text("video.mjs", vec!["catalog".into()])
    }

    /// Look for errors, as a film for the repo at `cwd` would find them: its `show-me-how.md` may
    /// name a font, which settles the letters that can be drawn. It records nothing, so it gets no
    /// key.
    pub fn lint(&self, storyboard: &Path, cwd: &Path, tts: &Tts) -> Result<Lint, Failure> {
        verdict(&self.quick("video.mjs", vec!["lint".into(), "--storyboard".into(), storyboard.into(), "--cwd".into(), cwd.into(), "--tts".into(), tts.name().into()], None)?)
    }

    /// Draw the contact sheet, or the pictures at the seconds `at` when there are some.
    pub fn preview(&self, take: &Take, at: &[f64], job: Option<&Job>) -> Result<Preview, Failure> {
        let mut args = take_args("preview", take);
        if !at.is_empty() {
            args.extend(["--at".into(), at.iter().map(f64::to_string).collect::<Vec<_>>().join(",").into()]);
        }
        success(&self.run("video.mjs", args, take.tts.key(), Some(SHEET), job, &mut |_| {})?)
    }

    /// Record and render the film. `on_percent` gets how far the drawing is; the recording before it
    /// says nothing. Stopping leaves half-made files in the scratch folder.
    pub fn render(&self, take: &Take, draft: bool, job: Option<&Job>, on_percent: &mut dyn FnMut(u8)) -> Result<Render, Failure> {
        let mut args = take_args("render", take);
        if draft {
            args.push("--draft".into());
        }
        let mut on_line = |piece: &str| {
            if let Some(percent) = percent(piece) {
                on_percent(percent);
            }
        };
        success(&self.run("video.mjs", args, take.tts.key(), None, job, &mut on_line)?)
    }

    /// A folder name for a topic.
    pub fn slug(&self, topic: &str) -> Result<String, Failure> {
        let topic: String = topic.chars().take(TOPIC).collect();
        Ok(self.text("slug.mjs", vec![topic.into()])?.trim().to_string())
    }

    /// Make a work folder, `<repo>/.show-me-how/<name>`, hidden from git; its path.
    pub fn work_start(&self, dir: &Path, repo: &Path) -> Result<PathBuf, Failure> {
        #[derive(Deserialize)]
        struct Started {
            dir: PathBuf,
        }
        let args = vec!["start".into(), "--dir".into(), dir.into(), "--cwd".into(), repo.into()];
        success::<Started>(&self.quick("work.mjs", args, None)?).map(|started| started.dir)
    }

    /// Remove a work folder of a repo. The engine does it only when the film `made` is there and
    /// lies outside it. The app's own folder for it goes with it: ask [`make::clean`].
    pub fn work_clean(&self, dir: &Path, made: &Path, repo: &Path) -> Result<(), Failure> {
        let args = vec!["clean".into(), "--dir".into(), dir.into(), "--made".into(), made.into(), "--cwd".into(), repo.into()];
        success::<Value>(&self.quick("work.mjs", args, None)?).map(drop)
    }

    /// A command that prints text, not JSON.
    fn text(&self, script: &str, args: Vec<OsString>) -> Result<String, Failure> {
        let done = self.quick(script, args, None)?;
        if done.code == Some(0) && !done.stdout.trim().is_empty() { Ok(done.stdout) } else { Err(no_answer(&done)) }
    }

    fn quick(&self, script: &str, args: Vec<OsString>, key: Option<&str>) -> Result<Done, Failure> {
        self.run(script, args, key, Some(QUICK), None, &mut |_| {})
    }

    /// Run one script in the engine's own folder: a script that is told no `--cwd` reads the
    /// `show-me-how.md` of the folder it runs in, and a stranger's could be in a worktree.
    fn run(&self, script: &str, args: Vec<OsString>, key: Option<&str>, limit: Option<Duration>, job: Option<&Job>, on_line: &mut dyn FnMut(&str)) -> Result<Done, Failure> {
        let mut all = vec![self.dir.join("scripts").join(script).into_os_string()];
        all.extend(args);
        let spec = Spec { program: self.node.clone(), args: all, cwd: self.dir.clone(), env: proc::environment(&self.env, self.ffmpeg.as_deref(), key), limit };
        Ok(proc::run(&spec, job, on_line)?)
    }
}

fn take_args(command: &str, take: &Take) -> Vec<OsString> {
    let paths = [("--storyboard", take.storyboard), ("--scratch", take.scratch), ("--out", take.out), ("--cwd", take.cwd)];
    let mut args: Vec<OsString> = vec![command.into()];
    args.extend(paths.into_iter().flat_map(|(flag, path)| [flag.into(), path.into()]));
    args.extend(["--tts".into(), take.tts.name().into()]);
    args
}

/// The stand-in for Node.js, npm and the engine (`script/test-agents/show-me-how`), as a `node`
/// on a PATH of a test's own.
#[cfg(test)]
pub(crate) mod stand_in {
    use super::*;

    pub(crate) struct StandIn {
        dir: tempfile::TempDir,
        /// The login environment of the test: the stand-in's folder first on the PATH, then the
        /// system's. Its ffmpeg cannot write H.264, whatever this computer has.
        pub env: HashMap<String, String>,
        python: PathBuf,
    }

    impl StandIn {
        pub fn new() -> StandIn {
            let dir = tempfile::tempdir().unwrap();
            let script = crate::testkit::agents::scripts_dir().join("show-me-how");
            let mut env = crate::env::login_shell_env();
            let python = ["python3", "python"].into_iter().filter_map(|name| crate::agents::resolve_program(name, &env)).find(|program| {
                // Windows has a `python3` that only opens the Store.
                std::process::Command::new(program).arg("--version").output().is_ok_and(|out| out.status.success())
            });
            let python = python.expect("Python on the PATH, which the stand-ins of script/test-agents need");
            let mut stand_in = StandIn { dir, env: HashMap::new(), python: python.clone() };
            stand_in.program("node", &if cfg!(windows) { format!("\"{}\" \"{}\" %*", python.display(), script.display()) } else { format!("exec '{}' '{}' \"$@\"", python.display(), script.display()) });
            let npm = stand_in.dir().join("node_modules").join("npm").join("bin");
            std::fs::create_dir_all(&npm).unwrap();
            std::fs::write(npm.join("npm-cli.js"), "").unwrap();
            stand_in.program("ffmpeg", "echo V....D libvpx");
            let system = if cfg!(windows) { format!("{0}\\System32;{0}", std::env::var("SystemRoot").unwrap()) } else { "/usr/bin:/bin".to_string() };
            let path = std::env::join_paths(std::iter::once(stand_in.dir().to_path_buf()).chain(std::env::split_paths(&system))).unwrap();
            env.insert("PATH".into(), path.to_string_lossy().into_owned());
            env.insert("GLASSCODE_TEST_ENGINE".into(), stand_in.dir().join("answers.json").to_string_lossy().into_owned());
            env.insert("GLASSCODE_TEST_ENGINE_LOG".into(), stand_in.dir().join("calls.jsonl").to_string_lossy().into_owned());
            env.insert(proc::GEMINI_KEY.into(), "from-the-shell".into());
            if cfg!(windows) {
                env.insert("PROMPT".into(), "V....D libx264".into());
            }
            stand_in.env = env;
            stand_in
        }

        pub fn dir(&self) -> &Path {
            self.dir.path()
        }

        /// A program of one shell line, on the PATH.
        pub fn program(&self, name: &str, line: &str) -> PathBuf {
            let path = self.dir().join(if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() });
            std::fs::write(&path, if cfg!(windows) { format!("@{line}\r\n") } else { format!("#!/bin/sh\n{line}\n") }).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        }

        /// An ffmpeg in `folder` that says it writes H.264, as a program Node.js can start. On
        /// Windows that is an `.exe`: a copy of cmd.exe, which with no input shows its prompt and
        /// ends well, whatever its arguments; `PROMPT` in `env` is what it says.
        pub fn ffmpeg(&self, folder: &Path) -> PathBuf {
            std::fs::create_dir_all(folder).unwrap();
            if cfg!(windows) {
                let program = folder.join("ffmpeg.exe");
                std::fs::copy(Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("cmd.exe"), &program).unwrap();
                return program;
            }
            std::fs::rename(self.program("ffmpeg-h264", "echo V....D libx264"), folder.join("ffmpeg")).unwrap();
            folder.join("ffmpeg")
        }

        /// Pack a file as a release has it.
        pub fn gzip(&self, file: &Path, to: &Path) {
            let script = "import gzip, sys; open(sys.argv[2], 'wb').write(gzip.compress(open(sys.argv[1], 'rb').read(), 1))";
            assert!(crate::sys::command(&self.python).args(["-c", script]).arg(file).arg(to).status().unwrap().success());
        }

        /// What it answers from now on, before its own answers (the script says how).
        pub fn answers(&self, calls: Value) {
            std::fs::write(self.dir().join("answers.json"), calls.to_string()).unwrap();
        }

        pub fn calls(&self) -> Vec<Value> {
            let log = std::fs::read_to_string(self.dir().join("calls.jsonl")).unwrap_or_default();
            log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }

        /// The processes it was, and started.
        pub fn pids(&self) -> Vec<u32> {
            let pids: Vec<u32> = self.calls().iter().flat_map(|call| call["pids"].as_array().unwrap().iter().map(|pid| pid.as_u64().unwrap() as u32).collect::<Vec<_>>()).collect();
            assert!(!pids.is_empty());
            pids
        }

        /// It, started with these arguments.
        pub fn spec(&self, args: &[&str], limit: Option<Duration>) -> Spec {
            Spec { program: crate::agents::resolve_program("node", &self.env).unwrap(), args: args.iter().map(OsString::from).collect(), cwd: self.dir().into(), env: proc::environment(&self.env, None, None), limit }
        }

        /// Make the Glasscode folder `root` one where everything a film needs is there already.
        pub fn set_up(&self, root: &Path) {
            self.stamp(root);
            self.ffmpeg(self.dir());
        }

        /// The engine alone, as the pinned one that was fetched.
        pub fn stamp(&self, root: &Path) {
            let folder = root.join("show-me-how").join("engine");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("glasscode-engine.txt"), format!("{} {}\n", engine::PIN.tag, engine::PIN.sha256)).unwrap();
        }

        /// An engine that it plays.
        pub fn engine(&self) -> Engine {
            Engine { node: crate::agents::resolve_program("node", &self.env).unwrap(), dir: self.dir().into(), ffmpeg: Some(self.dir().join("the-ffmpeg")), env: self.env.clone() }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::stand_in::StandIn;
    use super::*;

    fn done(code: i32, stdout: &str, tail: &str) -> Done {
        Done { code: Some(code), stdout: stdout.into(), tail: tail.into() }
    }

    // The lines below are what v0.8.0 printed, with shorter paths.

    #[test]
    fn a_check_is_read_with_and_without_ffmpeg() {
        let ready = r#"{"ok":true,"ffmpeg":"ffmpeg ready","voice":"system (Windows voice, free).","backend":"system","needsKey":false,"tone":null,"mascot":"Flow","rig":null}"#;
        let check: Check = verdict(&done(0, ready, "")).unwrap();
        assert_eq!((check.ok, check.backend.as_str(), check.needs_key, check.tone), (true, "system", false, None));
        let none = r#"{"ok":false,"ffmpeg":"ffmpeg not found.","install":"npm install --prefix \"C:\\Users\\sam\\.show-me-how\" ffmpeg-static","voice":"silent (pinned)","backend":"silent","needsKey":false,"tone":null,"mascot":"Flow","rig":null}"#;
        let check: Check = verdict(&done(0, none, "")).unwrap();
        assert_eq!((check.ok, check.ffmpeg.as_str()), (false, "ffmpeg not found."));
        let no_key = r#"{"ok":false,"stderr":"TTS backend \"gemini-api\" is pinned but GEMINI_API_KEY is not set."}"#;
        assert_eq!(verdict::<Check>(&done(0, no_key, "")), Err(Failure::Refused("TTS backend \"gemini-api\" is pinned but GEMINI_API_KEY is not set.".into())));
    }

    #[test]
    fn a_script_is_too_long_only_for_the_length_its_storyboard_has() {
        // Word for word as the engine says it (`storyboard.mjs`, `lintStoryboard`).
        let says = |words: u32| format!("length: {words} spoken words make about {} seconds; a cartoon that long loses people. Aim for 90-100 words", (f64::from(words) / 15.).round() * 10.);
        assert!(says_too_long(&says(360), 180.) && says_too_long(&says(600), 300.) && says_too_long(&says(200), 120.));
        assert!(!says_too_long(&says(270), 60.) && !says_too_long(&says(800), 300.));
        // A film that was made: 504 words, and 221 seconds for them. A length of 240 is right for it.
        assert!(says_too_long(&says(504), 240.));
        for other in ["scenes[0]: 40 words in one line; split it", "length: is the length you are aiming for in seconds, 10..300"] {
            assert!(!says_too_long(other, 300.), "{other}");
        }
    }

    #[test]
    fn a_storyboard_with_errors_is_an_answer_of_lint_and_a_failure_of_a_render() {
        let clean: Lint = verdict(&done(0, "{\"ok\":true,\"errors\":[],\"warnings\":[]}\n", "")).unwrap();
        assert!(clean.ok && clean.errors.is_empty());
        let bad = r#"{"ok":false,"errors":["scenes[0]: needs beats"],"warnings":["scenes[0]: a scene has no \"nope\", so it does nothing."]}"#;
        let (errors, warnings) = (vec!["scenes[0]: needs beats".to_string()], vec!["scenes[0]: a scene has no \"nope\", so it does nothing.".to_string()]);
        assert_eq!(verdict(&done(0, bad, "")), Ok(Lint { ok: false, errors: errors.clone(), warnings: warnings.clone() }));
        let failure = success::<Render>(&done(0, bad, "")).unwrap_err();
        assert_eq!(failure.to_string(), "the storyboard has errors: scenes[0]: needs beats");
        assert_eq!(failure, Failure::Storyboard { errors, warnings });
        let gone = r#"{"ok":false,"stderr":"none.json is not valid JSON: ENOENT: no such file or directory, open 'none.json'"}"#;
        assert!(matches!(verdict::<Lint>(&done(0, gone, "")), Err(Failure::Refused(why)) if why.contains("ENOENT")));
    }

    #[test]
    fn a_preview_and_a_render_are_read() {
        let sheet = r#"{"ok":true,"out":"/w/sheet.png","seconds":65,"times":[3.2,7],"notes":["a note"],"warnings":[]}"#;
        assert_eq!(success(&done(0, sheet, "")), Ok(Preview { out: "/w/sheet.png".into(), seconds: 65.0, times: vec![3.2, 7.0], notes: vec!["a note".into()], warnings: vec![] }));
        let film = r#"{"ok":true,"backend":"silent","voice":"none (text and music)","tone":"sarcastic","estimatedUsd":0,"out":"/w/film.mp4","srt":null,"seconds":65.04,"frames":1952,"bytes":4185118,"sounds":102,"peakDb":-1.5000000201403676,"rmsDb":-19.217602944701774,"notes":[],"tookSeconds":14,"warnings":[]}"#;
        let film: Render = success(&done(0, film, "3% \n98% \n")).unwrap();
        assert_eq!((film.out, film.seconds, film.bytes, film.srt, film.tone.as_deref()), (PathBuf::from("/w/film.mp4"), 65.04, 4_185_118, None, Some("sarcastic")));
        assert!(matches!(success::<Render>(&done(0, r#"{"ok":true}"#, "")), Err(Failure::NoAnswer(why)) if why.contains("out")));
    }

    #[test]
    fn a_narrator_that_cannot_record_is_told_from_other_failures() {
        let failed = r#"{"ok":false,"backend":"gemini-api","stderr":"2 of 14 lines could not be recorded: 429 quota","failed":[{"key":"0.1.0","text":"Hello.","stderr":"429 quota"},{"key":"0.2.0","text":"Bye.","stderr":"429 quota"}]}"#;
        let failure = success::<Render>(&done(0, failed, "")).unwrap_err();
        assert_eq!(failure.to_string(), "the narrator could not record: 2 of 14 lines could not be recorded: 429 quota");
        assert!(matches!(failure, Failure::Narrator { failed, .. } if failed.len() == 2 && failed[0] == Unrecorded { text: "Hello.".into(), why: "429 quota".into() }));
    }

    #[test]
    fn an_end_without_an_answer_says_how_and_what() {
        let usage = "usage: video.mjs check | catalog | mascot | lint | voice | preview | render  (see the top of scripts/video.mjs)";
        assert_eq!(line(&done(2, "", &format!("{usage}\n"))), Err(Failure::NoAnswer(format!("the engine ended with code 2: {usage}"))));
        assert_eq!(line(&done(1, "not JSON\n[1]\n", "3% \n6% \n")), Err(Failure::NoAnswer("the engine ended with code 1 and gave no answer".into())));
        assert_eq!(line(&done(0, "a word first\n{\"ok\":true}\n\n", "")), Ok(json!({ "ok": true })));
    }

    #[test]
    fn progress_is_a_whole_percentage() {
        assert_eq!(["12% ", "100%", " 0% "].map(percent), [Some(12), Some(100), Some(0)]);
        assert_eq!(["", "%", "101%", "-3%", "12", "at 12%"].map(percent), [None; 6]);
    }

    #[test]
    fn each_command_reaches_the_engine_with_its_flags() {
        let stand_in = StandIn::new();
        let engine = stand_in.engine();
        let dir = stand_in.dir();
        let (storyboard, scratch, out, cwd) = (dir.join("a b.json"), dir.join("scratch"), dir.join("film.mp4"), dir.join("repo"));
        std::fs::create_dir_all(&cwd).unwrap();
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let take = Take { storyboard: &storyboard, scratch: &scratch, out: &out, cwd: &cwd, tts: &Tts::Silent };

        assert!(engine.check(&cwd, &Tts::System).unwrap().ok);
        assert!(engine.catalog().unwrap().starts_with("## Characters"));
        assert!(engine.lint(&storyboard, &cwd, &Tts::System).unwrap().ok);
        let sheet = dir.join("sheet.png");
        assert_eq!(engine.preview(&Take { out: &sheet, ..take }, &[3.2, 7.0], None).unwrap().times, [3.2, 7.0]);
        let mut seen = Vec::new();
        let film = engine.render(&take, true, Some(&Job::new()), &mut |percent| seen.push(percent)).unwrap();
        assert_eq!((film.out.as_path(), seen), (out.as_path(), vec![3, 52, 98]));
        assert_eq!(engine.slug("What did we change, and why?").unwrap(), "what-did-we-change-and-why");
        let work = cwd.join(".show-me-how").join("a-video");
        assert_eq!(engine.work_start(&work, &cwd).unwrap(), work);
        assert_eq!(engine.work_clean(&work, &out, &cwd), Ok(()));
        assert!(matches!(engine.work_clean(&work, &dir.join("none.mp4"), &cwd), Err(Failure::Refused(why)) if why.contains("not there yet")));

        let calls: Vec<Value> = stand_in.calls().iter().map(|call| call["args"].clone()).collect();
        assert_eq!(calls[0], json!(["video.mjs", "check", "--cwd", text(&cwd), "--tts", "system"]));
        assert_eq!(calls[2], json!(["video.mjs", "lint", "--storyboard", text(&storyboard), "--cwd", text(&cwd), "--tts", "system"]));
        assert_eq!(calls[3], json!(["video.mjs", "preview", "--storyboard", text(&storyboard), "--scratch", text(&scratch), "--out", text(&sheet), "--cwd", text(&cwd), "--tts", "silent", "--at", "3.2,7"]));
        assert_eq!(calls[4], json!(["video.mjs", "render", "--storyboard", text(&storyboard), "--scratch", text(&scratch), "--out", text(&out), "--cwd", text(&cwd), "--tts", "silent", "--draft"]));
        assert_eq!(calls[6], json!(["work.mjs", "start", "--dir", text(&work), "--cwd", text(&cwd)]));
    }

    #[test]
    fn only_the_gemini_voice_hands_the_key_over() {
        let stand_in = StandIn::new();
        let engine = stand_in.engine();
        let ffmpeg = stand_in.dir().join("the-ffmpeg").to_string_lossy().into_owned();
        // As it was pasted. The engine trims it, so what it quotes is the key alone.
        let gemini = Tts::Gemini { key: " the-saved-key\n".into() };
        engine.check(stand_in.dir(), &Tts::System).unwrap();
        engine.check(stand_in.dir(), &gemini).unwrap();
        engine.lint(&stand_in.dir().join("s.json"), stand_in.dir(), &gemini).unwrap();
        let env: Vec<Value> = stand_in.calls().iter().map(|call| call["env"].clone()).collect();
        assert_eq!(env, [json!({ "FFMPEG_PATH": ffmpeg }), json!({ "FFMPEG_PATH": ffmpeg, "GEMINI_API_KEY": "the-saved-key" }), json!({ "FFMPEG_PATH": ffmpeg })]);

        stand_in.answers(json!([{ "args": ["video.mjs", "check"], "stdout": "{\"ok\":false,\"stderr\":\"400: the-saved-key is not valid\"}\n" }]));
        assert_eq!(engine.check(stand_in.dir(), &gemini), Err(Failure::Refused("400: (the key) is not valid".into())));
        assert_eq!(format!("{gemini:?}"), "gemini-api");
        assert_eq!(Tts::Gemini { key: " \n".into() }.key(), None);
    }

    #[test]
    fn a_long_stderr_is_not_cut_through_the_key() {
        let stand_in = StandIn::new();
        // What is kept of it begins five letters before the key's end, were the key still in it.
        let said = format!("{} the-saved-key{}\n", "x".repeat(3000), "y".repeat(1994));
        stand_in.answers(json!([{ "args": ["video.mjs", "check"], "stderr": said, "exit": 1 }]));
        let why = stand_in.engine().check(stand_in.dir(), &Tts::Gemini { key: "the-saved-key".into() }).unwrap_err().to_string();
        assert!(why.contains("yyy") && !why.contains("d-key"), "{}", &why[..80]);
    }

    #[test]
    fn a_stopped_render_is_not_a_failed_one() {
        let stand_in = StandIn::new();
        stand_in.answers(json!([{ "args": ["video.mjs", "render"], "stderr": "\r3% ", "sleep": 120 }]));
        let dir = stand_in.dir();
        let take = Take { storyboard: &dir.join("s.json"), scratch: dir, out: &dir.join("film.mp4"), cwd: dir, tts: &Tts::Silent };
        let job = Job::new();
        assert_eq!(stand_in.engine().render(&take, false, Some(&job), &mut |_| job.cancel()), Err(Failure::Stopped));
    }

    #[test]
    fn what_is_missing_is_said_in_the_order_it_is_set_up() {
        let stand_in = StandIn::new();
        let root = tempfile::tempdir().unwrap();
        let needs = |env: &HashMap<String, String>| Engine::open(root.path(), env).err();
        assert_eq!(needs(&HashMap::from([("PATH".to_string(), String::new())])), Some(Needs::Node { have: None }));
        assert_eq!(needs(&stand_in.env), Some(Needs::Engine));
        stand_in.stamp(root.path());
        assert_eq!(needs(&stand_in.env), Some(Needs::Ffmpeg));
        assert!(Engine::open_to_look(root.path(), &stand_in.env).is_ok(), "words and pictures need no ffmpeg");
        stand_in.set_up(root.path());
        assert_eq!(needs(&stand_in.env), None);
    }

    /// The real engine, from the network, with the Node.js and the ffmpeg of this computer:
    /// `cargo test -p glasscode_core -- --ignored --test-threads=1 --nocapture the_real_engine`.
    #[test]
    #[ignore = "needs the network and Node.js; about two minutes"]
    fn the_real_engine_is_fetched_and_makes_a_film() {
        let root = tempfile::tempdir().unwrap();
        let env = crate::env::login_shell_env();
        let mut last = None;
        let dir = engine::fetch(root.path(), &env, None, &mut |step| {
            let kind = std::mem::discriminant(&step);
            if last != Some(kind) {
                eprintln!("fetch: {step:?}");
                last = Some(kind);
            }
        })
        .unwrap();
        eprintln!("the engine: {} at {}", engine::PIN.tag, dir.display());
        let ffmpeg = engine::fetch_ffmpeg(root.path(), &env, None, &mut |_| {}).unwrap();
        eprintln!("ffmpeg: {}", ffmpeg.display());
        let engine = Engine::open(root.path(), &env).ok().unwrap();

        let repo = root.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for tts in [Tts::System, Tts::Silent] {
            eprintln!("check: {:?}", engine.check(&repo, &tts).unwrap());
        }
        assert!(matches!(engine.check(&repo, &Tts::Gemini { key: String::new() }), Err(Failure::Refused(why)) if why.contains("GEMINI_API_KEY is not set")));
        eprintln!("catalog: {} characters", engine.catalog().unwrap().len());
        let slug = engine.slug("What did we change, and why?").unwrap();
        assert_eq!(slug, "what-did-we-change-and-why");
        let work = engine.work_start(&repo.join(".show-me-how").join(format!("{slug}-video")), &repo).unwrap();
        let storyboard = work.join("storyboard.json");
        std::fs::copy(dir.join("skills").join("video").join("references").join("example.storyboard.json"), &storyboard).unwrap();
        let lint = engine.lint(&storyboard, &repo, &Tts::System).unwrap();
        eprintln!("lint: {lint:?}");
        assert!(lint.ok);

        let (sheet, out) = (work.join("sheet.png"), root.path().join("film.mp4"));
        let take = Take { storyboard: &storyboard, scratch: &work, out: &out, cwd: &repo, tts: &Tts::Silent };
        let preview = engine.preview(&Take { out: &sheet, ..take }, &[], None).unwrap();
        eprintln!("preview: {preview:?}");
        assert!(sheet.is_file() && preview.times.len() > 1);

        let job = Job::new();
        let stopped = engine.render(&take, true, Some(&job), &mut |_| job.cancel());
        eprintln!("render, stopped at its first progress: {stopped:?}");
        assert_eq!((stopped, out.exists()), (Err(Failure::Stopped), false));

        let mut seen = Vec::new();
        let film = engine.render(&take, true, None, &mut |percent| seen.push(percent)).unwrap();
        eprintln!("render: {film:?}\nprogress: {seen:?}");
        assert!(seen.len() > 5 && seen.is_sorted());
        assert_eq!(std::fs::metadata(&out).unwrap().len(), film.bytes);
        let spoken = engine.render(&Take { tts: &Tts::System, ..take }, true, None, &mut |_| {}).unwrap();
        eprintln!("render with this computer's voice: {spoken:?}");
        assert_eq!(spoken.backend, "system");
        engine.work_clean(&work, &out, &repo).unwrap();
        assert!(!work.exists() && out.is_file());
    }
}
