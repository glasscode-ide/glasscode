//! Making a film: the engine is fetched when it is missing, the film waits for its turn, is
//! rendered beside the others under a name of its own, and is filed once it is whole.
//!
//! - **One render at a time on the computer.** It uses every core, and the narrator's free
//!   requests are counted by the day. The lock is a file, so a second Glasscode waits as well.
//! - **All or nothing.** A render that fails, or is stopped, leaves no film, no line in the list and
//!   no half-made file. What the engine recorded stays in the scratch folder for the next try.
//! - **The progress is its [`Job`]'s**: step 1 of 3 gets the engine ready, step 2 records and draws,
//!   step 3 keeps the film.
//!
//! These functions take minutes: call them from a background task.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::films::{self, Chapter, Film, Films, Length, Subject, SubjectKind};
use super::{Engine, Failure, Needs, Preview, Take, Tts, engine, storyboard};
use crate::model::{new_id, now};
use crate::ops::job::{Failed, Job};
use crate::sys::FileLock;

/// The steps of a render.
const STEPS: u32 = 3;
/// A pull request's film over this size gets a small copy: GitHub takes 10 MB in a comment.
const SMALL_OVER: u64 = 10 * 1024 * 1024;
/// How often a waiting render looks whether it is its turn.
const LOOK: Duration = Duration::from_millis(250);

/// Why there is no film.
#[derive(Debug, thiserror::Error)]
pub enum Unmade {
    #[error("stopped as asked")]
    Stopped,
    /// The engine's own reason: another voice, or a better storyboard, may still make it.
    #[error("{0}")]
    Engine(Failure),
    /// In whole sentences.
    #[error("{0}")]
    Other(String),
}

impl From<Failure> for Unmade {
    fn from(failure: Failure) -> Unmade {
        if failure == Failure::Stopped { Unmade::Stopped } else { Unmade::Engine(failure) }
    }
}

impl From<Failed> for Unmade {
    fn from(failed: Failed) -> Unmade {
        match failed {
            Failed::Cancelled(_) => Unmade::Stopped,
            Failed::Error(error) => error.into(),
        }
    }
}

impl From<anyhow::Error> for Unmade {
    fn from(error: anyhow::Error) -> Unmade {
        Unmade::Other(format!("{error:#}"))
    }
}

impl From<String> for Unmade {
    fn from(why: String) -> Unmade {
        Unmade::Other(why)
    }
}

/// Who reads a film, and what the person should know about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub tts: Tts,
    pub note: Option<String>,
}

/// The one place a voice is chosen, from `--voice` (S4 brings the Gemini key and the person's own
/// default here). Until then this computer's voice reads what Gemini was asked to.
pub fn voice_for(asked: Option<&str>) -> Result<Voice, String> {
    match asked.map(|word| word.trim().to_lowercase()).as_deref() {
        None | Some("system") => Ok(Voice { tts: Tts::System, note: None }),
        Some("none") => Ok(Voice { tts: Tts::Silent, note: None }),
        Some("gemini") => Ok(Voice { tts: Tts::System, note: Some("Gemini is not set up in Glasscode yet, so this computer's voice reads it.".into()) }),
        Some(other) => Err(format!("--voice is gemini, system or none (not {other}).")),
    }
}

/// What the list says of a film beside what its storyboard says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    /// None: a topic, named by the storyboard's title.
    pub subject: Option<Subject>,
    pub request: String,
    pub project: Option<String>,
    pub session: Option<String>,
    pub film_session: Option<String>,
    /// None: read from the storyboard, or from how long the film came out.
    pub length: Option<Length>,
    pub chapter: Option<Chapter>,
}

