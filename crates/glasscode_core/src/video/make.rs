//! Making a film: it waits for its turn, the storyboard is read, the engine is fetched when it is
//! missing, and the film is rendered beside the others under a name of its own and filed once it is
//! whole.
//!
//! - **One render at a time on the computer.** It uses every core, and the narrator's free
//!   requests are counted by the day. The lock is a file, so a second Glasscode waits as well. Each
//!   session has one render waiting at most: a wait holds a thread.
//! - **The storyboard is read once, when it is the film's turn**, and the engine gets a copy in a
//!   folder of the app's own ([`super::work`]): what a session changes after that changes nothing.
//! - **A storyboard the person wants to see first** ([`FirstLook`]) is read and drawn before that, and
//!   the film is made of what they saw. While the person looks, the session's one place is taken and
//!   the lock is not: other films go on.
//! - **All or nothing.** A render that fails, or is stopped, leaves no film, no line in the list and
//!   no half-made file. What the engine recorded stays in the work folder for the next try.
//! - **The progress is its [`Job`]'s**: step 1 of 3 gets the engine ready, step 2 records and draws,
//!   step 3 keeps the film.
//!
//! These functions take minutes: call them from a background task.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::films::{self, Chapter, Film, Films, Length, Subject, SubjectKind};
use super::first_look::{FirstLook, Said, Shown, WAITS};
use super::work::{self, Work};
use super::voice::Chooser;
use super::{Engine, Failure, Needs, Preview, Take, Tts, engine};
use crate::gate::{Authority, SessionOrigin, SessionOrigins};
use crate::git;
use crate::model::{Session, State, new_id, now};
use crate::ops::job::{Failed, Job};
use crate::store::Store as _;
use crate::sys::{self, FileLock};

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
    /// The person saw the storyboard first, and asks for this change.
    #[error("not rendered, the person asks: {0}")]
    Asked(String),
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

/// What the list says of a film beside what its storyboard says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    /// None: a topic, named by the storyboard's title.
    pub subject: Option<Subject>,
    pub request: String,
    pub project: Option<String>,
    pub session: Option<String>,
    pub film_session: Option<String>,
    /// None, or as long as it needs: read from the storyboard, or from how long the film came out.
    pub length: Option<Length>,
    pub chapter: Option<Chapter>,
}

/// A worktree a quarantined session works in: a stranger's branch may be checked out there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stranger {
    pub worktree: PathBuf,
    /// The project's own checkout.
    pub checkout: Option<PathBuf>,
}

/// Which worktrees have a stranger's files. A quarantined session says so while it is there. After it
/// was closed its worktree still is, so the checkout of a pull request counts as a stranger's
/// (`git::pull_request_checkout`) until a session shows that its author is trusted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Strangers {
    pub sessions: Vec<Stranger>,
    /// Where a session for a pull request works that is not quarantined: its author was looked up when
    /// it was started. A session that someone only opened there says nothing of the author.
    pub trusted: Vec<PathBuf>,
}

impl Strangers {
    /// What the app knows now. An error, in plain words, while it cannot tell which sessions are
    /// quarantined: every one would look like the person's own.
    pub fn of(state: &State, authority: &Authority) -> Result<Strangers, String> {
        if !authority.origins_read {
            return Err(format!("Glasscode could not read which sessions work with a stranger's text ({}). It makes no films until it can.", SessionOrigins::path().display()));
        }
        let (quarantined, others): (Vec<&Session>, Vec<&Session>) = state.sessions.iter().partition(|session| authority.origin(&session.id) == SessionOrigin::Quarantine);
        let for_a_pull_request = |session: &&Session| session.review.is_some() || session.film.as_ref().is_some_and(|film| film.subject.kind == SubjectKind::PullRequest);
        Ok(Strangers {
            sessions: quarantined.into_iter().map(|session| Stranger { worktree: session.worktree.clone(), checkout: state.project(&session.project_id).map(|project| project.root.clone()) }).collect(),
            trusted: others.into_iter().filter(for_a_pull_request).map(|session| session.worktree.clone()).collect(),
        })
    }

    /// Whether `folder` is in a stranger's worktree: then the project's own checkout, when there is
    /// one. It looks at the disk.
    fn checkout_of(&self, folder: &Path) -> Option<Option<PathBuf>> {
        // A repository inside a stranger's worktree is the stranger's too.
        let quarantined = self.sessions.iter().find(|stranger| folder.ancestors().any(|dir| sys::same_path(&stranger.worktree, dir)));
        quarantined.map(|stranger| stranger.checkout.clone()).or_else(|| {
            let repositories = folder.ancestors().filter(|dir| dir.join(".git").exists());
            repositories.filter(|dir| !self.trusted.iter().any(|trusted| sys::same_path(trusted, dir))).find_map(git::pull_request_checkout)
        })
    }
}

/// The folder whose `show-me-how.md` (mascot, font, colours) a film from `worktree` uses: the
/// engine's `--cwd`. That file can name any font file on the computer, so a stranger's does not
/// count: then it is the project's own checkout, and none (the engine's own look) when there is no
/// other. It looks at the disk.
pub fn look_from(worktree: &Path, strangers: &Strangers) -> Option<PathBuf> {
    match strangers.checkout_of(worktree) {
        None => Some(worktree.to_path_buf()),
        Some(checkout) => checkout.filter(|checkout| strangers.checkout_of(checkout).is_none()),
    }
}

/// The files of a film, as `storyboard::find` found them, and whose look it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub worktree: PathBuf,
    pub storyboard: PathBuf,
    /// From [`look_from`].
    pub look: Option<PathBuf>,
}

impl Source {
    fn cwd<'a>(&'a self, engine: &'a Engine) -> &'a Path {
        self.look.as_deref().unwrap_or(&engine.dir)
    }
}

/// A film to make. It has no `Debug`: the environment is the person's.
pub struct Order {
    /// The Glasscode folder.
    pub root: PathBuf,
    /// The login environment.
    pub env: HashMap<String, String>,
    pub source: Source,
    /// Half the size, drawn in half the time.
    pub draft: bool,
    /// Who reads it.
    pub voice: Arc<Chooser>,
    /// The voice of the first look, which reads nothing: it settles how long the lines take
    /// (`Reader::to_look`).
    pub to_look: Tts,
    pub about: About,
    /// The person sees the storyboard before anything is recorded.
    pub first_look: Option<Arc<FirstLook>>,
}

/// A film that was made and filed.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub film: Film,
    pub path: PathBuf,
    /// The earlier films of the same subject and request, which are gone now.
    pub replaced: Vec<Film>,
    /// What the engine remarked, and what could not be made beside the film.
    pub notes: Vec<String>,
}

