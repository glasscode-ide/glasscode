//! What the Show me how tab says (docs/show-me-how-design.md, 6.1): what a film can be about from
//! where the tab was opened, how it is asked for, and how far the one in hand is. The app gathers
//! the facts and draws; what can be settled without a window is settled here, where it is tested.
//!
//! [`Needs::look`], [`kept`] and [`earlier`] read the disk and start programs: call them from a
//! background task.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use super::films::{Film, Films, Filter, Length, Part};
use super::shelf::{self, Shelved};
use super::start::Left;
use super::voice::{Narrator, Reader};
use super::{answers, engine, make, storyboard};
use crate::ops::job::Progress;

// ----- what it is about --------------------------------------------------------------------------

/// What the film explains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Explain {
    /// The session the tab was opened from.
    Session,
    /// What that session did since the person last looked at it.
    CatchUp,
    /// The work in a worktree that no agent's session did.
    Branch,
    PullRequest,
    /// What the person says.
    Topic,
}

impl Explain {
    /// What can be explained from where the tab was opened: `session` when an agent works there,
    /// `missed` when it went on while the person was away, `pull_request` when its branch has one.
    /// The first is what the tab opens on.
    pub fn choices(session: bool, missed: bool, pull_request: bool) -> Vec<Explain> {
        let here = if session { Explain::Session } else { Explain::Branch };
        [Some(here), (session && missed).then_some(Explain::CatchUp), pull_request.then_some(Explain::PullRequest), Some(Explain::Topic)].into_iter().flatten().collect()
    }

    /// The choice that is lit: the one that was made while it is there, else the first. The session
    /// may be closed, and the pull request merged, while the tab is open.
    pub fn lit(self, choices: &[Explain]) -> Explain {
        if choices.contains(&self) { self } else { choices.first().copied().unwrap_or(Explain::Topic) }
    }

    /// Its name on a button.
    pub fn label(self) -> &'static str {
        match self {
            Explain::Session => "This session",
            Explain::CatchUp => "What I missed",
            Explain::Branch => "This branch",
            Explain::PullRequest => "This pull request",
            Explain::Topic => "A topic",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Explain::Session => "session",
            Explain::CatchUp => "catch-up",
            Explain::Branch => "branch",
            Explain::PullRequest => "pull-request",
            Explain::Topic => "topic",
        }
    }

    /// What the empty field says.
    pub fn hint(self) -> &'static str {
        match self {
            Explain::Topic => "What do you want explained? For example: how does the cache know when to forget?",
            _ => "Anything it should be about in particular? You can leave this empty.",
        }
    }
}

/// A film as the tab asks for it.
#[derive(Clone, Copy, Debug)]
pub struct Asking<'a> {
    pub explain: Explain,
    /// What the person typed.
    pub words: &'a str,
    /// "This session".
    pub session: Option<&'a str>,
    /// "What I missed": when the person last saw that session, in milliseconds since 1970.
    pub since_ms: Option<u64>,
    /// "This pull request".
    pub pull_request: Option<u64>,
    /// The project's id.
    pub project: &'a str,
    pub length: Length,
    pub narrator: Narrator,
    /// None: whoever reads films by default when it is made.
    pub voice: Option<Reader>,
    /// "claude" or "codex".
    pub agent: &'a str,
    /// "Show me the storyboard first".
    pub storyboard_first: bool,
}

impl<'a> Asking<'a> {
    /// The arguments of `video.make`, or what is still to be said.
    pub fn arguments(&self) -> Result<Value, &'static str> {
        let words = self.words.trim();
        let mut arguments = json!({ "project": self.project, "agent": self.agent, "length": self.length.key(), "tone": self.narrator.key(), "storyboard_first": self.storyboard_first });
        match (self.explain, self.session, self.pull_request) {
            (Explain::Session, Some(session), _) => arguments["session"] = json!(session),
            (Explain::CatchUp, Some(session), _) => {
                let Some(since) = self.since_ms else { return Err("You have seen all of that session. Pick something else to explain.") };
                arguments["session"] = json!(session);
                arguments["since"] = json!(since.to_string());
            }
            (Explain::Session | Explain::CatchUp, None, _) => return Err("That session is closed. Pick something else to explain."),
            (Explain::PullRequest, _, Some(number)) => arguments["pr"] = json!(number),
            (Explain::PullRequest, _, None) => return Err("This branch has no pull request any more. Pick something else to explain."),
            (Explain::Topic, ..) if words.is_empty() => return Err("Say what the film should explain."),
            (Explain::Topic | Explain::Branch, ..) => {}
        }
        if !words.is_empty() {
            arguments["topic"] = json!(words);
        }
        if let Some(voice) = self.voice {
            arguments["voice"] = json!(voice.key());
        }
        Ok(arguments)
    }

    /// The session a topic is asked in, whose work may be what it is about (`start::Matter::Topic`).
    /// The other films name what they are about.
    pub fn asked_in(&self) -> Option<&'a str> {
        self.session.filter(|_| self.explain == Explain::Topic)
    }
}

// ----- how far it is -----------------------------------------------------------------------------

/// What the agent of the film session does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Works,
    /// It waits for the person.
    Asks,
    /// Its turn is over.
    Rests,
    /// It does not run.
    Ended,
}