/// A film to make. It has no `Debug`: the environment is the person's.
pub struct Order {
    /// The Glasscode folder.
    pub root: PathBuf,
    /// The login environment.
    pub env: HashMap<String, String>,
    /// The folder whose `show-me-how.md` (mascot, font, colours) is used.
    pub worktree: PathBuf,
    /// As `storyboard::find` found it.
    pub storyboard: PathBuf,
    /// Half the size, drawn in half the time.
    pub draft: bool,
    pub tts: Tts,
    pub about: About,
}

/// A film that was made and filed.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub film: Film,
    pub path: PathBuf,
    /// The earlier film of the same subject and request, which is gone now.
    pub replaced: Option<Film>,
    /// What the engine remarked, and what could not be made beside the film.
    pub notes: Vec<String>,
}

/// What the person does about a Node.js that is missing or too old.
pub fn node_words(have: Option<engine::Version>) -> String {
    let engine::Version(major, minor, _) = engine::OLDEST_NODE;
    let found = have.map_or("none".to_string(), |version| version.to_string());
    format!("Films need Node.js {major}.{minor} or newer (found {found}). Install it from nodejs.org, then restart Glasscode.")
}

/// The engine, for a command that only looks: nothing is fetched for it.
pub fn look(root: &Path, env: &HashMap<String, String>) -> Result<Engine, String> {
    Engine::open_to_look(root, env).map_err(|needs| match needs {
        Needs::Node { have } => node_words(have),
        _ => "The film engine is not on this computer yet. `glasscode video preview <storyboard>` and `glasscode video render <storyboard>` fetch it, once.".into(),
    })
}

/// The engine, fetched when it is missing, with an ffmpeg when it is `to_film`. `say` gets what is
/// going on.
fn ready(root: &Path, env: &HashMap<String, String>, to_film: bool, job: Option<&Job>, say: &mut dyn FnMut(String)) -> Result<Engine, Unmade> {
    let open = || if to_film { Engine::open(root, env) } else { Engine::open_to_look(root, env) };
    // The engine, then ffmpeg, then both are there.
    for _ in 0..2 {
        match open() {
            Ok(engine) => return Ok(engine),
            Err(Needs::Node { have }) => return Err(Unmade::Other(node_words(have))),
            Err(Needs::Engine) => {
                say("fetching the film engine".into());
                engine::fetch(root, env, job, &mut |fetching| {
                    say(match fetching {
                        engine::Fetching::Download { bytes, of } => format!("fetching the film engine, {}%", bytes * 100 / of.max(1)),
                        engine::Fetching::Unpack => "unpacking the film engine".into(),
                        engine::Fetching::Packages => "installing the film engine's packages".into(),
                    });
                })?;
                ran(job, "fetching the film engine");
            }
            Err(Needs::Ffmpeg) => {
                say("fetching ffmpeg, once, about 80 MB".into());
                engine::fetch_ffmpeg(root, env, job)?;
                ran(job, "fetching ffmpeg");
            }
        }
    }
    open().map_err(|needs| Unmade::Other(format!("The film engine was fetched and still cannot run: {needs}.")))
}

fn ran(job: Option<&Job>, what: &str) {
    if let Some(job) = job {
        job.ran(what);
    }
}

/// `--at 3.2,7`: the seconds to draw; none for the whole sheet.
pub fn seconds(at: Option<&str>) -> Result<Vec<f64>, String> {
    let Some(at) = at else { return Ok(Vec::new()) };
    let second = |word: &str| word.trim().parse::<f64>().ok().filter(|second| second.is_finite() && *second >= 0.0);
    at.split(',').map(second).collect::<Option<Vec<f64>>>().ok_or_else(|| format!("--at takes seconds, such as 3.2,7 (not {at})."))
}