/// What the person does about a Node.js that is missing or too old.
pub fn node_words(have: Option<engine::Version>) -> String {
    let engine::Version(major, minor, _) = engine::OLDEST_NODE;
    let found = have.map_or("none".to_string(), |version| version.to_string());
    format!("Films need Node.js {major}.{minor} or newer (found {found}). Install it from nodejs.org, then restart Glasscode.")
}

/// What the person does where there is no ffmpeg to fetch.
pub fn ffmpeg_words() -> &'static str {
    "Films need an ffmpeg that writes H.264, and there is none to fetch for this kind of computer. Install ffmpeg, then restart Glasscode."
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
pub(super) fn ready(root: &Path, env: &HashMap<String, String>, to_film: bool, job: Option<&Job>, say: &mut dyn FnMut(String)) -> Result<Engine, Unmade> {
    ready_with(&|| engine::ffmpeg(root, env), root, env, to_film, job, say)
}

/// [`ready`], with the ffmpeg this computer has.
fn ready_with(ffmpeg: &dyn Fn() -> engine::Ffmpeg, root: &Path, env: &HashMap<String, String>, to_film: bool, job: Option<&Job>, say: &mut dyn FnMut(String)) -> Result<Engine, Unmade> {
    let open = || if to_film { Engine::open(root, env) } else { Engine::open_to_look(root, env) };
    // The engine, then ffmpeg, then both are there.
    for _ in 0..2 {
        match open() {
            Ok(engine) => return Ok(engine),
            Err(Needs::Node { have }) => return Err(Unmade::Other(node_words(have))),
            // Said before the engine is fetched: it could not film here.
            Err(Needs::Engine | Needs::Ffmpeg) if to_film && ffmpeg() == engine::Ffmpeg::Nowhere => return Err(Unmade::Other(ffmpeg_words().into())),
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
                say("fetching ffmpeg, once, about 30 MB".into());
                engine::fetch_ffmpeg(root, env, job, &mut |fetching| {
                    say(match fetching {
                        engine::Fetching::Download { bytes, of } => format!("fetching ffmpeg, once, {}%", bytes * 100 / of.max(1)),
                        _ => "unpacking ffmpeg".into(),
                    });
                })?;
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

/// What the engine finds in a storyboard. Nothing is fetched and nothing is drawn.
pub fn lint(root: &Path, env: &HashMap<String, String>, source: &Source, tts: &Tts) -> Result<super::Lint, Unmade> {
    let engine = look(root, env)?;
    let work = Work::begin(root, &source.worktree, &source.storyboard, false)?;
    let lint = engine.lint(&work.storyboard, source.cwd(&engine), tts).map_err(|failure| work.own_failure(failure))?;
    Ok(super::Lint { warnings: work.own_warnings(lint.warnings), ..lint })
}

/// Draw the contact sheet of a storyboard beside it, or the pictures at the seconds `at`.
pub fn preview(root: &Path, env: &HashMap<String, String>, source: &Source, at: &[f64], tts: &Tts, job: Option<&Job>) -> Result<Preview, Unmade> {
    let work = Work::begin(root, &source.worktree, &source.storyboard, true)?;
    let engine = ready(root, env, false, job, &mut |text| step(job, 1, 2, text))?;
    step(job, 2, 2, "drawing the contact sheet".into());
    let take = Take { storyboard: &work.storyboard, scratch: &work.scratch, out: &work.sheet(), cwd: source.cwd(&engine), tts };
    let drawn = engine.preview(&take, at, job).map_err(|failure| work.own_failure(failure))?;
    Ok(Preview { out: work.hand_out_sheet()?, warnings: work.own_warnings(drawn.warnings), ..drawn })
}

fn step(job: Option<&Job>, step: u32, of: u32, text: String) {
    if let Some(job) = job {
        job.step(step, of, text);
    }
}

/// Render the film and file it. `job` says how far it is, and stops it.
pub fn render(order: &Order, job: &Job) -> Result<Made, Unmade> {
    let lock = order.root.join("show-me-how").join("render.lock");
    // Whose render it is: a film session's own, and not that of the session its film is about.
    let session = order.about.film_session.as_deref().or(order.about.session.as_deref());
    let (seen, place) = match &order.first_look {
        Some(look) => {
            let place = session.map(|session| Waiting::enter(&lock, session, Until::Seen)).transpose()?;
            (Some(shown(order, look, job)?), place)
        }
        None => (None, None),
    };
    let _turn = turn(&lock, session, place, job)?;
    let work = match seen {
        Some(work) => work,
        None => Work::begin(&order.root, &order.source.worktree, &order.source.storyboard, true)?,
    };
    // Said before anything is fetched for it.
    work.read.words()?;
    let engine = ready(&order.root, &order.env, true, Some(job), &mut |text| job.step(1, STEPS, text))?;
    // Not before all the waiting: meanwhile the person may take their key away, or say that the
    // project stays on this computer.
    let voice = order.voice.choose();
    work::sweep(&order.root);
    let films = Films::at(&order.root);
    films.sweep(Duration::ZERO);
    let id = new_id();
    films.expect(&id)?;
    let made = film(order, &engine, &voice.tts, &films, &id, &work, job);
    if made.is_err() {
        films.undo(&id);
    }
    // What a stopped engine left, here or in a Glasscode that was closed.
    work.clear_half_made();
    films.sweep(films::LET_GO);
    made
}

/// Show the storyboard to the person and wait for their word. The film is made of what they saw, so
/// this is the storyboard's one reading, and what they see is the sheet in the app's folder. That sheet is drawn here and not trusted to be there: the
/// agent may have drawn an earlier version, single moments, or another chapter.
fn shown(order: &Order, look: &FirstLook, job: &Job) -> Result<Work, Unmade> {
    let work = Work::begin(&order.root, &order.source.worktree, &order.source.storyboard, true)?;
    let engine = ready(&order.root, &order.env, false, Some(job), &mut |text| job.step(1, STEPS, text))?;
    job.step(1, STEPS, "drawing the contact sheet");
    let take = Take { storyboard: &work.storyboard, scratch: &work.scratch, out: &work.sheet(), cwd: order.source.cwd(&engine), tts: &order.to_look };
    let drawn = engine.preview(&take, &[], Some(job)).map_err(|failure| work.own_failure(failure))?;
    work.hand_out_sheet()?;
    job.step(1, STEPS, WAITS);
    match look.wait(Shown { seconds: drawn.seconds, sheet: work.sheet() }, job, || work.keep()) {
        Some(Said::Render) => Ok(work),
        Some(Said::Change(words)) => Err(Unmade::Asked(words)),
        None => Err(Unmade::Stopped),
    }
}

/// What a session's render waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Until {
    /// The person has looked at its storyboard.
    Seen,
    /// It is its turn.
    Turn,
}

/// The sessions whose render waits, with the lock it waits for.
static WAITING: Mutex<Vec<(PathBuf, String, Until)>> = Mutex::new(Vec::new());

/// A session's place among those that wait, until it is dropped.
struct Waiting(PathBuf, String);

impl Waiting {
    /// Refused while the session has a render that waits.
    fn enter(lock: &Path, session: &str, until: Until) -> Result<Waiting, String> {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        match waiting.iter().find(|(at, of, _)| at == lock && of == session) {
            Some((.., Until::Turn)) => return Err("A film of this session waits for its turn already. Let that one finish, or stop it, then ask again.".into()),
            Some((.., Until::Seen)) => return Err("The person has a storyboard of this session before them already. Wait for their word with `glasscode wait <id>`, or stop that render, then ask again.".into()),
            None => {}
        }
        waiting.push((lock.to_path_buf(), session.to_string(), until));
        Ok(Waiting(lock.to_path_buf(), session.to_string()))
    }

    /// The person has looked: now it waits for its turn.
    fn seen(&self) {
        for one in WAITING.lock().unwrap_or_else(PoisonError::into_inner).iter_mut().filter(|(lock, session, _)| (lock, session) == (&self.0, &self.1)) {
            one.2 = Until::Turn;
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.lock().unwrap_or_else(PoisonError::into_inner).retain(|(lock, session, _)| (lock, session) != (&self.0, &self.1));
    }
}

/// Wait until no other film is being made on this computer. A wait holds a thread, and an agent asks
/// again when an answer is slow, so a session has one that waits: `place`, when it has waited for the
/// person before. The person's own are not counted.
fn turn(lock: &Path, session: Option<&str>, mut place: Option<Waiting>, job: &Job) -> Result<FileLock, Unmade> {
    if let Some(place) = &place {
        place.seen();
    }
    loop {
        stopped(job)?;
        if let Some(turn) = FileLock::try_take(lock)? {
            return Ok(turn);
        }
        if let (None, Some(session)) = (&place, session) {
            place = Some(Waiting::enter(lock, session, Until::Turn)?);
        }
        job.step(1, STEPS, "waiting for another film to finish");
        std::thread::sleep(LOOK);
    }
}

fn stopped(job: &Job) -> Result<(), Unmade> {
    if job.cancelled() { Err(Unmade::Stopped) } else { Ok(()) }
}

/// Remove the work folders of a film that is made and kept at `made`: the session's `folder`, which
/// the engine removes once it has looked at the film, and the app's own.
pub fn clean(root: &Path, env: &HashMap<String, String>, worktree: &Path, folder: &Path, made: &Path) -> Result<(), Unmade> {
    look(root, env)?.work_clean(folder, made, worktree)?;
    work::remove(root, worktree, folder);
    Ok(())
}

/// The film `id`, from its first frame to its line in the list.
fn film(order: &Order, engine: &Engine, tts: &Tts, films: &Films, id: &str, work: &Work, job: &Job) -> Result<Made, Unmade> {
    let words = work.read.words()?;
    let take = Take { storyboard: &work.storyboard, scratch: &work.scratch, out: &work.scratch, cwd: order.source.cwd(engine), tts };
    job.step(2, STEPS, "recording the script");
    let part = films.dir.join(format!("{id}.mp4.part"));
    let made = engine.render(&Take { out: &part, ..take }, order.draft, Some(job), &mut |percent| job.step(2, STEPS, format!("drawing the film, {percent}%"))).map_err(|failure| work.own_failure(failure))?;
    stopped(job)?;
    job.step(3, STEPS, "keeping the film");
    keep(&part, &films.film(id))?;
    if let Some(subtitles) = &made.srt {
        keep(subtitles, &films.subtitles(id))?;
    }
    let mut notes: Vec<String> = made.notes.into_iter().chain(work.own_warnings(made.warnings)).collect();

    // The film is good without a picture, and without a small copy: only a stop ends it here.
    let picture = films.dir.join(format!("{id}.part.png"));
    let drawn = engine.preview(&Take { out: &picture, ..take }, &[made.seconds / 2.0], Some(job)).map_err(|failure| work.own_failure(failure).into()).and_then(|_| keep(&picture, &films.picture(id)));
    beside(drawn, "No picture of it could be drawn", &mut notes)?;
    let subject = order.about.subject.clone().unwrap_or_else(|| Subject { kind: SubjectKind::Topic, reference: words.title.clone() });
    if subject.kind == SubjectKind::PullRequest && made.bytes > SMALL_OVER && !order.draft {
        let part = films.dir.join(format!("{id}-small.mp4.part"));
        let small = engine.render(&Take { out: &part, ..take }, true, Some(job), &mut |percent| job.step(3, STEPS, format!("making a small copy, {percent}%")));
        beside(small.map_err(|failure| work.own_failure(failure).into()).and_then(|_| keep(&part, &films.small(id))), "No small copy of it could be made", &mut notes)?;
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
        // One that was to be as long as it needs has a length now.
        length: about.length.filter(|length| !length.is_auto()).unwrap_or_else(|| Length::of(words.length.unwrap_or(made.seconds))),
        seconds: made.seconds,
        bytes: made.bytes,
        voice: made.backend,
        draft: order.draft,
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;
    use crate::video::films::Filter;
    use crate::video::stand_in::StandIn;
    use crate::video::storyboard;
    use crate::video::voice::{NotGemini, Reader, Voice, choose};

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

        fn storyboard(&self) -> PathBuf {
            self.scratch().join("storyboard.json")
        }

        fn source(&self) -> Source {
            Source { worktree: self.worktree(), storyboard: self.storyboard(), look: Some(self.worktree()) }
        }

        /// The app's folder for the storyboard.
        fn work(&self) -> PathBuf {
            work::folder(&self.root(), &self.worktree(), &self.scratch())
        }

        fn order(&self, about: About) -> Order {
            Order { root: self.root(), env: self.stand_in.env.clone(), source: self.source(), draft: false, voice: read_by(Tts::Silent), to_look: Tts::Silent, about, first_look: None }
        }

        fn preview(&self) -> Result<Preview, Unmade> {
            preview(&self.root(), &self.stand_in.env, &self.source(), &[], &Tts::System, None)
        }

        /// Render on another thread once a film of someone else's is being made, do `meanwhile`, then
        /// let it have its turn.
        fn render_after(self: &Arc<Self>, about: About, meanwhile: impl FnOnce()) -> Result<Made, Unmade> {
            let turn = FileLock::take(&self.root().join("show-me-how").join("render.lock")).unwrap();
            let job = Job::new();
            let made = std::thread::spawn({
                let (set, job) = (self.clone(), job.clone());
                move || render(&set.order(about), &job)
            });
            wait_for(&job, "waiting for another film to finish");
            meanwhile();
            drop(turn);
            made.join().unwrap()
        }

        /// The names in the films' folder, without the list and its lock.
        fn kept(&self) -> Vec<String> {
            names(&self.films().dir).into_iter().filter(|name| !name.starts_with("index.")).collect()
        }

        fn renders(&self) -> Vec<Value> {
            self.stand_in.calls().into_iter().map(|call| call["args"].clone()).filter(|args| args[1] == "render").collect()
        }
    }

    fn read_by(tts: Tts) -> Arc<Chooser> {
        Chooser::new(move || Voice { tts: tts.clone(), not_gemini: None })
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn wait_for(job: &Job, text: &str) {
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while job.progress().is_none_or(|p| p.text != text) {
            assert!(std::time::Instant::now() < until, "{:?}", job.progress());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn of_session(id: &str) -> About {
        About { session: Some(id.into()), ..About::default() }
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
        assert_eq!((made.path, made.replaced), (set.films().film(&film.id), vec![]));
        assert_eq!(job.progress().map(|p| (p.step, p.of, p.text)), Some((3, 3, "keeping the film".into())));

        let calls: Vec<Value> = set.stand_in.calls().into_iter().map(|call| call["args"].clone()).collect();
        let picture = calls.iter().find(|args| args[1] == "preview").unwrap().as_array().unwrap();
        assert_eq!(picture[picture.len() - 2..], [json!("--at"), json!("32.52")], "the middle of the film");
        assert!(calls.iter().any(|args| args[1] == "render" && args[8] == "--cwd" && args[9] == json!(set.worktree())), "{calls:?}");
        assert!(set.stand_in.calls().iter().all(|call| call["env"].get("GEMINI_API_KEY").is_none()));
    }

    /// Windows on ARM: nobody waits for the engine to hear that no film can be made.
    #[test]
    fn a_computer_without_an_ffmpeg_to_fetch_hears_it_first() {
        let (stand_in, root) = (StandIn::new(), tempfile::tempdir().unwrap());
        let ready = || ready_with(&|| engine::Ffmpeg::Nowhere, root.path(), &stand_in.env, true, None, &mut |text| panic!("{text}"));
        assert!(matches!(ready(), Err(Unmade::Other(why)) if why == ffmpeg_words()));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0, "nothing is fetched");
    }

    #[test]
    fn a_film_rendered_again_replaces_the_first() {
        let set = Set::new();
        let first = render(&set.order(About::default()), &Job::new()).unwrap().film;
        let second = render(&set.order(About::default()), &Job::new()).unwrap();
        assert_ne!(first.id, second.film.id);
        assert_eq!(second.replaced.into_iter().map(|film| film.id).collect::<Vec<_>>(), [first.id]);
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
        let start = |session: &str, job: &Arc<Job>| {
            let (set, job, about) = (set.clone(), job.clone(), of_session(session));
            std::thread::spawn(move || render(&set.order(about), &job))
        };
        let (second, third) = (Job::new(), Job::new());
        let (waits, stops) = (start("s1", &second), start("s2", &third));
        for job in [&second, &third] {
            wait_for(job, "waiting for another film to finish");
        }
        // Each wait holds a thread: a session has one, and may ask again once it is over.
        let refused = render(&set.order(of_session("s2")), &Job::new()).unwrap_err().to_string();
        assert_eq!(refused, "A film of this session waits for its turn already. Let that one finish, or stop it, then ask again.");
        third.cancel();
        assert!(matches!(stops.join().unwrap(), Err(Unmade::Stopped)));
        let again = Job::new();
        let stops = start("s2", &again);
        wait_for(&again, "waiting for another film to finish");
        again.cancel();
        assert!(matches!(stops.join().unwrap(), Err(Unmade::Stopped)));
        assert!(!waits.is_finished() && set.renders().is_empty());
        drop(turn);
        assert_eq!(waits.join().unwrap().unwrap().film.title, "The cache that lied");
    }

    /// "Show me the storyboard first": a render whose storyboard is before the person.
    struct Seen {
        look: Arc<FirstLook>,
        job: Arc<Job>,
        made: std::thread::JoinHandle<Result<Made, Unmade>>,
    }

    impl Set {
        fn show(self: &Arc<Self>, session: &str) -> Seen {
            let (look, job) = (FirstLook::new(), Job::new());
            let made = std::thread::spawn({
                let (set, look, job, about) = (self.clone(), look.clone(), job.clone(), of_session(session));
                move || render(&Order { first_look: Some(look), ..set.order(about) }, &job)
            });
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while look.waits().is_none() {
                assert!(std::time::Instant::now() < until, "{:?}", job.progress());
                std::thread::sleep(Duration::from_millis(20));
            }
            Seen { look, job, made }
        }
    }

    #[test]
    fn a_storyboard_that_is_shown_first_is_filmed_once_the_person_agrees() {
        let set = Arc::new(Set::new());
        let seen = set.show("s1");
        assert!(set.scratch().join("sheet.png").is_file() && set.renders().is_empty(), "its pictures are there, and nothing is recorded");
        assert_eq!(seen.job.progress().map(|p| (p.step, p.text)), Some((1, "waiting for the person to look at the storyboard".into())));
        // Another film can be made meanwhile, and this session cannot ask a second time.
        render(&set.order(of_session("s2")), &Job::new()).unwrap();
        let refused = |look: Option<Arc<FirstLook>>| render(&Order { first_look: look, ..set.order(of_session("s1")) }, &Job::new()).unwrap_err().to_string();
        assert!(refused(Some(FirstLook::new())).starts_with("The person has a storyboard of this session before them already."));
        // What the agent writes now is not what the person looks at: neither the storyboard, nor a
        // picture of another one.
        let looks_at = seen.look.waits().unwrap().sheet;
        let drawn = std::fs::read(&looks_at).unwrap();
        std::fs::write(set.storyboard(), r#"{"title":"Something else"}"#).unwrap();
        std::fs::write(set.scratch().join("sheet.png"), "something else").unwrap();
        assert!(looks_at.starts_with(set.work()) && std::fs::read(&looks_at).unwrap() == drawn && drawn != b"something else");
        // Its turn may be another's when they agree: then it waits as any other.
        let turn = FileLock::take(&set.root().join("show-me-how").join("render.lock")).unwrap();
        assert!(seen.look.say(Said::Render));
        wait_for(&seen.job, "waiting for another film to finish");
        assert!(refused(None).starts_with("A film of this session waits for its turn already."));
        drop(turn);
        assert_eq!(seen.made.join().unwrap().unwrap().film.title, "The cache that lied");
        assert_eq!(set.renders().len(), 2);
    }

    #[test]
    fn a_change_the_person_asks_for_ends_the_render_with_their_words() {
        let set = Arc::new(Set::new());
        let seen = set.show("s1");
        assert!(seen.look.say(Said::Change("make the ending shorter".into())));
        let ended = seen.made.join().unwrap();
        assert!(matches!(&ended, Err(Unmade::Asked(words)) if words == "make the ending shorter"), "{ended:?}");
        assert!(set.renders().is_empty() && set.kept().is_empty());
        assert_eq!(names(&set.work()), ["voice"], "its copy of the storyboard is gone");
        // The agent tries again, and the person sees the new one.
        let again = set.show("s1");
        again.look.say(Said::Render);
        assert!(again.made.join().unwrap().is_ok());
    }

    #[test]
    fn a_render_that_waits_for_the_person_can_be_stopped() {
        let set = Arc::new(Set::new());
        let seen = set.show("s1");
        seen.job.cancel();
        assert!(matches!(seen.made.join().unwrap(), Err(Unmade::Stopped)));
        assert!(!seen.look.say(Said::Render), "nobody listens any more");
        assert!(set.renders().is_empty());
        assert!(render(&set.order(of_session("s1")), &Job::new()).is_ok(), "the session's place is free");
    }

    /// The person looks for as long as they like, and another film may be made first. The project may
    /// be told to stay on this computer meanwhile, or the key be taken away.
    #[test]
    fn who_reads_a_film_is_settled_after_all_the_waiting() {
        let set = Arc::new(Set::new());
        let (look, job) = (FirstLook::new(), Job::new());
        let (stays, asked) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(0)));
        let voice = Chooser::new({
            let (stays, asked) = (stays.clone(), asked.clone());
            move || {
                *asked.lock().unwrap() += 1;
                choose(None, Reader::Gemini, Some("AIza-the-persons-own".into()), *stays.lock().unwrap())
            }
        });
        let made = std::thread::spawn({
            let (set, look, job, voice) = (set.clone(), look.clone(), job.clone(), voice.clone());
            move || render(&Order { first_look: Some(look), voice, to_look: Tts::System, ..set.order(of_session("s1")) }, &job)
        });
        while look.waits().is_none() {
            assert!(!made.is_finished());
            std::thread::sleep(Duration::from_millis(20));
        }
        let turn = FileLock::take(&set.root().join("show-me-how").join("render.lock")).unwrap();
        assert!(look.say(Said::Render));
        wait_for(&job, "waiting for another film to finish");
        assert!(voice.chosen().is_none() && *asked.lock().unwrap() == 0);
        *stays.lock().unwrap() = true;
        drop(turn);
        made.join().unwrap().unwrap();
        assert!(set.stand_in.calls().iter().all(|call| call["env"].get("GEMINI_API_KEY").is_none()));
        assert_eq!((voice.chosen().unwrap().not_gemini, *asked.lock().unwrap()), (Some(NotGemini::StaysHere), 1));
    }

    /// The engine works in the app's folder: the session's gets the contact sheet and nothing else,
    /// and what the engine recorded is there for the next film of the same storyboard.
    #[test]
    fn the_engine_works_in_the_apps_folder() {
        let set = Set::new();
        std::fs::create_dir(set.scratch().join("art")).unwrap();
        for picture in ["cache.png", "art/shelf.webp"] {
            std::fs::write(set.scratch().join(picture), picture).unwrap();
        }
        let text = r#"{"title":"T","sets":{"k":{"props":{"p":{"is":"image","src":"./cache.png"}}}},"scenes":[{"beats":[{"do":[{"act":"set","who":"p","src":"art\\shelf.webp"}]}],"props":{"q":{"is":"image","src":"gone.png"}}}]}"#;
        std::fs::write(set.storyboard(), text).unwrap();
        assert_eq!(set.preview().unwrap().out, set.scratch().join("sheet.png"));
        render(&set.order(About::default()), &Job::new()).unwrap();
        assert_eq!(names(&set.scratch()), ["art", "cache.png", "sheet.png", "storyboard.json"]);
        let calls: Vec<Value> = set.stand_in.calls().into_iter().filter(|call| call["read"].is_object()).collect();
        assert_eq!(calls.len(), 3);
        for call in calls {
            assert_eq!(call["read"], json!({ "text": text, "beside": ["art/shelf.webp", "cache.png", "storyboard.json"] }));
            let args: Vec<PathBuf> = call["args"].as_array().unwrap().iter().map(|arg| arg.as_str().unwrap().into()).collect();
            assert!(args[3].starts_with(set.work()) && args[5] == set.work(), "{args:?}");
        }
        // The copies went with each call; the recordings are the same folder's each time.
        assert_eq!(names(&set.work()), ["voice"]);
        assert_eq!(names(&set.root().join("show-me-how").join("work")).len(), 1);
    }

    #[test]
    fn a_storyboard_is_read_when_it_is_the_films_turn_and_no_more() {
        let set = Arc::new(Set::new());
        let made = set.render_after(About::default(), || std::fs::write(set.storyboard(), r#"{"title":"The cache that told the truth"}"#).unwrap()).unwrap();
        assert_eq!(made.film.title, "The cache that told the truth");
        // It is changed while the film is drawn: the picture is of the film that was made.
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "made": "a film", "stdout": rendered(9), "sleep": 2 }]));
        let changer = std::thread::spawn({
            let set = set.clone();
            move || {
                while set.renders().len() < 2 {
                    std::thread::sleep(Duration::from_millis(20));
                }
                std::fs::write(set.storyboard(), r#"{"title":"Something else"}"#).unwrap();
            }
        });
        let made = render(&set.order(About::default()), &Job::new()).unwrap();
        changer.join().unwrap();
        assert_eq!(made.film.title, "The cache that told the truth");
        let read = set.stand_in.calls().into_iter().rev().find(|call| call["args"][1] == "preview").unwrap()["read"]["text"].clone();
        assert_eq!(read, json!(r#"{"title":"The cache that told the truth"}"#));
    }

    /// Between the look at the path and the film's turn there can be minutes, in which the session
    /// writes its folder.
    #[test]
    fn a_folder_that_became_a_link_while_the_film_waited_is_not_read() {
        let set = Arc::new(Set::new());
        let outside = set.home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("storyboard.json"), r#"{"title":"The person's own file"}"#).unwrap();
        let made = set.render_after(About::default(), || {
            std::fs::rename(set.scratch(), set.home.path().join("aside")).unwrap();
            storyboard::tests::link(&set.scratch(), &outside);
        });
        assert!(made.unwrap_err().to_string().contains("is not a plain file of its own folder"));
        assert!(set.renders().is_empty() && names(&outside) == ["storyboard.json"]);
    }

    /// Nothing the session puts where the engine used to write leads it to another file.
    #[test]
    fn what_a_session_plants_beside_its_storyboard_is_never_written_through() {
        let set = Set::new();
        let outside = set.home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("notes.txt"), "the person's").unwrap();
        storyboard::tests::link(&set.scratch().join("voice"), &outside);
        std::fs::hard_link(outside.join("notes.txt"), set.scratch().join("sheet.png")).unwrap();
        set.preview().unwrap();
        render(&set.order(About::default()), &Job::new()).unwrap();
        assert_eq!(names(&outside), ["notes.txt"]);
        assert_eq!(std::fs::read_to_string(outside.join("notes.txt")).unwrap(), "the person's");
        assert_eq!(std::fs::read_to_string(set.scratch().join("sheet.png")).unwrap(), "made by the stand-in\n");
        // A folder's link in the sheet's place is not written through either.
        std::fs::remove_file(set.scratch().join("sheet.png")).unwrap();
        storyboard::tests::link(&set.scratch().join("sheet.png"), &outside);
        let _ = set.preview();
        assert_eq!(names(&outside), ["notes.txt"]);
    }

    #[test]
    fn a_stopped_render_leaves_no_file() {
        let set = Set::new();
        let kept = render(&set.order(About { request: "an earlier one".into(), ..About::default() }), &Job::new()).unwrap().film;
        // What the stopped engine leaves, and files of the session's that only look like it.
        for name in ["movie-4711.mp4", "mix-4711.wav"] {
            std::fs::write(set.work().join(name), "x").unwrap();
            std::fs::write(set.scratch().join(name), "x").unwrap();
        }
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
        assert_eq!(names(&set.work()), ["voice"], "the recordings are kept for the next try");
        assert_eq!(names(&set.scratch()), ["mix-4711.wav", "movie-4711.mp4", "storyboard.json"], "the session's own folder is its own");
    }

    /// The film has its final name before its picture is drawn and it is filed: a Glasscode that is
    /// closed in between must not leave it for ever.
    #[test]
    fn a_film_that_was_never_filed_is_removed_by_the_next_render() {
        let set = Arc::new(Set::new());
        set.stand_in.answers(json!([{ "args": ["video.mjs", "preview"], "sleep": 120 }]));
        let job = Job::new();
        let made = std::thread::spawn({
            let (set, job) = (set.clone(), job.clone());
            move || render(&set.order(About::default()), &job)
        });
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while !set.kept().iter().any(|name| name.ends_with(".mp4")) {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        }
        // The folder as it is now, in another Glasscode that starts after this one was closed.
        let later = Set::new();
        std::fs::create_dir_all(&later.films().dir).unwrap();
        for name in names(&set.films().dir).iter().filter(|name| *name != "index.lock") {
            std::fs::copy(set.films().dir.join(name), later.films().dir.join(name)).unwrap();
        }
        job.cancel();
        assert!(matches!(made.join().unwrap(), Err(Unmade::Stopped)));
        assert_eq!((set.kept(), later.kept().len()), (vec![], 1));
        let film = render(&later.order(About::default()), &Job::new()).unwrap().film;
        assert_eq!(later.kept(), [format!("{}.mp4", film.id), format!("{}.png", film.id)]);
    }

    /// A lesson of three minutes: nothing tells its agent to cut it to a cartoon of one, and the list
    /// has the length it came to, in a word that an earlier Glasscode knows.
    #[test]
    fn a_film_as_long_as_it_needs_is_not_called_too_long() {
        let set = Set::new();
        let too_long = "length: 270 spoken words make about 180 seconds; a cartoon that long loses people. Aim for 90-100 words";
        let heard = |length: u32| {
            std::fs::write(set.storyboard(), json!({ "title": "Two ways to draw a line", "length": length }).to_string()).unwrap();
            let line = json!({ "ok": true, "errors": [], "out": "made", "seconds": 180, "bytes": 1, "backend": "silent", "warnings": [too_long, "scenes[1]: 6 beats on one set"] }).to_string();
            set.stand_in.answers(json!([{ "args": ["video.mjs", "lint"], "stdout": line }, { "args": ["video.mjs"], "made": "a sheet or a film", "stdout": line }]));
            let linted = lint(&set.root(), &set.stand_in.env, &set.source(), &Tts::System).unwrap().warnings;
            let drawn = set.preview().unwrap().warnings;
            let made = render(&set.order(About { length: Some(Length::Auto), ..About::default() }), &Job::new()).unwrap();
            assert_eq!((&linted, &drawn), (&drawn, &made.notes));
            (linted.len(), made.film.length)
        };
        assert_eq!(heard(180), (1, Length::Long), "only what is wrong with it");
        assert_eq!(heard(60), (2, Length::Standard), "three times as long as it says itself");
    }

    #[test]
    fn a_strangers_look_is_not_used() {
        let home = tempfile::tempdir().unwrap();
        let [mine, theirs, shop] = ["mine", "theirs", "shop"].map(|name| home.path().join(name));
        for dir in [&mine, &theirs, &shop] {
            std::fs::create_dir(dir).unwrap();
        }
        let stranger = |worktree: &Path, checkout: Option<&PathBuf>| Stranger { worktree: worktree.into(), checkout: checkout.cloned() };
        let known = |sessions: Vec<Stranger>| Strangers { sessions, trusted: Vec::new() };
        let strangers = known(vec![stranger(&theirs, Some(&shop))]);
        assert_eq!(look_from(&mine, &strangers), Some(mine));
        assert_eq!(look_from(&theirs, &strangers), Some(shop.clone()));
        assert_eq!(look_from(&theirs.join("a-submodule"), &strangers), Some(shop.clone()));
        // No checkout, or the stranger's branch is checked out in it.
        assert_eq!(look_from(&theirs, &known(vec![stranger(&theirs, None)])), None);
        assert_eq!(look_from(&theirs, &known(vec![stranger(&theirs, Some(&shop)), stranger(&shop, Some(&shop))])), None);
        assert_eq!(look_from(&shop, &known(vec![stranger(&shop, Some(&shop))])), None);

        // Then the engine's own look, in each of its commands.
        let set = Set::new();
        let source = Source { look: None, ..set.source() };
        lint(&set.root(), &set.stand_in.env, &source, &Tts::System).unwrap();
        preview(&set.root(), &set.stand_in.env, &source, &[], &Tts::System, None).unwrap();
        render(&Order { source, ..set.order(About::default()) }, &Job::new()).unwrap();
        let engine = set.root().join("show-me-how").join("engine");
        let looks: Vec<Value> = set.stand_in.calls().into_iter().filter(|call| call["read"].is_object()).map(|call| {
            let args = call["args"].as_array().unwrap().clone();
            args[args.iter().position(|arg| arg == "--cwd").unwrap() + 1].clone()
        }).collect();
        assert_eq!(looks, vec![json!(engine); 4]);
    }

    /// The quarantined session that made it may be closed: the author is as strange as before.
    #[test]
    fn a_pull_requests_checkout_is_a_strangers_until_its_author_is_known() {
        let scratch = crate::memstore::tests_support::Scratch::new();
        let shop = scratch.at("shop");
        std::fs::create_dir(&shop).unwrap();
        scratch.git(&shop, &["init", "-q", "-b", "main"]);
        scratch.git(&shop, &["commit", "-q", "--allow-empty", "-m", "Start"]);
        let worktree = |place: PathBuf, branch: &str| {
            scratch.git(&shop, &["worktree", "add", "-q", "-B", branch, place.to_str().unwrap()]);
            place
        };
        let nobody = Strangers::default();
        assert_eq!(look_from(&shop, &nobody), Some(shop.clone()));
        let own = worktree(scratch.at("own"), "review/the-cache");
        assert_eq!(look_from(&own, &nobody), Some(own.clone()));
        let made_here = crate::paths::worktrees_dir().join("shop");
        for (n, branch) in ["review/7", "video/7", "pr/7"].into_iter().enumerate() {
            let theirs = worktree(scratch.at(&format!("theirs-{n}")), branch);
            let look = |strangers: &Strangers| look_from(&theirs, strangers).map(|look| look.canonicalize().unwrap());
            assert_eq!(look(&nobody), Some(shop.canonicalize().unwrap()), "{branch}");
            assert_eq!(look(&Strangers { trusted: vec![theirs.clone()], ..Strangers::default() }), Some(theirs.canonicalize().unwrap()));
        }
        // Someone switched it to another branch.
        let moved = worktree(made_here.join("video-8-2"), "a-look");
        assert_ne!(look_from(&moved, &nobody), Some(moved.clone()));
        // It is checked out in the project's own folder.
        scratch.git(&shop, &["checkout", "-q", "-b", "pr/9"]);
        assert_eq!(look_from(&shop, &nobody), None);
    }

    #[test]
    fn whose_worktree_it_is_comes_from_the_sessions_origins() {
        let _scratch = crate::memstore::tests_support::Scratch::new();
        let session = |id: &str, more: Value| -> Session {
            let mut session = json!({ "id": id, "project_id": "p", "worktree": format!("/wt/{id}"), "branch": "b", "title": id, "agent": "claude", "created_at": 1 });
            session.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            serde_json::from_value(session).unwrap()
        };
        let film = |kind: &str| json!({ "film": { "folder": "a-video", "subject": { "kind": kind, "reference": "acme/shop#7" } } });
        let review = json!({ "review": { "repo": "acme/shop", "number": 7 } });
        let state = State {
            sessions: vec![session("plain", json!({})), session("theirs", review.clone()), session("known", review), session("filmed", film("pull_request")), session("topic", film("topic"))],
            ..State::default()
        };
        crate::gate::mark_session("theirs", SessionOrigin::Quarantine, "untrusted:x").unwrap();
        let strangers = Strangers::of(&state, &crate::gate::load()).unwrap();
        assert_eq!(strangers, Strangers { sessions: vec![Stranger { worktree: "/wt/theirs".into(), checkout: None }], trusted: vec!["/wt/known".into(), "/wt/filmed".into()] });

        // Its file cannot be read: nobody knows whose worktree is a stranger's, also after a session
        // was marked, which starts a list with only that one.
        std::fs::write(SessionOrigins::path(), "{ not json").unwrap();
        let mut damaged = crate::gate::load();
        assert!(Strangers::of(&state, &damaged).unwrap_err().starts_with("Glasscode could not read which sessions work with a stranger's text ("));
        damaged.origins.get_or_insert_with(Default::default).mark("new", SessionOrigin::Automation, "s-1", 1);
        assert!(Strangers::of(&state, &damaged).is_err());
        assert!(Strangers::of(&state, &Authority::default()).is_err(), "before it was read at all");
    }

    #[test]
    fn the_work_folders_go_when_the_film_is_done_with() {
        let set = Set::new();
        let made = render(&set.order(About::default()), &Job::new()).unwrap();
        assert!(set.work().is_dir());
        // The engine looks at the film first, and refuses while there is none.
        assert!(clean(&set.root(), &set.stand_in.env, &set.worktree(), &set.scratch(), &set.home.path().join("none.mp4")).is_err());
        assert!(set.work().is_dir());
        clean(&set.root(), &set.stand_in.env, &set.worktree(), &set.scratch(), &made.path).unwrap();
        assert!(!set.work().exists());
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
        let drawn = preview(&set.root(), &set.stand_in.env, &set.source(), &[3.2, 7.0], &Tts::System, None).unwrap();
        assert_eq!((drawn.out, drawn.times), (set.scratch().join("sheet.png"), vec![3.2, 7.0]));
        assert!(set.scratch().join("sheet.png").is_file());
        // The engine names the copy it was given; its words are about the session's folder.
        let refused = json!({ "ok": false, "errors": ["x"], "warnings": [] }).to_string();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "preview"], "stdout": refused }]));
        assert!(matches!(set.preview(), Err(Unmade::Engine(Failure::Storyboard { errors, .. })) if errors == ["x"]));
        let work = Work::begin(&set.root(), &set.worktree(), &set.storyboard(), true).unwrap();
        let said = format!("image \"gone.png\" not found (looked in {})", work.storyboard.parent().unwrap().display());
        assert_eq!(work.own_failure(Failure::Refused(said)), Failure::Refused(format!("image \"gone.png\" not found (looked in {})", set.scratch().display())));
    }

    #[test]
    fn the_pictures_to_draw_are_named_by_their_seconds() {
        assert_eq!(seconds(None), Ok(vec![]));
        assert_eq!(seconds(Some("3.2, 7")), Ok(vec![3.2, 7.0]));
        for wrong in ["", "soon", "3,,4", "-1", "NaN", "inf"] {
            assert_eq!(seconds(Some(wrong)), Err(format!("--at takes seconds, such as 3.2,7 (not {wrong}).")));
        }
    }

    /// The key goes with the film Gemini reads, and nowhere else: a look at the same storyboard has
    /// none, no other voice has one, and what the narrator says of it is not passed on.
    #[test]
    fn only_a_film_that_gemini_reads_gets_the_key() {
        use crate::video::answers;

        const KEY: &str = "AIza-the-persons-own";
        let set = Set::new();
        let keys = || -> Vec<(String, Value)> { set.stand_in.calls().iter().map(|call| (call["args"][1].as_str().unwrap_or("--version").to_string(), call["env"]["GEMINI_API_KEY"].clone())).collect() };
        let order = |reader: Reader, stays_here: bool| Order { voice: read_by(choose(Some(reader), Reader::Gemini, Some(KEY.into()), stays_here).tts), ..set.order(About::default()) };

        lint(&set.root(), &set.stand_in.env, &set.source(), &Reader::Gemini.to_look()).unwrap();
        preview(&set.root(), &set.stand_in.env, &set.source(), &[], &Reader::Gemini.to_look(), None).unwrap();
        render(&order(Reader::System, false), &Job::new()).unwrap();
        render(&order(Reader::None, false), &Job::new()).unwrap();
        render(&order(Reader::Gemini, true), &Job::new()).unwrap();
        assert!(keys().iter().all(|(_, key)| key.is_null()), "{:?}", keys());
        let before = keys().len();
        render(&order(Reader::Gemini, false), &Job::new()).unwrap();
        // The film, and the picture of what was recorded for it.
        let given: Vec<(String, Value)> = keys().split_off(before).into_iter().filter(|(_, key)| !key.is_null()).collect();
        assert_eq!(given, [("render".to_string(), json!(KEY)), ("preview".to_string(), json!(KEY))]);

        let says = format!("HTTP 400: {KEY} is not valid");
        let answer = json!({ "ok": false, "stderr": says, "failed": [{ "text": "Hello.", "stderr": says }] }).to_string();
        set.stand_in.answers(json!([{ "args": ["video.mjs", "render"], "stdout": answer }]));
        let (voice, job) = (choose(None, Reader::Gemini, Some(KEY.into()), false), Job::new());
        let reply = answers::render(&set.films(), render(&Order { voice: read_by(voice.tts.clone()), ..set.order(About::default()) }, &job), Some(&voice), &job);
        let told = format!("{reply:?} {}", serde_json::to_string(&reply).unwrap());
        assert!(told.contains("the narrator could not record it (HTTP 400: (the key) is not valid)") && told.contains("try_voice") && !told.contains(KEY), "{told}");
        assert!(!format!("{voice:?} {:?}", job.progress()).contains(KEY));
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

        say(&answers::check(&root, &env, false));
        assert!(!went_well(&answers::guide(&root, &env)), "nothing is fetched to look");
        // The first sheet fetches the engine. An empty storyboard is refused, in the engine's words.
        let source = Source { worktree: worktree.clone(), storyboard: storyboard.clone(), look: Some(worktree.clone()) };
        let refused = preview(&root, &env, &source, &[], &Tts::System, None);
        assert!(matches!(refused, Err(Unmade::Engine(Failure::Storyboard { .. }))), "{refused:?}");
        say(&answers::lint(&root, &env, &source, &Tts::System));
        let example = root.join("show-me-how/engine/skills/video/references/example.storyboard.json");
        std::fs::copy(&example, &storyboard).unwrap();
        say(&answers::lint(&root, &env, &source, &Tts::System));
        assert!(went_well(&answers::guide(&root, &env)));
        let sheet = preview(&root, &env, &source, &[], &Tts::System, None);
        assert!(scratch.join(storyboard::SHEET).is_file());
        say(&answers::preview(sheet, None));

        let films = Films::at(&root);
        let work = work::folder(&root, &worktree, &scratch);
        let voice = crate::video::voice::Voice { tts: Tts::Silent, not_gemini: None };
        let order = |env: &HashMap<String, String>| Order { root: root.clone(), env: env.clone(), source: source.clone(), draft: true, voice: read_by(voice.tts.clone()), to_look: Tts::Silent, first_look: None, about: About { project: Some("shop".into()), ..About::default() } };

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
        say(&answers::render(&films, stopped, Some(&voice), &job));
        eprintln!("after the stop: {:?}, {:?} and {:?}", names(&films.dir), names(&work), names(&scratch));
        assert!(films.list(&Filter::default()).unwrap().is_empty());
        assert!(!names(&films.dir).iter().any(|name| name.contains(".mp4") || name.contains(".png")));
        assert_eq!(names(&work), ["voice"]);
        let recordings = names(&work.join("voice"));
        assert!(!recordings.is_empty());

        // Made, then made again: the second takes the place of the first.
        let first = render(&order(&env), &Job::new()).unwrap();
        let job = Job::new();
        let second = render(&order(&env), &job);
        let film = second.as_ref().unwrap().film.clone();
        say(&answers::render(&films, second, Some(&voice), &job));
        say(&answers::list(&films, &Filter::default(), |_| true, |id| Some(id.to_uppercase())));
        eprintln!("kept: {:?}", names(&films.dir));
        assert_eq!(films.list(&Filter::default()).unwrap(), std::slice::from_ref(&film));
        assert_eq!(std::fs::metadata(films.film(&film.id)).unwrap().len(), film.bytes);
        assert!(std::fs::read(films.picture(&film.id)).unwrap().starts_with(b"\x89PNG"));
        assert!(!names(&films.dir).iter().any(|name| name.contains("part") || name.contains(&first.film.id)));
        // The engine left the session's folder alone, and used what it had recorded before.
        assert_eq!(names(&scratch), [storyboard::SHEET, "storyboard.json"]);
        assert_eq!((names(&work), names(&work.join("voice"))), (vec!["voice".to_string()], recordings));
        assert_eq!(names(&worktree), [storyboard::FOLDER]);

        // A picture beside the storyboard is in the film; one that is missing is named where it belongs.
        std::fs::copy(films.picture(&film.id), scratch.join("shelf.png")).unwrap();
        let mut value: Value = serde_json::from_slice(&std::fs::read(&storyboard).unwrap()).unwrap();
        value["scenes"][0]["props"]["shelf"] = json!({ "is": "image", "src": "./shelf.png", "x": 0.5 });
        std::fs::write(&storyboard, value.to_string()).unwrap();
        let drawn = preview(&root, &env, &source, &[1.0], &Tts::System, None);
        say(&answers::preview(drawn, None));
        std::fs::remove_file(scratch.join("shelf.png")).unwrap();
        let missing = preview(&root, &env, &source, &[1.0], &Tts::System, None).unwrap_err().to_string();
        eprintln!("without its picture: {missing}");
        assert!(missing.contains(&*scratch.to_string_lossy()) && !missing.contains("take-"), "{missing}");
        say(&answers::check(&root, &env, false));
    }
}