/// What the app knows of the film in hand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    /// Make was pressed and there is no film session yet; what its job said last.
    pub starting: Option<Option<&'a Progress>>,
    /// Why the last Make started none.
    pub not_started: Option<&'a str>,
    /// A film session was started, now or before.
    pub begun: bool,
    /// Its agent; None once the session is closed.
    pub agent: Option<Agent>,
    /// Its contact sheet was drawn, after the last film if there is one.
    pub sheet: bool,
    /// The render draws the pictures that the person is to look at before it goes on.
    pub draws_first: bool,
    /// The render waits for the person to look at the storyboard.
    pub your_turn: bool,
    /// Its film is being made; what the job said last.
    pub making: Option<Option<&'a Progress>>,
    /// Why the last try made no film, and whether this computer's voice may still make it.
    pub failed: Option<(&'a str, bool)>,
    /// There is a film, and it is whole: a walkthrough has all its chapters.
    pub film: bool,
    /// The chapters there are, of a walkthrough that is not whole.
    pub chapters: Option<Part>,
    /// The person asked for a change that is not in a film yet.
    pub changing: bool,
}

/// How far the film in hand is.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// None was asked for.
    Nothing,
    /// Node.js, the engine, ffmpeg and the brief.
    SettingUp(Option<Progress>),
    NotStarted(String),
    Writing,
    /// The agent waits for the person.
    Asks,
    /// The contact sheet is there; the agent looks at it.
    Looking,
    /// The render draws the storyboard's pictures for the person, who looks at them next.
    Drawing(Option<Progress>),
    /// The storyboard is there and nothing is recorded: the person looks at it.
    YourTurn,
    /// Recorded and drawn.
    Making(Option<Progress>),
    Ready,
    Changing,
    Failed { why: String, try_system: bool },
    /// No film, and nobody works on one.
    Stopped(String),
}

/// The steps of a film that goes well: setting up, the storyboard, its pictures, the film.
pub const STEPS: u32 = 4;

impl Stage {
    pub fn of(facts: &Facts) -> Stage {
        if let Some(progress) = facts.starting {
            return Stage::SettingUp(progress.cloned());
        }
        if facts.your_turn {
            return Stage::YourTurn;
        }
        if let Some(progress) = facts.making {
            let progress = progress.cloned();
            return if facts.draws_first { Stage::Drawing(progress) } else { Stage::Making(progress) };
        }
        // Its agent works again, on what the person said since, or asks what they meant.
        match facts.agent {
            Some(Agent::Works) if facts.changing => return Stage::Changing,
            Some(Agent::Asks) if facts.changing => return Stage::Asks,
            _ => {}
        }
        if let Some((why, try_system)) = facts.failed {
            return Stage::Failed { why: why.into(), try_system };
        }
        if facts.film {
            return Stage::Ready;
        }
        if let Some(why) = facts.not_started {
            return Stage::NotStarted(why.into());
        }
        if !facts.begun {
            return Stage::Nothing;
        }
        match facts.agent {
            Some(Agent::Asks) => Stage::Asks,
            Some(Agent::Works) if facts.sheet => Stage::Looking,
            Some(Agent::Works) => Stage::Writing,
            left => {
                let ended = match left {
                    Some(Agent::Ended) => "ended",
                    None => "was closed",
                    _ => "stopped",
                };
                Stage::Stopped(match facts.chapters {
                    Some(there) => format!("Its session {ended} before all chapters were there: it made {} of {}.", there.number, there.of),
                    None => format!("Its session {ended} before there was a film."),
                })
            }
        }
    }

    /// Whether somebody works on it now.
    pub fn goes_on(&self) -> bool {
        matches!(self, Stage::SettingUp(_) | Stage::Writing | Stage::Asks | Stage::Looking | Stage::Drawing(_) | Stage::YourTurn | Stage::Making(_) | Stage::Changing)
    }

    /// What the tab says of it. Nothing for a film that is there: its title says it.
    pub fn words(&self) -> String {
        let said = |progress: &Option<Progress>, before: &str| progress.as_ref().map_or(before.to_string(), |progress| capital(&progress.text));
        match self {
            Stage::Nothing | Stage::Ready => String::new(),
            Stage::SettingUp(progress) => said(progress, "Getting ready…"),
            Stage::Writing => "Writing the storyboard…".into(),
            Stage::Asks => "Its session has a question for you.".into(),
            Stage::Looking => "Checking its pictures…".into(),
            Stage::Drawing(progress) => said(progress, "Drawing its pictures…"),
            Stage::YourTurn => "Here is the storyboard. Nothing is recorded until you agree.".into(),
            Stage::Making(progress) => said(progress, "Making the film…"),
            Stage::Changing => "Changing the film…".into(),
            Stage::NotStarted(why) | Stage::Failed { why, .. } | Stage::Stopped(why) => why.clone(),
        }
    }

    /// [`Stage::words`] with the chapter that is in the making: "Chapter 2 of 3 · Drawing the film,
    /// 41%".
    pub fn words_of(&self, chapter: Option<Part>) -> String {
        match chapter.filter(|_| matches!(self, Stage::Writing | Stage::Looking | Stage::Drawing(_) | Stage::YourTurn | Stage::Making(_) | Stage::Failed { .. })) {
            Some(part) => format!("{} · {}", capital(&part.words()), self.words()),
            None => self.words(),
        }
    }

    /// Which of the [`STEPS`] it is at.
    pub fn step(&self) -> Option<u32> {
        match self {
            Stage::SettingUp(_) => Some(1),
            Stage::Writing => Some(2),
            Stage::Looking | Stage::Drawing(_) | Stage::YourTurn => Some(3),
            Stage::Making(_) => Some(4),
            _ => None,
        }
    }

    /// How full the meter is, for what says how far it is.
    pub fn meter(&self) -> Option<f32> {
        match self {
            Stage::SettingUp(progress) => Some(progress.as_ref().map_or(0., done)),
            // Drawing is nearly all of it, so the meter shows the part of it that the words say.
            Stage::Making(progress) => Some(progress.as_ref().map_or(0., |progress| part(progress).unwrap_or(if progress.step >= progress.of { 1. } else { 0. }))),
            _ => None,
        }
    }
}