/// Draw the contact sheet of a storyboard beside it, or the pictures at the seconds `at`.
pub fn preview(root: &Path, env: &HashMap<String, String>, worktree: &Path, storyboard: &Path, at: &[f64], tts: &Tts, job: Option<&Job>) -> Result<Preview, Unmade> {
    let scratch = storyboard::scratch(storyboard)?;
    let engine = ready(root, env, false, job, &mut |text| step(job, 1, 2, text))?;
    step(job, 2, 2, "drawing the contact sheet".into());
    let sheet = scratch.join(storyboard::SHEET);
    Ok(engine.preview(&Take { storyboard, scratch: &scratch, out: &sheet, cwd: worktree, tts }, at, job)?)
}

fn step(job: Option<&Job>, step: u32, of: u32, text: String) {
    if let Some(job) = job {
        job.step(step, of, text);
    }
}

/// Render the film and file it. `job` says how far it is, and stops it.
pub fn render(order: &Order, job: &Job) -> Result<Made, Unmade> {
    let words = storyboard::words(&order.storyboard)?;
    let scratch = storyboard::scratch(&order.storyboard)?;
    let engine = ready(&order.root, &order.env, true, Some(job), &mut |text| job.step(1, STEPS, text))?;
    let _turn = turn(&order.root, job)?;
    let films = Films::at(&order.root);
    std::fs::create_dir_all(&films.dir).map_err(|error| format!("{} could not be made: {error}.", films.dir.display()))?;
    films.sweep(Duration::ZERO);
    let id = new_id();
    let made = film(order, &engine, &films, &id, &words, &scratch, job);
    if made.is_err() {
        films.undo(&id);
        clear_scratch(&scratch);
    }
    films.sweep(films::LET_GO);
    made
}

/// Wait until no other film is being made on this computer.
fn turn(root: &Path, job: &Job) -> Result<FileLock, Unmade> {
    let lock = root.join("show-me-how").join("render.lock");
    loop {
        stopped(job)?;
        if let Some(turn) = FileLock::try_take(&lock)? {
            return Ok(turn);
        }
        job.step(1, STEPS, "waiting for another film to finish");
        std::thread::sleep(LOOK);
    }
}

fn stopped(job: &Job) -> Result<(), Unmade> {
    if job.cancelled() { Err(Unmade::Stopped) } else { Ok(()) }
}

/// The film `id`, from its first frame to its line in the list.
fn film(order: &Order, engine: &Engine, films: &Films, id: &str, words: &storyboard::Words, scratch: &Path, job: &Job) -> Result<Made, Unmade> {
    let take = Take { storyboard: &order.storyboard, scratch, out: scratch, cwd: &order.worktree, tts: &order.tts };
    job.step(2, STEPS, "recording the script");
    let part = films.dir.join(format!("{id}.mp4.part"));
    let made = engine.render(&Take { out: &part, ..take }, order.draft, Some(job), &mut |percent| job.step(2, STEPS, format!("drawing the film, {percent}%")))?;
    stopped(job)?;
    job.step(3, STEPS, "keeping the film");
    keep(&part, &films.film(id))?;
    if let Some(subtitles) = &made.srt {
        keep(subtitles, &films.subtitles(id))?;
    }
    let mut notes: Vec<String> = made.notes.into_iter().chain(made.warnings).collect();

    // The film is good without a picture, and without a small copy: only a stop ends it here.
    let picture = films.dir.join(format!("{id}.part.png"));
    let drawn = engine.preview(&Take { out: &picture, ..take }, &[made.seconds / 2.0], Some(job)).map_err(Unmade::from).and_then(|_| keep(&picture, &films.picture(id)));
    beside(drawn, "No picture of it could be drawn", &mut notes)?;
    let subject = order.about.subject.clone().unwrap_or_else(|| Subject { kind: SubjectKind::Topic, reference: words.title.clone() });
    if subject.kind == SubjectKind::PullRequest && made.bytes > SMALL_OVER && !order.draft {
        let part = films.dir.join(format!("{id}-small.mp4.part"));
        let small = engine.render(&Take { out: &part, ..take }, true, Some(job), &mut |percent| job.step(3, STEPS, format!("making a small copy, {percent}%")));
        beside(small.map_err(Unmade::from).and_then(|_| keep(&part, &films.small(id))), "No small copy of it could be made", &mut notes)?;
    }
    stopped(job)?;

    let about = &order.about;
    let film = Film {
        id: id.into(),
        title: words.title.clone(),
        teaches: words.teaches.clone(),
        subject,
        request: about.request.clone(),
        project: about.project.clone(),
        session: about.session.clone(),
        film_session: about.film_session.clone(),
        length: about.length.unwrap_or_else(|| Length::of(words.length.unwrap_or(made.seconds))),
        seconds: made.seconds,
        bytes: made.bytes,
        voice: made.backend,
        chapter: about.chapter.clone(),
        created: now(),
    };
    let replaced = films.add(film.clone())?;
    Ok(Made { path: films.film(id), film, replaced, notes })
}