/// How much of a job is done: the steps before this one, and the part of this one that its words
/// say ("drawing the film, 41%"). Words without a part say less than the ones before them may have:
/// whoever shows it keeps the most there was.
pub fn done(progress: &Progress) -> f32 {
    let before = progress.step.saturating_sub(1) as f32;
    ((before + part(progress).unwrap_or(0.)) / progress.of.max(1) as f32).clamp(0., 1.)
}

/// The part that the words of a job say: 0.41 of "drawing the film, 41%".
fn part(progress: &Progress) -> Option<f32> {
    let (before, _) = progress.text.split_once('%')?;
    let digits = before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    before[digits..].parse::<f32>().ok().map(|percent| (percent / 100.).clamp(0., 1.))
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// "The cache that lied · 1:07 · 3.1 MB", and of a chapter also "chapter 2 of 3".
pub fn line(film: &Film) -> String {
    let chapter = film.chapter.as_ref().map(|chapter| chapter.part().words());
    [Some(film.title.clone()), chapter, Some(answers::length(film.seconds)), Some(answers::size(film.bytes))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// What a copy of the film is called: its title, without what a file's name cannot hold.
pub fn copy_name(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(80).collect();
    let name = short.trim_matches(|c: char| c == '.' || c == ' ');
    // Windows keeps names like CON and COM1 for itself, with any ending.
    let lower = name.to_ascii_lowercase();
    let port = lower.strip_prefix("com").or(lower.strip_prefix("lpt")).is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit());
    let device = port || matches!(lower.as_str(), "con" | "prn" | "aux" | "nul");
    if name.is_empty() || device { "Show me how.mp4".into() } else { format!("{name}.mp4") }
}

// ----- what the disk says ------------------------------------------------------------------------

/// What films need that this computer does not have yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// What to do about a Node.js that is missing or too old. Nothing is made before that.
    pub node: Option<String>,
    /// What to do about an ffmpeg that is missing and cannot be fetched: nothing is made before that
    /// either.
    pub own_ffmpeg: Option<&'static str>,
    pub engine: bool,
    pub ffmpeg: bool,
}

impl Needs {
    pub fn look(root: &Path, env: &HashMap<String, String>) -> Needs {
        let node = match engine::node(env) {
            engine::Node::Ready { .. } => None,
            engine::Node::TooOld(version) => Some(make::node_words(Some(version))),
            engine::Node::Missing => Some(make::node_words(None)),
        };
        let ffmpeg = engine::ffmpeg(root, env);
        Needs { node, own_ffmpeg: (ffmpeg == engine::Ffmpeg::Nowhere).then(make::ffmpeg_words), engine: !matches!(engine::state(root), engine::State::Ready(_)), ffmpeg: ffmpeg == engine::Ffmpeg::Needs }
    }

    /// What the person installs before anything can be made, in words.
    pub fn first(&self) -> Option<&str> {
        self.node.as_deref().or(self.own_ffmpeg)
    }

    /// What the first film fetches, and from where.
    pub fn fetches(&self) -> Option<String> {
        let engine = format!("the film engine ({}, from {}, and its packages from npmjs.com)", megabytes(engine::PIN.bytes), place(engine::PIN.url));
        let ffmpeg = format!("ffmpeg (about 30 MB, from {})", place(engine::FFMPEG));
        let what = match (self.engine, self.ffmpeg) {
            (true, true) => format!("{engine} and {ffmpeg}"),
            (true, false) => engine,
            (false, true) => ffmpeg,
            (false, false) => return None,
        };
        Some(format!("The first film fetches {what}, once."))
    }

    /// [`Needs::fetches`] in a line that is read in passing, without where it comes from.
    pub fn fetches_in_short(&self) -> Option<String> {
        const FFMPEG: u64 = 30;
        let engine = (engine::PIN.bytes as f64 / 1_000_000.).round() as u64;
        let (what, size) = match (self.engine, self.ffmpeg) {
            // About: to the next ten.
            (true, true) => ("the film engine and ffmpeg", (engine + FFMPEG + 5) / 10 * 10),
            (true, false) => ("the film engine", engine),
            (false, true) => ("ffmpeg", FFMPEG),
            (false, false) => return None,
        };
        Some(format!("The first film fetches {what} (about {size} MB), once."))
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes as f64 / 1_000_000.).round())
}

/// "github.com/owner/name" of an address there.
fn place(url: &str) -> String {
    url.trim_start_matches("https://").split('/').take(3).collect::<Vec<_>>().join("/")
}

/// Which file a picture came from, and its state then: the same one is not read again.
pub type Stamp = (PathBuf, u64, Option<SystemTime>);

/// A picture to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub stamp: Stamp,
    /// A PNG file's; None when it is the one the caller has already.
    pub bytes: Option<Vec<u8>>,
}

/// The film a session made, as far as the disk has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    /// The film it made last, or the chapters there are of its walkthrough, in order.
    pub films: Vec<Shelved>,
    /// Its contact sheet is there, and newer than any film: it is of what comes next.
    pub sheet: bool,
    /// The storyboard that waits for the person cannot be shown to them.
    pub unseen: bool,
    /// The picture of the film that shows, or the sheet.
    pub picture: Option<Picture>,
}

impl Kept {
    /// The film that shows: the chapter that was `chosen`, else the first one of a whole walkthrough
    /// and the last one of an unfinished one.
    pub fn film(&self, chosen: Option<u32>) -> Option<&Shelved> {
        let chapter = self.films.iter().find(|one| chosen.is_some() && one.film.chapter.as_ref().map(|chapter| chapter.number) == chosen);
        let of = shelf::so_far(&self.films).map(|there| there.of);
        chapter.or(if self.whole() { self.films.first() } else { self.films.iter().rfind(|one| of.is_none_or(|of| one.is_one_of(of))) })
    }