/// Give a finished file its name.
fn keep(part: &Path, place: &Path) -> Result<(), Unmade> {
    engine::rename(part, place).map_err(|error| Unmade::Other(format!("{} could not be written: {error}.", place.display())))
}

/// What goes with a film: its failure is a note, and only a stop is passed on.
fn beside(made: Result<(), Unmade>, words: &str, notes: &mut Vec<String>) -> Result<(), Unmade> {
    match made {
        Err(Unmade::Stopped) => Err(Unmade::Stopped),
        Err(why) => {
            log::warn!("films: {words}: {why}");
            notes.push(format!("{words}: {why}"));
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// Remove what a stopped engine leaves in the scratch folder: `movie-<n>.mp4` and `mix-<n>.wav`,
/// named by its process. The recordings stay: the next try needs them.
fn clear_scratch(scratch: &Path) {
    for entry in std::fs::read_dir(scratch).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let number = name.strip_prefix("movie-").and_then(|rest| rest.strip_suffix(".mp4")).or_else(|| name.strip_prefix("mix-").and_then(|rest| rest.strip_suffix(".wav")));
        let its_own = number.is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
        if its_own && entry.file_type().is_ok_and(|kind| kind.is_file())
            && let Err(error) = films::remove(&entry.path(), films::LET_GO)
        {
            log::warn!("films: {} could not be removed: {error}", entry.path().display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;
    use crate::video::films::Filter;
    use crate::video::stand_in::StandIn;

    /// A Glasscode folder with a ready engine, and a worktree with a storyboard.
    struct Set {
        stand_in: StandIn,
        home: tempfile::TempDir,
    }

    impl Set {
        fn new() -> Set {
            let set = Set { stand_in: StandIn::new(), home: tempfile::tempdir().unwrap() };
            set.stand_in.set_up(&set.root());
            std::fs::create_dir_all(set.scratch()).unwrap();
            std::fs::write(set.scratch().join("storyboard.json"), r#"{"title":"The cache that lied","remember":"a cache never knows it's wrong"}"#).unwrap();
            set
        }

        fn root(&self) -> PathBuf {
            self.home.path().join("glasscode")
        }

        fn worktree(&self) -> PathBuf {
            self.home.path().join("shop")
        }

        fn scratch(&self) -> PathBuf {
            self.worktree().join(storyboard::FOLDER).join("a-video")
        }

        fn films(&self) -> Films {
            Films::at(&self.root())
        }

        fn order(&self, about: About) -> Order {
            Order { root: self.root(), env: self.stand_in.env.clone(), worktree: self.worktree(), storyboard: self.scratch().join("storyboard.json"), draft: false, tts: Tts::Silent, about }
        }

        /// The names in the films' folder, without the list and its lock.
        fn kept(&self) -> Vec<String> {
            let names = std::fs::read_dir(self.films().dir).into_iter().flatten().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned());
            let mut names: Vec<String> = names.filter(|name| !name.starts_with("index.")).collect();
            names.sort();
            names
        }

        fn renders(&self) -> Vec<Value> {
            self.stand_in.calls().into_iter().map(|call| call["args"].clone()).filter(|args| args[1] == "render").collect()
        }
    }

    fn pull_request() -> About {
        About { subject: Some(Subject { kind: SubjectKind::PullRequest, reference: "acme/shop#42".into() }), ..About::default() }
    }

    /// The engine's answer to a render that made `bytes`.
    fn rendered(bytes: u64) -> String {
        json!({ "ok": true, "out": "film", "seconds": 65.04, "bytes": bytes, "backend": "silent", "notes": ["runs 65 s"] }).to_string()
    }

    #[test]
    fn a_render_files_the_film_with_its_picture() {
        let set = Set::new();
        let job = Job::new();
        let about = About { project: Some("shop".into()), session: Some("s1".into()), ..About::default() };
        let made = render(&set.order(about), &job).unwrap();
        let film = &made.film;
        assert_eq!((film.title.as_str(), film.teaches.as_str(), film.seconds, film.bytes), ("The cache that lied", "a cache never knows it's wrong", 65.04, 4_185_118));
        assert_eq!(film.subject, Subject { kind: SubjectKind::Topic, reference: "The cache that lied".into() });
        assert_eq!((film.project.as_deref(), film.session.as_deref(), film.voice.as_str(), film.length), (Some("shop"), Some("s1"), "silent", Length::Standard));
        assert_eq!(set.kept(), [format!("{}.mp4", film.id), format!("{}.png", film.id)]);
        assert_eq!(set.films().list(&Filter::default()).unwrap(), std::slice::from_ref(film));
        assert_eq!((made.path, made.replaced), (set.films().film(&film.id), None));
        assert_eq!(job.progress().map(|p| (p.step, p.of, p.text)), Some((3, 3, "keeping the film".into())));

        let calls: Vec<Value> = set.stand_in.calls().into_iter().map(|call| call["args"].clone()).collect();
        let picture = calls.iter().find(|args| args[1] == "preview").unwrap().as_array().unwrap();
        assert_eq!(picture[picture.len() - 2..], [json!("--at"), json!("32.52")], "the middle of the film");
        assert!(calls.iter().any(|args| args[1] == "render" && args[8] == "--cwd" && args[9] == json!(set.worktree())), "{calls:?}");
        assert!(set.stand_in.calls().iter().all(|call| call["env"].get("GEMINI_API_KEY").is_none()));
    }

    #[test]
    fn a_film_rendered_again_replaces_the_first() {
        let set = Set::new();
        let first = render(&set.order(About::default()), &Job::new()).unwrap().film;
        let second = render(&set.order(About::default()), &Job::new()).unwrap();
        assert_ne!(first.id, second.film.id);
        assert_eq!(second.replaced.map(|film| film.id), Some(first.id));
        assert_eq!(set.kept(), [format!("{}.mp4", second.film.id), format!("{}.png", second.film.id)]);
    }

    #[test]
    fn a_large_film_of_a_pull_request_gets_a_small_copy() {
        let set = Set::new();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "made": "a film", "stdout": rendered(SMALL_OVER + 1) }]));
        let made = render(&set.order(pull_request()), &Job::new()).unwrap();
        assert_eq!(set.kept(), [format!("{}-small.mp4", made.film.id), format!("{}.mp4", made.film.id), format!("{}.png", made.film.id)]);
        let drafts: Vec<bool> = set.renders().iter().map(|args| args.as_array().unwrap().contains(&json!("--draft"))).collect();
        assert_eq!(drafts, [false, true]);
        // Not for a film that fits, nor for one that no pull request is about.
        render(&set.order(About::default()), &Job::new()).unwrap();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "made": "a film", "stdout": rendered(SMALL_OVER) }]));
        render(&set.order(pull_request()), &Job::new()).unwrap();
        assert_eq!(set.renders().len(), 4);
        assert!(!set.kept().iter().any(|name| name.contains("small")), "the replaced film took its small copy with it");
    }

    #[test]
    fn a_film_without_a_picture_is_a_film() {
        let set = Set::new();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "preview"], "stdout": "{\"ok\":false,\"stderr\":\"no font\"}" }]));
        let made = render(&set.order(About::default()), &Job::new()).unwrap();
        assert_eq!(made.notes, ["No picture of it could be drawn: no font"]);
        assert_eq!(set.kept(), [format!("{}.mp4", made.film.id)]);
    }

    #[test]
    fn subtitles_are_kept_beside_the_film() {
        let set = Set::new();
        // The engine names them after the file it writes, so the test plays its part once.
        let films = set.films();
        std::fs::create_dir_all(&films.dir).unwrap();
        let written = set.home.path().join("film.srt");
        std::fs::write(&written, "1").unwrap();
        let answer = json!({ "ok": true, "out": "film", "srt": written, "seconds": 65.04, "bytes": 9, "backend": "silent" }).to_string();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "made": "a film", "stdout": answer }]));
        let made = render(&set.order(About::default()), &Job::new()).unwrap();
        assert!(films.subtitles(&made.film.id).is_file() && !written.exists());
    }

    #[test]
    fn a_second_render_waits_for_the_first_and_can_be_stopped_while_it_waits() {
        let set = Arc::new(Set::new());
        let turn = FileLock::take(&set.root().join("show-me-how").join("render.lock")).unwrap();
        let start = |set: &Arc<Set>, job: &Arc<Job>| {
            let (set, job) = (set.clone(), job.clone());
            std::thread::spawn(move || render(&set.order(About::default()), &job))
        };
        let (second, third) = (Job::new(), Job::new());
        let (waits, stops) = (start(&set, &second), start(&set, &third));
        for job in [&second, &third] {
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while job.progress().is_none_or(|p| p.text != "waiting for another film to finish") {
                assert!(std::time::Instant::now() < until, "{:?}", job.progress());
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        third.cancel();
        assert!(matches!(stops.join().unwrap(), Err(Unmade::Stopped)));
        assert!(!waits.is_finished() && set.renders().is_empty());
        drop(turn);
        assert_eq!(waits.join().unwrap().unwrap().film.title, "The cache that lied");
    }

    #[test]
    fn a_stopped_render_leaves_no_file() {
        let set = Set::new();
        let kept = render(&set.order(About { request: "an earlier one".into(), ..About::default() }), &Job::new()).unwrap().film;
        let scratch = set.scratch();
        for name in ["movie-4711.mp4", "mix-4711.wav", "movie-night.mp4", "sheet.png"] {
            std::fs::write(scratch.join(name), "x").unwrap();
        }
        std::fs::create_dir(scratch.join("voice")).unwrap();
        // It wrote the film's file, and still runs when it is stopped.
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "made": "half a film", "stderr": "\r3% ", "sleep": 120 }]));
        let job = Job::new();
        let order = set.order(About::default());
        let stopper = {
            let job = job.clone();
            std::thread::spawn(move || {
                while job.progress().is_none_or(|p| p.text != "drawing the film, 3%") {
                    std::thread::sleep(Duration::from_millis(20));
                }
                job.cancel();
            })
        };
        assert!(matches!(render(&order, &job), Err(Unmade::Stopped)));
        stopper.join().unwrap();
        assert_eq!(set.kept(), [format!("{}.mp4", kept.id), format!("{}.png", kept.id)]);
        assert_eq!(set.films().list(&Filter::default()).unwrap(), [kept]);
        let mut left: Vec<String> = std::fs::read_dir(&scratch).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["movie-night.mp4", "sheet.png", "storyboard.json", "voice"]);
    }

    #[test]
    fn a_failed_render_says_why_and_leaves_the_earlier_film() {
        let set = Set::new();
        let first = render(&set.order(About::default()), &Job::new()).unwrap().film;
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "stdout": "{\"ok\":false,\"errors\":[\"scenes[0]: needs beats\"],\"warnings\":[]}" }]));
        assert_eq!(render(&set.order(About::default()), &Job::new()).unwrap_err().to_string(), "the storyboard has errors: scenes[0]: needs beats");
        assert_eq!(set.films().list(&Filter::default()).unwrap(), [first]);
        // What a render left that never came to its end is gone after the next one.
        let half = set.films().dir.join("0-0.mp4.part");
        std::fs::write(&half, "half").unwrap();
        assert!(render(&set.order(About::default()), &Job::new()).is_err());
        assert!(!half.exists());
    }

    #[test]
    fn a_node_that_is_missing_or_too_old_is_named() {
        let set = Set::new();
        let nothing = HashMap::from([("PATH".to_string(), String::new())]);
        let order = Order { env: nothing.clone(), ..set.order(About::default()) };
        let none = "Films need Node.js 20.9 or newer (found none). Install it from nodejs.org, then restart Glasscode.";
        assert_eq!(render(&order, &Job::new()).unwrap_err().to_string(), none);
        assert_eq!(look(&set.root(), &nothing).err().as_deref(), Some(none));
        set.stand_in.answers(json!([{ "args": ["--version"], "stdout": "v18.19.1\n" }]));
        assert_eq!(render(&set.order(About::default()), &Job::new()).unwrap_err().to_string(), "Films need Node.js 20.9 or newer (found 18.19.1). Install it from nodejs.org, then restart Glasscode.");
    }

    #[test]
    fn a_look_fetches_nothing() {
        let set = Set::new();
        let bare = set.home.path().join("bare");
        assert!(look(&bare, &set.stand_in.env).err().unwrap().starts_with("The film engine is not on this computer yet."));
        assert!(!bare.exists());
    }

    #[test]
    fn a_sheet_is_drawn_beside_its_storyboard() {
        let set = Set::new();
        let storyboard = set.scratch().join("storyboard.json");
        let drawn = preview(&set.root(), &set.stand_in.env, &set.worktree(), &storyboard, &[3.2, 7.0], &Tts::System, None).unwrap();
        assert_eq!((drawn.out, drawn.times), (set.scratch().join("sheet.png"), vec![3.2, 7.0]));
        assert!(set.scratch().join("sheet.png").is_file());
    }

    #[test]
    fn the_pictures_to_draw_are_named_by_their_seconds() {
        assert_eq!(seconds(None), Ok(vec![]));
        assert_eq!(seconds(Some("3.2, 7")), Ok(vec![3.2, 7.0]));
        for wrong in ["", "soon", "3,,4", "-1", "NaN", "inf"] {
            assert_eq!(seconds(Some(wrong)), Err(format!("--at takes seconds, such as 3.2,7 (not {wrong}).")));
        }
    }

    #[test]
    fn a_voice_is_this_computers_unless_there_is_none() {
        let tts = |asked: Option<&str>| voice_for(asked).unwrap().tts;
        assert_eq!([tts(None), tts(Some("system")), tts(Some("None")), tts(Some("gemini"))], [Tts::System, Tts::System, Tts::Silent, Tts::System]);
        assert!(voice_for(Some("gemini")).unwrap().note.is_some() && voice_for(None).unwrap().note.is_none());
        assert_eq!(voice_for(Some("loud")).unwrap_err(), "--voice is gemini, system or none (not loud).");
    }

    /// The whole way of `video render` with the real engine, from an empty Glasscode folder:
    /// `cargo test -p glasscode_core -- --ignored --test-threads=1 --nocapture the_real_engine_films`.
    #[test]
    #[ignore = "needs the network and Node.js; about two minutes"]
    fn the_real_engine_films_a_storyboard_from_an_empty_folder() {
        use crate::video::answers;

        let home = tempfile::tempdir().unwrap();
        let (root, worktree) = (home.path().join("glasscode"), home.path().join("shop"));
        let scratch = worktree.join(storyboard::FOLDER).join("a-video");
        std::fs::create_dir_all(&scratch).unwrap();
        let storyboard = scratch.join("storyboard.json");
        std::fs::write(&storyboard, "{}").unwrap();
        let env = crate::env::login_shell_env();
        let say = |reply: &crate::control::Reply| eprintln!("{}\n", serde_json::to_string_pretty(reply).unwrap());
        let went_well = |reply: &crate::control::Reply| matches!(reply, crate::control::Reply::Done { code: 0, .. });

        say(&answers::check(&root, &env));
        assert!(!went_well(&answers::guide(&root, &env)), "nothing is fetched to look");
        // The first sheet fetches the engine. An empty storyboard is refused, in the engine's words.
        let refused = preview(&root, &env, &worktree, &storyboard, &[], &Tts::System, None);
        assert!(matches!(refused, Err(Unmade::Engine(Failure::Storyboard { .. }))), "{refused:?}");
        say(&answers::lint(&root, &env, &worktree, &storyboard, &Tts::System));
        let example = root.join("show-me-how/engine/skills/video/references/example.storyboard.json");
        std::fs::copy(&example, &storyboard).unwrap();
        say(&answers::lint(&root, &env, &worktree, &storyboard, &Tts::System));
        assert!(went_well(&answers::guide(&root, &env)));
        let sheet = preview(&root, &env, &worktree, &storyboard, &[], &Tts::System, None);
        assert!(scratch.join(storyboard::SHEET).is_file());
        say(&answers::preview(sheet, None));

        let films = Films::at(&root);
        let names = |dir: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let order = |env: &HashMap<String, String>| Order { root: root.clone(), env: env.clone(), worktree: worktree.clone(), storyboard: storyboard.clone(), draft: true, tts: Tts::Silent, about: About { project: Some("shop".into()), ..About::default() } };

        // Stopped while it draws: no film, no line, and nothing of it in either folder.
        let job = Job::new();
        let stopped = std::thread::scope(|scope| {
            let made = scope.spawn(|| render(&order(&env), &job));
            while !made.is_finished() && !job.progress().is_some_and(|progress| progress.text.starts_with("drawing the film, ") && !progress.text.ends_with(" 0%")) {
                std::thread::sleep(LOOK / 5);
            }
            eprintln!("stopping at: {:?}", job.progress());
            job.cancel();
            made.join().unwrap()
        });
        say(&answers::render(&films, stopped, None, &job));
        eprintln!("after the stop: {:?} and {:?}", names(&films.dir), names(&scratch));
        assert!(films.list(&Filter::default()).unwrap().is_empty());
        assert!(!names(&films.dir).iter().any(|name| name.contains(".mp4") || name.contains(".png")));
        assert!(!names(&scratch).iter().any(|name| name.starts_with("movie-") || name.starts_with("mix-")));

        // Made, then made again: the second takes the place of the first.
        let first = render(&order(&env), &Job::new()).unwrap();
        let job = Job::new();
        let second = render(&order(&env), &job);
        let film = second.as_ref().unwrap().film.clone();
        say(&answers::render(&films, second, None, &job));
        say(&answers::list(&films, &Filter::default(), |_| true, |id| Some(id.to_uppercase())));
        eprintln!("kept: {:?}", names(&films.dir));
        assert_eq!(films.list(&Filter::default()).unwrap(), std::slice::from_ref(&film));
        assert_eq!(std::fs::metadata(films.film(&film.id)).unwrap().len(), film.bytes);
        assert!(std::fs::read(films.picture(&film.id)).unwrap().starts_with(b"\x89PNG"));
        assert!(!names(&films.dir).iter().any(|name| name.contains("part") || name.contains(&first.film.id)));
        say(&answers::check(&root, &env));
    }
}