    /// There is a film and nothing of it is missing.
    pub fn whole(&self) -> bool {
        shelf::whole(self.films.iter())
    }

    /// How many chapters there are of an unfinished walkthrough.
    pub fn unfinished(&self) -> Option<Part> {
        shelf::so_far(&self.films).filter(|_| !self.whole())
    }

    /// The chapter an unfinished walkthrough still needs first.
    pub fn next(&self) -> Option<Part> {
        let of = self.unfinished()?.of;
        let there = |number: u32| self.films.iter().any(|one| one.is_one_of(of) && one.film.chapter.as_ref().is_some_and(|chapter| chapter.number == number));
        (1..=of).find(|number| !there(*number)).map(|number| Part { number, of })
    }
}

/// A contact sheet of a long film is a few MB.
const PICTURE: u64 = 40 * 1024 * 1024;

/// The film of `film_session`, whose folder is `left` while the session is there. `waits` is the app's
/// own sheet of the storyboard that waits for the person's word (`first_look::Shown`): then nothing
/// else is shown for it. `chosen` is the chapter the person wants to see, and `had` the picture the
/// caller shows.
pub fn kept(root: &Path, film_session: &str, left: Option<&Left>, waits: Option<&Path>, chosen: Option<u32>, had: Option<&Stamp>) -> Kept {
    let films = Films::at(root);
    let mut kept = Kept { films: made_by(&films, film_session).into_iter().map(|film| Shelved::of(&films, film)).collect(), ..Kept::default() };
    let sheet = match waits {
        Some(own) => own.parent().and_then(|take| Some((take, stamp(own)?))),
        None => {
            // A session writes its folder at any time. A link in it is not followed (`own_bytes`).
            let sheet = left.map(|left| (left.worktree.as_path(), left.folder.join(storyboard::SHEET))).and_then(|(worktree, path)| Some((worktree, stamp(&path)?)));
            // One sheet serves all chapters: an old one is of the last, whichever chapter shows.
            let newest = kept.films.iter().filter_map(|one| stamp(&films.picture(&one.film.id))).map(|drawn| drawn.2).max();
            sheet.filter(|(_, sheet)| newest.is_none_or(|drawn| sheet.2 > drawn))
        }
    };
    kept.sheet = sheet.is_some();
    let drawn = kept.film(chosen).and_then(|one| stamp(&films.picture(&one.film.id)));
    kept.picture = match (sheet, drawn) {
        (Some((worktree, sheet)), drawn) if chosen.is_none() || drawn.is_none() => read(worktree, sheet, had),
        (_, Some(drawn)) => read(&films.dir, drawn, had),
        _ => None,
    };
    kept.unseen = waits.is_some() && (!kept.sheet || kept.picture.is_none());
    kept
}

/// The film session whose film about `session` is the newest: what the tab shows when it is opened
/// after a restart, or once that session was closed.
pub fn earlier(root: &Path, session: &str) -> Option<String> {
    let films = Films::at(root).list(&Filter { session: Some(session.into()), ..Filter::default() }).unwrap_or_default();
    films.into_iter().find_map(|film| film.film_session)
}

/// The film it made last; when that is a chapter, all it made of that story, in order. A draft of a
/// chapter can stand beside the whole one: the whole one counts.
fn made_by(films: &Films, film_session: &str) -> Vec<Film> {
    let mut made = films.list(&Filter { session: Some(film_session.into()), ..Filter::default() }).unwrap_or_default();
    made.retain(|film| film.film_session.as_deref() == Some(film_session));
    let Some(group) = made.first().map(|film| film.chapter.as_ref().map(|chapter| chapter.group.clone())) else { return made };
    match group {
        Some(group) => {
            made.retain(|film| film.chapter.as_ref().is_some_and(|chapter| chapter.group == group));
            made.sort_by_key(|film| (film.chapter.as_ref().map(|chapter| chapter.number), film.draft));
            made.dedup_by_key(|film| film.chapter.as_ref().map(|chapter| chapter.number));
        }
        None => made.truncate(1),
    }
    made
}

pub(super) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::symlink_metadata(path).ok().filter(|meta| meta.is_file())?;
    Some((path.to_path_buf(), meta.len(), meta.modified().ok()))
}

pub(super) fn read(root: &Path, stamp: Stamp, had: Option<&Stamp>) -> Option<Picture> {
    if had == Some(&stamp) {
        return Some(Picture { stamp, bytes: None });
    }
    match storyboard::own_bytes(root, &stamp.0, PICTURE) {
        Ok(bytes) => bytes.map(|bytes| Picture { stamp, bytes: Some(bytes) }),
        Err(why) => {
            log::warn!("films: a picture is not shown: {why}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memstore::tests_support::Scratch;
    use crate::ops;
    use crate::video::films::{Subject, SubjectKind};

    #[test]
    fn what_can_be_explained_follows_where_the_tab_was_opened() {
        assert_eq!(Explain::choices(true, false, true), [Explain::Session, Explain::PullRequest, Explain::Topic]);
        assert_eq!(Explain::choices(true, false, false), [Explain::Session, Explain::Topic]);
        assert_eq!(Explain::choices(true, true, true), [Explain::Session, Explain::CatchUp, Explain::PullRequest, Explain::Topic]);
        // A worktree without an agent's session.
        assert_eq!(Explain::choices(false, false, false), [Explain::Branch, Explain::Topic]);
        assert_eq!(Explain::choices(false, true, true), [Explain::Branch, Explain::PullRequest, Explain::Topic]);
    }

    #[test]
    fn a_choice_that_is_gone_gives_way_to_the_first() {
        let (with, without) = (Explain::choices(true, true, true), Explain::choices(false, false, false));
        assert_eq!(Explain::PullRequest.lit(&with), Explain::PullRequest);
        assert_eq!(Explain::PullRequest.lit(&without), Explain::Branch);
        assert_eq!(Explain::Session.lit(&without), Explain::Branch);
        assert_eq!(Explain::CatchUp.lit(&Explain::choices(true, false, false)), Explain::Session);
        assert_eq!(Explain::Topic.lit(&without), Explain::Topic);
    }

    fn asking(explain: Explain, words: &str) -> Asking<'_> {
        Asking { explain, words, session: Some("s-1"), since_ms: Some(1_798_102_800_000), pull_request: Some(42), project: "p-1", length: Length::Quick, narrator: Narrator::Noir, voice: None, agent: "codex", storyboard_first: false }
    }

    /// The op takes what the tab says, and a film about one thing never names another.
    #[test]
    fn each_choice_asks_for_its_own_film() {
        let of = |asking: Asking| ops::typed("video.make", asking.arguments().unwrap()).unwrap();
        let session = of(asking(Explain::Session, "  "));
        assert_eq!((session.text("session"), session.number("pr"), session.text("topic")), (Some("s-1"), None, None));
        assert_eq!((session.text("project"), session.text("agent"), session.text("length"), session.text("tone")), (Some("p-1"), Some("codex"), Some("quick"), Some("noir")));
        let narrowed = of(asking(Explain::Session, " only the checker "));
        assert_eq!((narrowed.text("session"), narrowed.text("topic")), (Some("s-1"), Some("only the checker")));
        let pull = of(asking(Explain::PullRequest, ""));
        assert_eq!((pull.text("session"), pull.number("pr")), (None, Some(42)));
        let topic = of(asking(Explain::Topic, "how the cache works"));
        assert_eq!((topic.text("session"), topic.number("pr"), topic.text("topic")), (None, None, Some("how the cache works")));
        // The session beside the tab is where a topic is asked, and not what the film is about.
        assert_eq!([Explain::Topic, Explain::Session, Explain::CatchUp, Explain::Branch, Explain::PullRequest].map(|explain| asking(explain, "x").asked_in()), [Some("s-1"), None, None, None, None]);
        assert!([&session, &narrowed, &pull, &topic].iter().all(|op| op.text("since").is_none()));
        let missed = of(asking(Explain::CatchUp, ""));
        assert_eq!((missed.text("session"), missed.text("since"), missed.number("pr")), (Some("s-1"), Some("1798102800000"), None));
        let branch = of(asking(Explain::Branch, ""));
        assert_eq!((branch.text("session"), branch.number("pr"), branch.text("topic")), (None, None, None));
    }

    #[test]
    fn the_default_voice_is_left_out() {
        assert!(asking(Explain::Session, "").arguments().unwrap().get("voice").is_none());
        let chosen = Asking { voice: Some(Reader::None), ..asking(Explain::Session, "") };
        assert_eq!(chosen.arguments().unwrap()["voice"], "none");
    }

    /// The person can say no to it as well, when their settings say yes.
    #[test]
    fn the_tick_box_says_yes_or_no() {
        let of = |storyboard_first: bool| ops::typed("video.make", Asking { storyboard_first, ..asking(Explain::Session, "") }.arguments().unwrap()).unwrap().args["storyboard_first"].clone();
        assert_eq!((of(true), of(false)), (json!(true), json!(false)));
    }

    #[test]
    fn what_is_missing_is_said_before_anything_starts() {
        assert!(Asking { since_ms: None, ..asking(Explain::CatchUp, "") }.arguments().is_err() && Asking { session: None, ..asking(Explain::CatchUp, "") }.arguments().is_err());
        assert_eq!(asking(Explain::Topic, " \n ").arguments(), Err("Say what the film should explain."));
        assert!(Asking { session: None, ..asking(Explain::Session, "x") }.arguments().is_err());
        assert!(Asking { pull_request: None, ..asking(Explain::PullRequest, "x") }.arguments().is_err());
    }

    fn said(step: u32, text: &str) -> Progress {
        Progress { step, of: 3, text: text.into() }
    }

    /// From Make to the film, as the events come in.
    #[test]
    fn a_film_goes_from_step_to_step() {
        assert_eq!(Stage::of(&Facts::default()), Stage::Nothing);
        let fetching = said(1, "fetching the film engine, 40%");
        let stage = Stage::of(&Facts { starting: Some(Some(&fetching)), ..Facts::default() });
        assert_eq!((stage.words().as_str(), stage.step(), stage.goes_on()), ("Fetching the film engine, 40%", Some(1), true));
        assert_eq!(Stage::of(&Facts { starting: Some(None), ..Facts::default() }).words(), "Getting ready…");

        let begun = Facts { begun: true, agent: Some(Agent::Works), ..Facts::default() };
        assert_eq!((Stage::of(&begun), Stage::of(&begun).step()), (Stage::Writing, Some(2)));
        assert_eq!(Stage::of(&Facts { agent: Some(Agent::Asks), ..begun }), Stage::Asks);
        let drawn = Facts { sheet: true, ..begun };
        assert_eq!((Stage::of(&drawn), Stage::of(&drawn).step()), (Stage::Looking, Some(3)));

        let drawing = said(2, "drawing the film, 41%");
        let making = Facts { making: Some(Some(&drawing)), ..drawn };
        assert_eq!((Stage::of(&making).words().as_str(), Stage::of(&making).step()), ("Drawing the film, 41%", Some(4)));
        let ready = Stage::of(&Facts { film: true, ..drawn });
        assert!(ready == Stage::Ready && !ready.goes_on() && ready.meter().is_none());
    }

    #[test]
    fn a_film_that_failed_says_why_until_it_is_tried_again() {
        let failed = Facts { begun: true, agent: Some(Agent::Works), sheet: true, failed: Some(("The narrator could not record it.", true)), ..Facts::default() };
        assert_eq!(Stage::of(&failed), Stage::Failed { why: "The narrator could not record it.".into(), try_system: true });
        // An earlier film is still there, and the reason comes first.
        assert!(matches!(Stage::of(&Facts { film: true, ..failed }), Stage::Failed { .. }));
        assert!(matches!(Stage::of(&Facts { making: Some(None), ..failed }), Stage::Making(None)));
        assert_eq!(Stage::of(&Facts { not_started: Some("No Codex account yet."), ..Facts::default() }).words(), "No Codex account yet.");
    }

    #[test]
    fn a_change_shows_while_its_agent_works_on_it() {
        let asked = Facts { begun: true, agent: Some(Agent::Works), film: true, changing: true, ..Facts::default() };
        assert_eq!(Stage::of(&asked), Stage::Changing);
        assert!(matches!(Stage::of(&Facts { making: Some(None), ..asked }), Stage::Making(_)));
        assert_eq!(Stage::of(&Facts { agent: Some(Agent::Asks), ..asked }), Stage::Asks);
        // Its turn ended without a new film: the one there is shows again.
        assert_eq!(Stage::of(&Facts { agent: Some(Agent::Rests), ..asked }), Stage::Ready);
    }

    /// Its session blocks on the answer or has ended its turn: either way the storyboard is the
    /// person's now, and it is no film that got stuck.
    #[test]
    fn a_storyboard_that_waits_for_the_person_says_so() {
        for agent in [Agent::Works, Agent::Rests] {
            let shown = Facts { begun: true, agent: Some(agent), sheet: true, making: Some(None), your_turn: true, changing: true, ..Facts::default() };
            let stage = Stage::of(&shown);
            assert_eq!((&stage, stage.step(), stage.goes_on(), stage.meter()), (&Stage::YourTurn, Some(3), true, None));
            assert!(stage.words().contains("Nothing is recorded until you agree"));
            // They agree: it is recorded.
            assert!(matches!(Stage::of(&Facts { your_turn: false, ..shown }), Stage::Making(None)));
            // The same render drew those pictures a moment ago: the steps never go back.
            let drawing = Stage::of(&Facts { your_turn: false, draws_first: true, ..shown });
            assert_eq!((&drawing, drawing.step(), drawing.goes_on(), drawing.meter()), (&Stage::Drawing(None), Some(3), true, None));
            // They ask for a change instead, and its agent works on that.
            let changing = Stage::of(&Facts { your_turn: false, making: None, agent: Some(Agent::Works), ..shown });
            assert_eq!(changing, Stage::Changing);
        }
    }

    #[test]
    fn a_walkthrough_is_ready_with_its_last_chapter() {
        let part = |number: u32| Part { number, of: 3 };
        let one = Facts { begun: true, agent: Some(Agent::Works), chapters: Some(part(1)), ..Facts::default() };
        assert_eq!(Stage::of(&one).words_of(Some(part(2))), "Chapter 2 of 3 · Writing the storyboard…");
        let drawing = said(2, "drawing the film, 41%");
        assert_eq!(Stage::of(&Facts { making: Some(Some(&drawing)), ..one }).words_of(Some(part(2))), "Chapter 2 of 3 · Drawing the film, 41%");
        assert_eq!(Stage::of(&Facts { agent: Some(Agent::Rests), ..one }).words_of(Some(part(2))), "Its session stopped before all chapters were there: it made 1 of 3.");
        assert_eq!(Stage::of(&Facts { film: true, chapters: None, ..one }), Stage::Ready);
    }

    #[test]
    fn a_session_that_stopped_without_a_film_says_so() {
        let begun = Facts { begun: true, ..Facts::default() };
        let words = [Some(Agent::Rests), Some(Agent::Ended), None].map(|agent| Stage::of(&Facts { agent, ..begun }).words());
        assert!(words.iter().all(|words| words.ends_with("before there was a film.")) && words[0] != words[1] && words[1] != words[2], "{words:?}");
        // The film it made stays when it is closed.
        assert_eq!(Stage::of(&Facts { film: true, ..begun }), Stage::Ready);
    }

    #[test]
    fn the_meter_only_grows_through_the_steps_of_a_job() {
        let steps = [said(1, "waiting for another film to finish"), said(1, "fetching ffmpeg, once, 50%"), said(2, "recording the script"), said(2, "drawing the film, 41%"), said(2, "drawing the film, 100%"), said(3, "keeping the film")];
        let full: Vec<f32> = steps.iter().map(done).collect();
        assert!(full.is_sorted() && full[0] == 0. && full.iter().all(|part| (0. ..=1.).contains(part)), "{full:?}");
        assert!((full[3] - 1.41 / 3.).abs() < 0.001, "{full:?}");
        assert_eq!(done(&Progress { step: 0, of: 0, text: "100% of nothing".into() }), 1.);
    }

    #[test]
    fn the_meter_of_a_film_shows_what_its_words_say() {
        let meter = |progress: Progress| Stage::Making(Some(progress)).meter().unwrap();
        assert_eq!([said(1, "waiting for another film to finish"), said(2, "recording the script"), said(2, "drawing the film, 41%"), said(3, "keeping the film")].map(meter), [0., 0., 0.41, 1.]);
        assert_eq!((Stage::Making(None).meter(), Stage::Writing.meter()), (Some(0.), None));
    }

    #[test]
    fn a_copy_gets_a_name_every_system_takes() {
        assert_eq!(copy_name("The cache that lied"), "The cache that lied.mp4");
        assert_eq!(copy_name("Why: a/b? \"yes\"\n…"), "Why a b yes ….mp4");
        assert_eq!(["", " . ", "???", "con", "COM1"].map(copy_name), ["Show me how.mp4"; 5].map(String::from));
        assert_eq!(copy_name(&"x".repeat(300)).len(), 84);
    }

    #[test]
    fn what_is_fetched_is_named_with_where_it_comes_from() {
        let all = Needs { engine: true, ffmpeg: true, ..Needs::default() }.fetches().unwrap();
        assert!(all.contains("11 MB, from github.com/ShahriarBijoy/show-me-how,") && all.contains("from github.com/eugeneware/ffmpeg-static)"), "{all}");
        assert!(!Needs { ffmpeg: true, ..Needs::default() }.fetches().unwrap().contains("engine"));
        assert_eq!((Needs::default().fetches(), Needs::default().first()), (None, None));
        let short = |engine, ffmpeg| Needs { engine, ffmpeg, ..Needs::default() }.fetches_in_short();
        assert_eq!(short(true, true).unwrap(), "The first film fetches the film engine and ffmpeg (about 40 MB), once.");
        assert_eq!(short(true, false).unwrap(), "The first film fetches the film engine (about 11 MB), once.");
        assert_eq!((short(false, true).unwrap(), short(false, false)), ("The first film fetches ffmpeg (about 30 MB), once.".into(), None));
        // One at a time, in the order they are looked at.
        let both = Needs { node: Some("Get Node.js.".into()), own_ffmpeg: Some("Get ffmpeg."), ..Needs::default() };
        assert_eq!((both.first(), Needs { node: None, ..both.clone() }.first()), (Some("Get Node.js."), Some("Get ffmpeg.")));
    }

    fn film(id: &str, film_session: &str) -> Film {
        Film {
            id: id.into(),
            title: "The cache that lied".into(),
            teaches: String::new(),
            subject: Subject { kind: SubjectKind::Session, reference: "s-1".into() },
            request: String::new(),
            project: Some("shop".into()),
            session: Some("s-1".into()),
            film_session: Some(film_session.into()),
            length: Length::Standard,
            seconds: 67.2,
            bytes: 3_100_000,
            voice: "system".into(),
            draft: false,
            chapter: None,
            created: 1_790_000_000,
        }
    }

    #[test]
    fn the_sheet_shows_until_the_film_has_its_picture() {
        let scratch = Scratch::new();
        let (root, worktree) = (scratch.at("home"), scratch.at("shop"));
        let folder = worktree.join(storyboard::FOLDER).join("a-video");
        std::fs::create_dir_all(&folder).unwrap();
        let left = Left { session: "f-1".into(), worktree, folder: folder.clone() };
        assert_eq!(kept(&root, "f-1", Some(&left), None, None, None), Kept::default());

        std::fs::write(folder.join(storyboard::SHEET), "a sheet").unwrap();
        let sheet = kept(&root, "f-1", Some(&left), None, None, None);
        let picture = sheet.picture.unwrap();
        assert!(sheet.sheet && sheet.films.is_empty() && picture.bytes.as_deref() == Some(b"a sheet".as_slice()));
        // The one that shows already is not read again, and a new one at the same place is.
        assert_eq!(kept(&root, "f-1", Some(&left), None, None, Some(&picture.stamp)).picture.unwrap().bytes, None);
        std::fs::write(folder.join(storyboard::SHEET), "another sheet").unwrap();
        assert!(kept(&root, "f-1", Some(&left), None, None, Some(&picture.stamp)).picture.unwrap().bytes.is_some());

        let films = Films::at(&root);
        std::fs::create_dir_all(&films.dir).unwrap();
        films.add(film("one", "f-1")).unwrap();
        std::fs::write(films.film("one"), "a film").unwrap();
        std::fs::write(films.picture("one"), "its picture").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(films.picture("one")).unwrap().set_modified(later).unwrap();
        let made = kept(&root, "f-1", Some(&left), None, None, None);
        assert_eq!(made.picture.as_ref().unwrap().bytes.as_deref(), Some(b"its picture".as_slice()));
        let one = made.film(None).unwrap();
        assert_eq!((line(&one.film).as_str(), &one.path, &one.small), ("The cache that lied · 1:07 · 3.1 MB", &Some(films.film("one")), &None));
        assert!(made.whole() && !made.sheet && made.unfinished().is_none() && made.next().is_none());
        // Its session was closed: the film and its picture stay.
        assert!(kept(&root, "f-1", None, None, None, None).picture.is_some());
        assert_eq!(kept(&root, "f-2", None, None, None, None), Kept::default());
        assert_eq!((earlier(&root, "s-1").as_deref(), earlier(&root, "s-2")), (Some("f-1"), None));
    }

    /// While a render waits, the session can draw another storyboard over its sheet: the person would
    /// agree with one and get the other.
    #[test]
    fn what_waits_for_the_person_is_shown_from_the_apps_own_folder() {
        let scratch = Scratch::new();
        let (root, worktree, take) = (scratch.at("home"), scratch.at("shop"), scratch.at("home").join("take-1"));
        let folder = worktree.join(storyboard::FOLDER).join("a-video");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&take).unwrap();
        let left = Left { session: "f-1".into(), worktree, folder: folder.clone() };
        let own = take.join(storyboard::SHEET);
        std::fs::write(&own, "what is filmed").unwrap();
        std::fs::write(folder.join(storyboard::SHEET), "something else").unwrap();
        let films = Films::at(&root);
        std::fs::create_dir_all(&films.dir).unwrap();
        films.add(film("one", "f-1")).unwrap();
        std::fs::write(films.picture("one"), "its picture").unwrap();
        // Also when a film of it is newer than the sheet.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(films.picture("one")).unwrap().set_modified(later).unwrap();
        let waits = kept(&root, "f-1", Some(&left), Some(&own), None, None);
        let picture = waits.picture.unwrap();
        assert!(waits.sheet && !waits.unseen && picture.stamp.0 == own && picture.bytes.as_deref() == Some(b"what is filmed".as_slice()));
        // Its picture is gone: the session's stands in for it no more than a film's.
        std::fs::remove_file(&own).unwrap();
        let gone = kept(&root, "f-1", Some(&left), Some(&own), None, None);
        assert!(gone.unseen && !gone.sheet && gone.picture.unwrap().stamp.0 == films.picture("one"));
    }

    /// The chapters are films of one session. The sheet is of the next one while it is written, and
    /// of the last one after that.
    #[test]
    fn the_chapters_of_a_walkthrough_are_kept_together() {
        let scratch = Scratch::new();
        let (root, worktree) = (scratch.at("home"), scratch.at("shop"));
        let folder = worktree.join(storyboard::FOLDER).join("a-video");
        std::fs::create_dir_all(&folder).unwrap();
        let left = Left { session: "f-1".into(), worktree, folder: folder.clone() };
        let films = Films::at(&root);
        std::fs::create_dir_all(&films.dir).unwrap();
        let start = std::time::SystemTime::now();
        let write = |path: PathBuf, text: &str, second: u64| {
            std::fs::write(&path, text).unwrap();
            std::fs::File::options().write(true).open(path).unwrap().set_modified(start + std::time::Duration::from_secs(second)).unwrap();
        };
        let add = |number: u32, second: u64| {
            let id = format!("c{number}");
            films.add(Film { chapter: Some(crate::video::films::Chapter { group: "g".into(), number, of: 3 }), ..film(&id, "f-1") }).unwrap();
            write(films.film(&id), "a film", second);
            write(films.picture(&id), &id, second);
        };
        // An earlier film of the same session, of something else.
        films.add(Film { request: "else".into(), ..film("old", "f-1") }).unwrap();
        let look = |chosen: Option<u32>| {
            let kept = kept(&root, "f-1", Some(&left), None, chosen, None);
            let shows = String::from_utf8(kept.picture.clone().unwrap().bytes.unwrap()).unwrap();
            (kept, shows)
        };
        add(1, 1);
        write(folder.join(storyboard::SHEET), "the sheet", 2);
        let (one, shows) = look(None);
        assert_eq!((one.films.len(), one.sheet, shows.as_str()), (1, true, "the sheet"));
        assert_eq!((one.unfinished(), one.next()), (Some(Part { number: 1, of: 3 }), Some(Part { number: 2, of: 3 })));
        assert_eq!(look(Some(1)).1, "c1", "the person looks at the first one meanwhile");
        // Out of their order, and all there.
        add(3, 3);
        let (two, shows) = look(None);
        assert_eq!((two.next(), shows.as_str(), two.sheet), (Some(Part { number: 2, of: 3 }), "c3", false));
        add(2, 4);
        let (all, shows) = look(None);
        assert!(all.whole() && all.next().is_none() && shows == "c1");
        assert_eq!(all.films.iter().map(|one| one.film.id.as_str()).collect::<Vec<_>>(), ["c1", "c2", "c3"]);
        assert_eq!(line(&all.film(Some(2)).unwrap().film), "The cache that lied · chapter 2 of 3 · 1:07 · 3.1 MB");
        assert_eq!(all.film(Some(9)).unwrap().film.id, "c1", "a chapter that is gone gives way to the first");
    }

    /// The films of a session that made these chapters, each `(id, number, of, draft)`, in this order.
    fn chapters_kept(chapters: &[(&str, u32, u32, bool)]) -> Kept {
        let scratch = Scratch::new();
        let films = Films::at(&scratch.at("home"));
        std::fs::create_dir_all(&films.dir).unwrap();
        for (created, (id, number, of, draft)) in (1..).zip(chapters.iter().copied()) {
            films.add(Film { chapter: Some(crate::video::films::Chapter { group: "g".into(), number, of }), draft, created, ..film(id, "f-1") }).unwrap();
        }
        kept(&scratch.at("home"), "f-1", None, None, None, None)
    }

    /// A draft of the first chapter stands beside the whole one, and is no third chapter.
    #[test]
    fn the_draft_of_a_chapter_does_not_count_twice() {
        let kept = chapters_kept(&[("c1", 1, 3, false), ("c1-draft", 1, 3, true), ("c2", 2, 3, false)]);
        assert_eq!(kept.films.iter().map(|one| one.film.id.as_str()).collect::<Vec<_>>(), ["c1", "c2"]);
        assert_eq!((kept.whole(), kept.next()), (false, Some(Part { number: 3, of: 3 })));
    }

    /// The first chapter was made again as one of three: what there is of the telling in two says
    /// neither that it is whole nor what comes next.
    #[test]
    fn a_walkthrough_that_is_told_again_counts_its_new_chapters() {
        let kept = chapters_kept(&[("old1", 1, 2, false), ("old2", 2, 2, false), ("new1", 1, 3, false)]);
        assert_eq!((kept.whole(), kept.unfinished(), kept.next()), (false, Some(Part { number: 1, of: 3 }), Some(Part { number: 2, of: 3 })));
        assert_eq!(kept.film(None).unwrap().film.id, "new1", "the one that was made last of it");
    }
}
