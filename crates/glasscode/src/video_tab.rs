//! The Show me how tab (docs/show-me-how-design.md, 6.1): a film is asked for here, and watched
//! while it is made. One tab for each worktree, beside its sessions and its files.
//!
//! What it says is settled in the core (`glasscode_core::video::tab`), from what this file gathers:
//! the film session, the jobs of [`crate::video_ops::VideoState`], and what the disk has of its
//! film, which is read in the background when something changed ([`Workspace::film_tabs_look`]) and
//! never while drawing. A film is asked for, made again and played through the `video.*` ops, as
//! the `glasscode` command does it, so the gate and the journal see it.
//!
//! The fields and the film in hand stay for the run, also when the tab is closed. The film itself
//! is in the list on the disk, so closing the tab loses nothing.
//!
//! A tab can be in front in a worktree without a session ([`FilmTabs::alone`]): the centre shows
//! only the tab then, as there is no session to put beside it.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glasscode_core::control::{Reply, code};
use glasscode_core::model::{AgentKind, Session, pr_ref};
use glasscode_core::ops::job::{Job, Progress};
use glasscode_core::video::catch_up::Missed;
use glasscode_core::video::films::{CHAPTERS, Length, Part, SubjectKind};
use glasscode_core::video::first_look::{Shown, WAITS};
use glasscode_core::video::shelf::{self, Shelved};
use glasscode_core::video::start::Left;
use glasscode_core::video::tab::{self, Agent, Asking, Explain, Facts, Kept, Needs, STEPS, Stage, Stamp};
use glasscode_core::video::voice::{self, Narrator, NotGemini, Reader};
use glasscode_core::{ops, paths};
use gpui::{AnyElement, AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity, Focusable as _, FontWeight, ObjectFit, RenderImage, ScrollHandle, SharedString, Stateful, Window, deferred, div, img, prelude::*};
use serde_json::{Value, json};

use crate::backdrop;
use crate::control_ui::{Caller, Gated};
use crate::icons;
use crate::shell::View;
use crate::sidebar::RowState;
use crate::text_area::TextArea;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::ui;
use crate::workspace::Workspace;

/// How often the tab looks at how far the setting up is.
const LOOK: Duration = Duration::from_millis(500);
/// A session that was started this long ago, or got a message, and says nothing yet still works
/// ([`starts`]).
const STARTS: Duration = Duration::from_secs(45);
const NODE_PAGE: &str = "https://nodejs.org/en/download";
/// The form and the film are no wider than this: a line of text stays readable.
const COLUMN: f32 = 760.;
const LABEL: f32 = 76.;
/// Below this width of the centre the names of the fields are above them.
const NARROW: f32 = 480.;
/// The most of a picture that is drawn, in pixels.
const PIXELS: u32 = 1600;

// ----- the model ---------------------------------------------------------------------------------

/// The film a tab shows.
#[derive(Default)]
enum InHand {
    #[default]
    None,
    /// Make was pressed, and its session is not there yet. `full` is how far its meter came, and
    /// `pull_request` the one it is about.
    Starting { job: Arc<Job>, progress: Option<Progress>, full: f32, pull_request: Option<u64> },
    NotStarted(String),
    /// The film that this session makes, or made: it may be closed.
    Session(String),
}

impl InHand {
    /// A film that `video.make` is asked for with `arguments`.
    fn starting(job: Arc<Job>, arguments: &Value) -> InHand {
        InHand::Starting { job, progress: None, full: 0., pull_request: arguments["pr"].as_u64() }
    }

    /// Whether the film of this pull request starts already, whichever button asked for it.
    fn starts_pull_request(&self, number: u64) -> bool {
        matches!(self, InHand::Starting { pull_request, .. } if *pull_request == Some(number))
    }

    /// Another film takes its place: one that only starts is not made any more.
    fn give_way(&self) {
        if let InHand::Starting { job, .. } = self {
            job.cancel();
        }
    }
}

/// The field whose list is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Narrator,
    Voice,
    Agent,
}

/// What needs the disk to be known, for the form.
struct Ground {
    needs: Needs,
    /// The project's rules keep its films from Gemini.
    stays_here: bool,
}

pub struct FilmTab {
    project: String,
    worktree: PathBuf,
    /// It is in the strip.
    open: bool,
    /// The session it was opened from.
    session: Option<String>,
    /// The pull request it was opened for, when that is not the worktree's own.
    pull_request: Option<u64>,
    explain: Explain,
    words: Entity<TextArea>,
    /// None: as Settings say.
    length: Option<Length>,
    narrator: Option<Narrator>,
    voice: Option<Reader>,
    /// None: the agent of the session it was opened from.
    agent: Option<AgentKind>,
    /// "Show me the storyboard first". None: as Settings say.
    storyboard_first: Option<bool>,
    list: Option<Field>,
    /// The list that a press outside it closed, and when: that press may be on its own button.
    closed: Option<(Field, Instant)>,
    /// What is still to be said before Make.
    missing: Option<&'static str>,
    change: Entity<TextInput>,
    /// When the person asked for a change, until there is a film with it.
    changed: Option<Instant>,
    film: InHand,
    /// Counts the films that were asked for, so that an answer to an earlier one is not taken.
    turn: u64,
    /// When the film session was started from here.
    begun: Option<Instant>,
    /// The chapter of a walkthrough that was picked to be shown.
    chapter: Option<u32>,
    ground: Option<Ground>,
    kept: Kept,
    picture: Option<(Stamp, Arc<RenderImage>)>,
    /// Counts the looks at the disk.
    look: u64,
    scroll: ScrollHandle,
}

impl FilmTab {
    pub(crate) fn project(&self) -> &str {
        &self.project
    }

    pub(crate) fn film_session(&self) -> Option<&str> {
        match &self.film {
            InHand::Session(id) => Some(id),
            _ => None,
        }
    }

    /// The film that shows, or the chapter of it.
    fn shown(&self) -> Option<&Shelved> {
        self.kept.film(self.chapter)
    }

    /// The picture is a contact sheet, of what comes next.
    fn shows_sheet(&self) -> bool {
        self.kept.sheet && self.chapter.is_none()
    }

    /// The file of the picture on the screen.
    fn on_screen(&self) -> Option<&Path> {
        self.picture.as_ref().filter(|_| self.kept.picture.is_some()).map(|(stamp, _)| stamp.0.as_path())
    }

    /// What it explains; the empty field says what to write for it.
    fn explain(&mut self, explain: Explain, cx: &mut gpui::App) {
        (self.explain, self.missing) = (explain, None);
        self.words.update(cx, |words, cx| words.set_placeholder(explain.hint(), cx));
    }

    /// Another film is in hand: what is known of the one before goes.
    fn take(&mut self, film: InHand) {
        self.turn += 1;
        self.film = film;
        self.kept = Kept::default();
        (self.changed, self.begun, self.missing, self.chapter) = (None, None, None, None);
    }

    fn new(project: String, worktree: PathBuf, words: Entity<TextArea>, change: Entity<TextInput>) -> FilmTab {
        FilmTab {
            project,
            worktree,
            open: true,
            session: None,
            pull_request: None,
            explain: Explain::Session,
            words,
            length: None,
            narrator: None,
            voice: None,
            agent: None,
            storyboard_first: None,
            list: None,
            closed: None,
            missing: None,
            change,
            changed: None,
            film: InHand::None,
            turn: 0,
            begun: None,
            chapter: None,
            ground: None,
            kept: Kept::default(),
            picture: None,
            look: 0,
            scroll: ScrollHandle::new(),
        }
    }
}

/// The tab in front: the worktree it is of, the session on screen when it came there, and when.
struct Front {
    worktree: PathBuf,
    over: Option<String>,
    at: Instant,
}

impl Front {
    /// Whether it is in front still, while `session` is on screen. A session that was `shown` after
    /// it came there is in front of it, as with a file tab (`FileTabs`).
    fn stays(&self, session: Option<&str>, shown: Option<Instant>) -> bool {
        self.over.as_deref() == session && shown.is_none_or(|shown| shown <= self.at)
    }
}

/// Which of the tabs in the strips (each by its worktree, with the session that makes its film) is
/// beside `session`: its worktree's own, else the one whose film it makes. A pull request's film is
/// made in a worktree of its own.
fn beside<'a>(tabs: impl Iterator<Item = (&'a Path, Option<&'a str>)> + Clone, session: &Session) -> Option<&'a Path> {
    let own = tabs.clone().find(|(worktree, _)| *worktree == session.worktree);
    own.or_else(|| tabs.clone().find(|(_, film)| *film == Some(session.id.as_str()))).map(|(worktree, _)| worktree)
}

/// The tabs of every worktree, and the one in front.
#[derive(Default)]
pub struct FilmTabs {
    tabs: Vec<FilmTab>,
    front: Option<Front>,
}

impl FilmTabs {
    pub(crate) fn get(&self, worktree: &Path) -> Option<&FilmTab> {
        self.tabs.iter().find(|tab| tab.worktree == worktree)
    }

    pub(crate) fn get_mut(&mut self, worktree: &Path) -> Option<&mut FilmTab> {
        self.tabs.iter_mut().find(|tab| tab.worktree == worktree)
    }

    /// The tab in the strip beside `session`.
    pub(crate) fn beside(&self, session: &Session) -> Option<PathBuf> {
        beside(self.tabs.iter().filter(|tab| tab.open).map(|tab| (tab.worktree.as_path(), tab.film_session())), session).map(Path::to_path_buf)
    }

    pub(crate) fn bring_to_front(&mut self, worktree: &Path, over: Option<&str>) {
        if let Some(tab) = self.get_mut(worktree) {
            tab.open = true;
        }
        self.front = Some(Front { worktree: worktree.to_path_buf(), over: over.map(str::to_string), at: Instant::now() });
    }

    /// A session, or a file, is in front.
    pub(crate) fn step_back(&mut self) {
        self.front = None;
    }

    /// The tab in front while `session` is on screen and none was shown since (`shown`). Either
    /// ends it.
    pub(crate) fn front(&mut self, session: Option<&str>, shown: Option<Instant>) -> Option<PathBuf> {
        self.front = self.front.take().filter(|front| front.stays(session, shown));
        self.front.as_ref().map(|front| front.worktree.clone())
    }

    /// The tab in front that no session on screen has beside it.
    pub(crate) fn alone(&mut self, active: Option<&Session>, shown: Option<Instant>) -> Option<PathBuf> {
        let front = self.front(active.map(|session| session.id.as_str()), shown)?;
        (active.and_then(|session| self.beside(session)).as_ref() != Some(&front)).then_some(front)
    }

    pub(crate) fn close(&mut self, worktree: &Path) {
        if let Some(tab) = self.get_mut(worktree) {
            tab.open = false;
        }
        if self.front.as_ref().is_some_and(|front| front.worktree == worktree) {
            self.front = None;
        }
    }
}

// ----- what a click does ---------------------------------------------------------------------------

/// Everything a click in the tab does: one place says it ([`Workspace::film_act`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Act {
    Explain(Explain),
    Length(Length),
    /// Open or close a field's list.
    List(Field),
    Narrator(Narrator),
    Voice(Reader),
    Agent(AgentKind),
    /// Tick "Show me the storyboard first", or take the tick away.
    StoryboardFirst(bool),
    Make,
    /// Stop the setting up, or the render.
    Stop,
    /// "Record and render": the person agrees with the storyboard.
    Record,
    /// Show this chapter; None: the storyboard of the next one.
    Chapter(Option<u32>),
    GetNode,
    /// Go on without a Gemini key.
    SkipKey,
    SeeIt,
    Play,
    ShowInFolder,
    CopyPath,
    CopySmallPath,
    SaveCopy,
    Change,
    /// Render the storyboard once more, as it was asked for or with this computer's voice.
    Again { system: bool },
}

/// `element` does `act` in the tab of `worktree`.
fn does(element: Stateful<Div>, worktree: &Path, act: Act, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let worktree = worktree.to_path_buf();
    element.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.film_act(&worktree, act.clone(), window, cx)))
}

impl Workspace {
    fn film_act(&mut self, worktree: &Path, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let default = self.state.film_defaults.voice;
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        cx.notify();
        if !matches!(act, Act::List(_)) {
            tab.list = None;
        }
        match act {
            Act::Explain(explain) => {
                tab.explain(explain, cx);
                // What it should be about is said next.
                window.focus(&tab.words.read(cx).focus_handle(cx), cx);
            }
            Act::Length(length) => tab.length = Some(length),
            Act::Narrator(narrator) => tab.narrator = Some(narrator),
            // The default stays unsaid: a key that is saved before the film is made then counts.
            Act::Voice(reader) => tab.voice = Some(reader).filter(|reader| *reader != default),
            Act::Agent(agent) => tab.agent = Some(agent),
            Act::StoryboardFirst(first) => tab.storyboard_first = Some(first),
            Act::Chapter(number) => {
                tab.chapter = number;
                self.film_tab_look(worktree, cx);
            }
            Act::Record => self.film_record(worktree, cx),
            Act::List(field) => {
                let just_closed = tab.closed.take().is_some_and(|(closed, at)| closed == field && at.elapsed() < Duration::from_millis(400));
                tab.list = if tab.list == Some(field) || just_closed { None } else { Some(field) };
            }
            Act::Make => self.film_make(worktree, window, cx),
            Act::Stop => self.film_stop(worktree),
            Act::GetNode => crate::center::open_url(NODE_PAGE, cx),
            Act::SkipKey => {
                if skip_key(&mut tab.voice, &mut self.state.film_defaults.voice) {
                    self.save();
                }
            }
            Act::SeeIt => {
                if let Some(id) = tab.film_session().map(str::to_string) {
                    self.open_session(&id, window, cx);
                }
            }
            Act::Play | Act::ShowInFolder => {
                if let Some(shown) = tab.shown() {
                    let arguments = json!({ "film": shown.film.id, "folder": act == Act::ShowInFolder });
                    self.run_op_named("video.open", arguments, window, cx);
                }
            }
            Act::CopyPath | Act::CopySmallPath => {
                let path = tab.shown().and_then(|shown| if act == Act::CopyPath { shown.path.clone() } else { shown.small.clone() });
                if let Some(path) = path {
                    self.film_copy_path(&path, cx);
                }
            }
            Act::SaveCopy => {
                if let Some((title, path)) = tab.shown().and_then(|shown| Some((shown.film.title.clone(), shown.path.clone()?))) {
                    self.film_save_copy(&title, path, cx);
                }
            }
            Act::Change => self.film_change(worktree, window, cx),
            Act::Again { system } => self.film_again(worktree, system, window, cx),
        }
    }

    // ----- opening it --------------------------------------------------------------------------------

    /// "Show me how…" of a session or of a worktree: the tab of its worktree, in front. `session`
    /// is the one it was asked from.
    pub(crate) fn open_film_tab(&mut self, project: String, worktree: PathBuf, session: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let asked_in = session.as_deref().and_then(|id| self.state.session(id)).cloned();
        // The film of a film session is the one it makes, and it is about another session.
        let making = asked_in.as_ref().filter(|session| session.film.is_some());
        let about = match making {
            Some(session) => session.film.as_ref().and_then(|film| film.session.clone()),
            // A shell has no agent whose work could be told: the film is about the branch.
            None => asked_in.as_ref().filter(|session| session.agent != AgentKind::Shell).map(|session| session.id.clone()),
        };
        let film = making.map(|session| session.id.clone());
        let place = film.as_deref().and_then(|id| self.film_tabs.tabs.iter().find(|tab| tab.film_session() == Some(id))).map_or(worktree, |tab| tab.worktree.clone());
        self.film_tab_show(project, &place, asked_in.map(|session| session.id), window, cx);
        let earlier = self.film_session_of(about.as_deref(), &place);
        let Some(tab) = self.film_tabs.get_mut(&place) else { return };
        (tab.session, tab.pull_request) = (about, None);
        match film.or(earlier.filter(|_| matches!(tab.film, InHand::None))) {
            Some(film) if tab.film_session() != Some(&film) => tab.take(InHand::Session(film)),
            _ => {}
        }
        let words = tab.words.clone();
        if !self.film_stage(&place).goes_on() {
            window.focus(&words.read(cx).focus_handle(cx), cx);
        }
        self.film_tab_look(&place, cx);
    }

    /// "Show me how…" in Jump: for the session on screen, else for the first project. `topic` is
    /// what was typed there.
    pub(crate) fn open_film_tab_here(&mut self, topic: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let place = match self.active_session() {
            Some(session) => Some((session.project_id.clone(), session.worktree.clone(), Some(session.id.clone()))),
            None => self.state.projects.iter().find(|project| !self.state.is_hidden(&project.id)).map(|project| (project.id.clone(), project.root.clone(), None)),
        };
        let Some((project, worktree, session)) = place else {
            return self.show_toast("Add a project first: a film explains the work in one.", cx);
        };
        self.open_film_tab(project, worktree.clone(), session, window, cx);
        // The tab in front may be another worktree's: the one that has this session's film.
        let front = self.film_tabs.front.as_ref().map_or(worktree, |front| front.worktree.clone());
        if let Some(topic) = topic
            && let Some(tab) = self.film_tabs.get_mut(&front)
        {
            tab.explain(Explain::Topic, cx);
            let words = tab.words.clone();
            words.update(cx, |words, cx| {
                words.set_text(topic, cx);
                words.caret_to_end(cx);
            });
            window.focus(&words.read(cx).focus_handle(cx), cx);
        }
    }

    /// The project here whose repository is `repo`: a pull request of any other has no code to look
    /// at on this computer.
    pub(crate) fn film_project_of(&self, repo: &str) -> Option<&glasscode_core::model::Project> {
        self.state.projects.iter().filter(|project| !self.state.is_hidden(&project.id)).find(|project| self.tickets_repo_of(&project.root).is_some_and(|own| own.eq_ignore_ascii_case(repo)))
    }

    /// ▶ on a pull request: its film starts at once with the defaults, and the tab shows how far it
    /// is. One that is being made, or whose session is still here, is shown and not made again.
    /// `session` works on it.
    pub(crate) fn film_pull_request(&mut self, repo: &str, number: u64, session: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let of_session = session.as_deref().and_then(|id| self.state.session(id)).map(|session| (session.project_id.clone(), session.worktree.clone()));
        let Some((project, worktree)) = of_session.or_else(|| self.film_project_of(repo).map(|project| (project.id.clone(), project.root.clone()))) else {
            return self.show_toast(format!("Add {repo} as a project first: the film is made from its code."), cx);
        };
        let reference = pr_ref(repo, number);
        let there = self.state.sessions.iter().rev().find(|session| session.film.as_ref().is_some_and(|film| film.subject.kind == SubjectKind::PullRequest && film.subject.reference.eq_ignore_ascii_case(&reference))).map(|session| session.id.clone());
        self.film_tab_show(project, &worktree, session.clone(), window, cx);
        let Some(tab) = self.film_tabs.get_mut(&worktree) else { return };
        let starting = tab.film.starts_pull_request(number);
        tab.explain(Explain::PullRequest, cx);
        tab.pull_request = Some(number);
        if session.is_some() {
            tab.session = session;
        }
        // The fields say what it is made with.
        (tab.length, tab.narrator, tab.voice, tab.agent, tab.storyboard_first) = (None, None, None, None, None);
        match there {
            Some(film) => {
                if tab.film_session() != Some(&film) {
                    tab.take(InHand::Session(film));
                }
            }
            None if starting => {}
            None => self.film_start_plain(&worktree, "", window, cx),
        }
        self.film_tab_look(&worktree, cx);
    }

    /// ▶ Catch me up over a session: a Standard film of what it did while the person was away starts
    /// at once, with the rest as Settings say, and the tab shows how far it is.
    pub(crate) fn film_catch_up(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(id).cloned().filter(|_| self.visits.missed_of(id).is_some()) else { return };
        self.open_film_tab(session.project_id, session.worktree.clone(), Some(session.id), window, cx);
        let Some(tab) = self.film_tabs.get_mut(&session.worktree) else { return };
        if matches!(tab.film, InHand::Starting { .. }) {
            return self.show_toast("Another film starts here now. Try again once its session is there.", cx);
        }
        tab.explain(Explain::CatchUp, cx);
        // The fields say what it is made with.
        (tab.length, tab.narrator, tab.voice, tab.agent, tab.storyboard_first) = (Some(Length::Standard), None, None, None, None);
        self.film_start_plain(&session.worktree, "", window, cx);
    }

    /// Start the film the tab's fields say, about `words`.
    fn film_start_plain(&mut self, worktree: &Path, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.film_agent(worktree);
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        let defaults = &self.state.film_defaults;
        let explain = tab.explain.lit(&self.film_choices(tab));
        let asking = Asking {
            explain,
            words,
            session: self.film_about(tab).map(|session| session.id.as_str()),
            since_ms: self.film_missed(tab).map(|missed| missed.since_ms),
            pull_request: self.film_pull(tab),
            project: &tab.project,
            length: tab.length.unwrap_or(defaults.length),
            narrator: tab.narrator.unwrap_or(defaults.narrator),
            voice: tab.voice,
            agent: agent_word(agent),
            storyboard_first: tab.storyboard_first.unwrap_or(defaults.storyboard_first),
        };
        match asking.arguments() {
            Ok(arguments) => {
                // The strip has nothing more to offer.
                if let Some(id) = tab.session.clone().filter(|_| explain == Explain::CatchUp) {
                    self.visits.put_away(&id);
                }
                self.film_start(worktree, arguments, window, cx);
            }
            Err(missing) => {
                if let Some(tab) = self.film_tabs.get_mut(worktree) {
                    tab.missing = Some(missing);
                    window.focus(&tab.words.read(cx).focus_handle(cx), cx);
                }
            }
        }
    }

    /// The tab with the film that the film session `id` makes, in front.
    pub(crate) fn film_tab_of(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.state.session(id).cloned() {
            self.open_film_tab(session.project_id, session.worktree, Some(session.id), window, cx);
        }
    }

    /// Storyboards were put before the person: the tabs show them, and each is told of once.
    pub(crate) fn film_storyboards_wait(&mut self, cx: &mut Context<Self>) {
        let mut new: Vec<(u64, Option<String>, PathBuf)> = Vec::new();
        for making in self.video.making.iter_mut().filter(|making| making.waits.is_some() && !making.told) {
            making.told = true;
            new.push((making.number, making.session.clone(), making.storyboard.clone()));
        }
        for (number, asker, storyboard) in new {
            let maker = crate::video_ops::maker(&self.state.sessions, asker.as_deref(), &storyboard);
            let Some((id, title, hidden)) = maker.map(|session| (session.id.clone(), shelf::working_title(Some(&self.session_title(session)), &storyboard), self.state.session_hidden(session))) else { continue };
            for tab in self.film_tabs.tabs.iter_mut().filter(|tab| tab.film_session() == Some(&id)) {
                (tab.chapter, tab.changed) = (None, None);
            }
            if hidden {
                continue;
            }
            let front = self.film_tabs.front.as_ref().and_then(|front| self.film_tabs.get(&front.worktree)?.film_session()) == Some(&id);
            let on_screen = self.view == View::Films || (front && self.view == View::Sessions && self.center == crate::center::Center::Session);
            if !self.notify_storyboard(&id, number, &title, on_screen, cx) {
                self.show_toast(format!("The storyboard is ready: {title}"), cx);
            }
            self.film_told(&id);
        }
        self.film_tabs_look(cx);
    }

    /// The tab of `worktree` in front of the session on screen there: `session`, else the last one
    /// that was. A worktree without one shows the tab alone.
    fn film_tab_show(&mut self, project: String, worktree: &Path, session: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let here = |id: &String| self.state.session(id).is_some_and(|session| session.worktree == worktree);
        let last = self.last_in_worktree.get(worktree).filter(|id| here(id)).cloned();
        let newest = || self.state.sessions.iter().rev().find(|session| session.worktree == worktree).map(|session| session.id.clone());
        // A session of another worktree that makes this tab's film has the tab beside it too.
        match session.or(last).or_else(newest) {
            Some(id) => {
                if self.view != View::Sessions || self.center != crate::center::Center::Session || self.state.active_session.as_ref() != Some(&id) {
                    self.open_session(&id, window, cx);
                }
            }
            None => {
                self.center = crate::center::Center::Session;
                self.show_sessions(window, cx);
            }
        }
        if self.film_tabs.get(worktree).is_none() {
            let tab = self.film_tab_new(project, worktree.to_path_buf(), window, cx);
            self.film_tabs.tabs.push(tab);
        }
        self.film_tab_to_front(worktree, cx);
        self.film_key_look(cx);
    }

    fn film_tab_new(&self, project: String, worktree: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> FilmTab {
        let words = cx.new(|cx| TextArea::new(Explain::Session.hint(), 3, cx));
        let change = cx.new(|cx| TextInput::new("For example: make the ending shorter", cx));
        let (make, send) = (worktree.clone(), worktree.clone());
        cx.subscribe_in(&words, window, move |this: &mut Workspace, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit => this.film_act(&make, Act::Make, window, cx),
            InputEvent::Changed => {
                if let Some(tab) = this.film_tabs.get_mut(&make).filter(|tab| tab.missing.is_some()) {
                    tab.missing = None;
                    cx.notify();
                }
            }
            InputEvent::Cancel => {}
        })
        .detach();
        cx.subscribe_in(&change, window, move |this: &mut Workspace, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Submit) {
                this.film_act(&send, Act::Change, window, cx);
            }
        })
        .detach();
        FilmTab::new(project, worktree, words, change)
    }

    /// The tab comes in front of the session on screen, and of a file there.
    pub(crate) fn film_tab_to_front(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let over = self.active_session().map(|session| session.id.clone());
        self.film_tabs.bring_to_front(worktree, over.as_deref());
        self.gh.files.tabs.session_to_front();
        self.film_ground_look(worktree, cx);
        self.film_tab_look(worktree, cx);
        cx.notify();
    }

    /// The film session the tab shows when it is opened: the newest that is about `session`, or
    /// that works in `worktree` on the branch or on a topic.
    fn film_session_of(&self, session: Option<&str>, worktree: &Path) -> Option<String> {
        let of = |film: &glasscode_core::model::FilmRef, at: &Session| match &film.session {
            Some(about) => session == Some(about),
            None => at.worktree == worktree,
        };
        self.state.sessions.iter().rev().find(|at| at.film.as_ref().is_some_and(|film| of(film, at))).map(|session| session.id.clone())
    }

    // ----- the film ----------------------------------------------------------------------------------

    /// The session "This session" means: one where an agent works, and that makes no film itself.
    fn film_about(&self, tab: &FilmTab) -> Option<&Session> {
        self.state.session(tab.session.as_deref()?).filter(|session| session.agent != AgentKind::Shell && session.film.is_none())
    }

    /// What the person missed of that session.
    fn film_missed(&self, tab: &FilmTab) -> Option<Missed> {
        self.visits.missed_of(&self.film_about(tab)?.id)
    }

    /// The pull request the tab was opened for, else the one of the worktree's branch.
    fn film_pull(&self, tab: &FilmTab) -> Option<u64> {
        let own = || self.state.sessions.iter().filter(|session| session.worktree == tab.worktree).find_map(|session| self.prs.map.get(&session.id)?.pr.as_ref()).map(|pr| pr.number);
        tab.pull_request.or_else(own)
    }

    fn film_choices(&self, tab: &FilmTab) -> Vec<Explain> {
        Explain::choices(self.film_about(tab).is_some(), self.film_missed(tab).is_some(), self.film_pull(tab).is_some())
    }

    /// The agents there is an account for.
    fn film_agents(&self) -> Vec<AgentKind> {
        [AgentKind::Claude, AgentKind::Codex].into_iter().filter(|agent| self.state.accounts_for(*agent).next().is_some()).collect()
    }

    /// The agent that makes the film: the one that was picked, else the one of the session the tab
    /// was opened from, else the project's.
    fn film_agent(&self, worktree: &Path) -> AgentKind {
        let Some(tab) = self.film_tabs.get(worktree) else { return AgentKind::Claude };
        let agent = tab.agent.or_else(|| self.film_about(tab).map(|session| session.agent)).unwrap_or_else(|| self.default_agent(&tab.project, false).0);
        if agent == AgentKind::Shell { AgentKind::Claude } else { agent }
    }

    fn film_make(&mut self, worktree: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        // Make is grey then; Ctrl+Enter in the text comes here all the same.
        if matches!(tab.film, InHand::Starting { .. }) || tab.ground.as_ref().is_some_and(|ground| ground.needs.first().is_some()) {
            return;
        }
        let words = tab.words.read(cx).text();
        self.film_start_plain(worktree, &words, window, cx);
    }

    /// Start a film session with `video.make`, as the person who stands in `worktree`.
    fn film_start(&mut self, worktree: &Path, arguments: Value, window: &mut Window, cx: &mut Context<Self>) {
        let job = Job::new();
        let starting = InHand::starting(job.clone(), &arguments);
        let op = match ops::typed("video.make", arguments) {
            Ok(op) => op,
            Err(error) => return self.show_toast(error.text, cx),
        };
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        // The tab has the job, so it can say how far it is and stop it.
        tab.film.give_way();
        tab.take(starting);
        let turn = tab.turn;
        let place = worktree.to_path_buf();
        let done = move |ws: &mut Workspace, reply: &Reply| {
            let Some(tab) = ws.film_tabs.get_mut(&place).filter(|tab| tab.turn == turn) else { return };
            tab.take(started(reply));
            tab.begun = Some(Instant::now());
        };
        let caller = Caller { cwd: Some(worktree.to_path_buf()), ..Caller::you() };
        self.control_gated_as(op, caller, Vec::new(), String::new(), Some(Box::new(done)), Gated { job: Some(job), ..Gated::default() }, window, cx);
        self.film_watch(worktree.to_path_buf(), turn, cx);
    }

    /// While the film `turn` is set up, the window hears when its job says something new. Then the
    /// disk is looked at: what the last fetch brought is there.
    fn film_watch(&self, worktree: PathBuf, turn: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let going = this.update(cx, |ws, cx| {
                    let Some(tab) = ws.film_tabs.get_mut(&worktree) else { return false };
                    if tab.turn == turn && let InHand::Starting { job, progress, full, .. } = &mut tab.film {
                        let now = job.progress();
                        if now != *progress {
                            *full = now.as_ref().map_or(*full, |now| full.max(tab::done(now)));
                            *progress = now;
                            cx.notify();
                        }
                        return true;
                    }
                    ws.film_ground_look(&worktree, cx);
                    ws.film_tab_look(&worktree, cx);
                    ws.film_start_ends(cx);
                    cx.notify();
                    false
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// A session that never says anything stops counting as one that starts: the window hears of
    /// that too, as nothing else tells it.
    fn film_start_ends(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTS + LOOK).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn film_stop(&mut self, worktree: &Path) {
        if let Some(tab) = self.film_tabs.get_mut(worktree) {
            // What they asked for is not to be made any more.
            tab.changed = None;
            if let InHand::Starting { job, .. } = &tab.film {
                job.cancel();
            }
        }
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        if let Some(left) = self.film_left(tab) {
            self.video.stop_from(&left.session, &left.folder);
        }
    }

    /// The folder of the film in hand, while its session is there.
    fn film_left(&self, tab: &FilmTab) -> Option<Left> {
        self.state.session(tab.film_session()?).and_then(Left::of)
    }

    /// The storyboard that waits for the person, of the film in hand.
    fn film_waits(&self, tab: &FilmTab) -> Option<&Shown> {
        let left = self.film_left(tab)?;
        self.video.waits(&left.session, &left.folder)
    }

    /// "Record and render": the person agrees with the storyboard whose pictures they have before them.
    fn film_record(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        if !self.video.agree(tab.on_screen()) {
            self.film_tab_look(worktree, cx);
            return self.show_toast("This storyboard does not wait for you any more.", cx);
        }
        if let Some(tab) = self.film_tabs.get_mut(worktree) {
            tab.changed = None;
        }
    }

    /// "Change something": to the film session. One that follows the render that waited for the person
    /// hears their words as its answer. Any other gets them as a message, and so does one that asked a
    /// moment ago and does not come for the answer.
    fn film_change(&mut self, worktree: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        let Some(id) = tab.film_session().map(str::to_string) else { return };
        let words = tab.change.read(cx).text().trim().to_string();
        if words.is_empty() {
            return;
        }
        let (message, follower) = match self.film_left(tab) {
            Some(left) => self.video.change(&left.session, &left.folder, &words),
            None => (words.clone(), None),
        };
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        tab.changed = Some(Instant::now());
        tab.change.update(cx, |change, cx| change.set_text("", cx));
        self.film_start_ends(cx);
        let place = worktree.to_path_buf();
        let Some(job) = follower else { return self.film_change_send(place, id, words, message, window, cx) };
        cx.spawn_in(window, async move |this, cx| {
            // Who follows it asks every second, and has the answer with the next question.
            while job.followed() && !job.taken() {
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if !job.taken() {
                let _ = this.update_in(cx, |ws, window, cx| ws.film_change_send(place, id, words, message, window, cx));
            }
        })
        .detach();
    }

    /// The person's `words` go to the film session `id` as this `message`, through the queue of its
    /// messages (`session.send`), which starts it when it does not run. What did not go in goes back in
    /// their field.
    fn film_change_send(&mut self, place: PathBuf, id: String, words: String, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let back = move |ws: &mut Workspace, why: String, cx: &mut Context<Workspace>| {
            if let Some(tab) = ws.film_tabs.get_mut(&place) {
                tab.changed = None;
                let change = tab.change.clone();
                let field = before(&words, &change.read(cx).text());
                change.update(cx, |change, cx| change.set_text(field, cx));
            }
            ws.show_toast(why, cx);
        };
        let op = match ops::typed("session.send", json!({ "session": id, "message": message })) {
            Ok(op) => op,
            Err(error) => return back(self, error.text, cx),
        };
        let (tell, heard) = async_channel::bounded(1);
        let answer = move |_: &mut Workspace, reply: &Reply| {
            let _ = tell.try_send(refused(reply).map(str::to_string));
        };
        self.run_op(&op, Caller::you(), answer, window, cx);
        cx.spawn(async move |this, cx| {
            let Ok(Some(why)) = heard.recv().await else { return };
            let _ = this.update(cx, |ws, cx| back(ws, why, cx));
        })
        .detach();
    }

    /// Make the film of the storyboard that failed once more.
    fn film_again(&mut self, worktree: &Path, system: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(storyboard) = self.film_tabs.get(worktree).and_then(|tab| self.film_left(tab)).and_then(|left| self.video.failure(&left.folder).map(|(storyboard, failure)| (storyboard.to_path_buf(), failure.chapter))) else { return };
        let (storyboard, chapter) = storyboard;
        let mut arguments = json!({ "storyboard": storyboard });
        if let Some(chapter) = chapter {
            arguments["chapter"] = json!(chapter.key());
        }
        if system {
            arguments["voice"] = json!(Reader::System.key());
        }
        let op = match ops::typed("video.render", arguments) {
            Ok(op) => op,
            Err(error) => return self.show_toast(error.text, cx),
        };
        let done = move |ws: &mut Workspace, reply: &Reply| {
            // The tab says why a film was not made. What was refused before that is only said here.
            if let Some(why) = refused(reply).filter(|_| !ws.video.failed.contains_key(&storyboard)) {
                ws.toast = Some((why.to_string(), Instant::now()));
            }
        };
        self.run_op(&op, Caller::you(), done, window, cx);
    }

    pub(crate) fn film_copy_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        self.show_toast("Path copied.", cx);
    }

    /// "Save a copy…" of the film at `path`: the system asks where.
    pub(crate) fn film_save_copy(&mut self, title: &str, path: PathBuf, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_new_path(&paths::home(), Some(&tab::copy_name(title)));
        cx.spawn(async move |this, cx| {
            let to = match asked.await {
                Ok(Ok(Some(to))) => to,
                // The person let it be.
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |ws, cx| ws.show_toast(format!("The copy was not saved: {error:#}."), cx));
                    return;
                }
            };
            let copied = cx.background_spawn(async move {
                // A name that was typed without its ending would not play. Another file is not
                // written over: the system asked about the name as it was typed.
                let whole = to.with_extension("mp4");
                let to = if to.extension().is_none() && !whole.exists() { whole } else { to };
                std::fs::copy(&path, &to).map(|_| to)
            });
            let said = match copied.await {
                Ok(to) => format!("Saved {}.", to.display()),
                Err(error) => format!("The copy was not saved: {error}."),
            };
            let _ = this.update(cx, |ws, cx| ws.show_toast(said, cx));
        })
        .detach();
    }

    // ----- what the disk says --------------------------------------------------------------------------

    /// Look at the disk for every tab with a film in hand: a sheet was drawn, or a film made or
    /// deleted.
    pub(crate) fn film_tabs_look(&mut self, cx: &mut Context<Self>) {
        let places: Vec<PathBuf> = self.film_tabs.tabs.iter().filter(|tab| tab.film_session().is_some()).map(|tab| tab.worktree.clone()).collect();
        for place in places {
            self.film_tab_look(&place, cx);
        }
    }

    /// Read what the disk has of the film in hand, in the background. Without one, whether there is
    /// an earlier film of the session.
    fn film_tab_look(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        let left = self.film_left(tab);
        let (film, had) = (tab.film_session().map(str::to_string), tab.picture.as_ref().map(|(stamp, _)| stamp.clone()));
        let about = tab.session.clone().filter(|_| matches!(tab.film, InHand::None));
        if film.is_none() && about.is_none() {
            return;
        }
        let (turn, chapter) = (tab.turn, tab.chapter);
        let waits = self.film_waits(tab).map(|shown| shown.sheet.clone());
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        tab.look += 1;
        let look = tab.look;
        let task = cx.background_spawn(async move {
            let root = paths::root();
            let film = film.or_else(|| tab::earlier(&root, &about?))?;
            let mut kept = tab::kept(&root, &film, left.as_ref(), waits.as_deref(), chapter, had.as_ref());
            let drawn = kept.picture.as_mut().and_then(|picture| picture.bytes.take()).map(|bytes| to_image(&bytes, PIXELS));
            kept.unseen |= waits.is_some() && matches!(drawn, Some(None));
            Some((film, kept, drawn))
        });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let Some((film, kept, drawn)) = task.await else { return };
            let _ = this.update(cx, |ws, cx| {
                let there = ws.state.session(&film).is_some();
                let Some(tab) = ws.film_tabs.get_mut(&worktree).filter(|tab| tab.look == look && tab.turn == turn) else { return };
                // Its film was deleted, and its session is closed: nothing is left to show.
                if !tab.kept.films.is_empty() && kept.films.is_empty() && !there {
                    tab.take(InHand::None);
                    return cx.notify();
                }
                if matches!(tab.film, InHand::None) {
                    tab.film = InHand::Session(film);
                }
                // The change that was asked for is in this one.
                let made = |kept: &Kept| kept.films.iter().map(|one| (one.film.id.clone(), one.film.created)).collect::<Vec<_>>();
                if !tab.kept.films.is_empty() && made(&kept) != made(&tab.kept) {
                    tab.changed = None;
                }
                let old = match (&kept.picture, drawn) {
                    // The one on screen is still right.
                    (Some(_), None) => None,
                    (Some(picture), Some(Some(image))) => tab.picture.replace((picture.stamp.clone(), image)),
                    _ => tab.picture.take(),
                };
                tab.kept = kept;
                if let Some((_, image)) = old {
                    cx.drop_image(image, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Look at what films need here, in the background: programs, the engine, the project's rules.
    fn film_ground_look(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(project) = self.film_tabs.get(worktree).map(|tab| tab.project.clone()) else { return };
        let env = self.env.clone();
        let task = cx.background_spawn(async move { Ground { needs: Needs::look(&paths::root(), &env), stays_here: voice::stays_here(Some(&project)) } });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let ground = task.await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(tab) = ws.film_tabs.get_mut(&worktree) {
                    tab.ground = Some(ground);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ----- how far it is -------------------------------------------------------------------------------

    fn film_agent_state(&self, tab: &FilmTab) -> Option<Agent> {
        let session = self.state.session(tab.film_session()?)?;
        let asked = [tab.begun, tab.changed].into_iter().flatten().map(|at| at.elapsed()).min();
        let ended = self.finishes.report(&session.id).map(|report| Duration::from_millis(glasscode_core::clock::now_ms().saturating_sub(report.at_ms)));
        if self.exits.contains_key(&session.id) {
            return Some(Agent::Ended);
        }
        Some(match self.row_state(session) {
            RowState::NeedsYou => Agent::Asks,
            RowState::Working => Agent::Works,
            _ if asked.is_some_and(|asked| starts(asked, ended)) => Agent::Works,
            _ if !self.terminals.contains_key(&session.id) => Agent::Ended,
            _ => Agent::Rests,
        })
    }

    pub(crate) fn film_stage(&self, worktree: &Path) -> Stage {
        let Some(tab) = self.film_tabs.get(worktree) else { return Stage::Nothing };
        let left = self.film_left(tab);
        let making = left.as_ref().and_then(|left| self.video.in_hand(&left.session, &left.folder));
        let failed = left.as_ref().and_then(|left| self.video.failure(&left.folder));
        let (starting, not_started) = match &tab.film {
            InHand::Starting { progress, .. } => (Some(progress.as_ref()), None),
            InHand::NotStarted(why) => (None, Some(why.as_str())),
            _ => (None, None),
        };
        Stage::of(&Facts {
            starting,
            not_started,
            begun: tab.film_session().is_some(),
            agent: self.film_agent_state(tab),
            sheet: tab.kept.sheet,
            draws_first: making.is_some_and(|making| making.draws_first()),
            your_turn: making.is_some_and(|making| making.waits.is_some()),
            making: making.map(|making| making.progress.as_ref()),
            failed: failed.map(|(_, failure)| (failure.why.as_str(), failure.try_system)),
            film: tab.kept.whole(),
            chapters: tab.kept.unfinished(),
            changing: tab.changed.is_some(),
        })
    }

    /// The chapter that is written, made or was to be made now.
    fn film_chapter(&self, tab: &FilmTab) -> Option<Part> {
        let left = self.film_left(tab);
        let making = left.as_ref().and_then(|left| self.video.in_hand(&left.session, &left.folder));
        let failed = left.as_ref().and_then(|left| self.video.failure(&left.folder));
        match (making, failed) {
            (Some(making), _) => making.chapter,
            (None, Some((_, failure))) => failure.chapter,
            (None, None) => tab.kept.next(),
        }
    }

    /// Whether Gemini is to read the film and has no key: the tab shows how to get one.
    fn film_wants_key(&self, tab: &FilmTab) -> bool {
        let reader = tab.voice.unwrap_or(self.state.film_defaults.voice);
        reader == Reader::Gemini && self.film_key.has_key() == Some(false) && tab.ground.as_ref().is_some_and(|ground| !ground.stays_here)
    }
}

/// Whether a session that was `asked` for something this long ago is still at its start: it was a
/// moment ago, and no turn of it `ended` since.
fn starts(asked: Duration, ended: Option<Duration>) -> bool {
    asked < STARTS && ended.is_none_or(|ended| ended > asked)
}

/// "Skip, use this computer's voice". Gemini that was picked for this film gives way for this film
/// only; else Settings say Gemini, and say this computer's voice from now on. True: they changed.
fn skip_key(own: &mut Option<Reader>, default: &mut Reader) -> bool {
    if own.is_some() {
        *own = Some(Reader::System).filter(|reader| *reader != *default);
        return false;
    }
    *default = Reader::System;
    true
}

fn agent_word(agent: AgentKind) -> &'static str {
    if agent == AgentKind::Codex { "codex" } else { "claude" }
}

/// What a reply that is no success says.
fn refused(reply: &Reply) -> Option<&str> {
    match reply {
        Reply::Done { code, text, .. } if *code != code::OK => Some(text),
        _ => None,
    }
}

/// What the answer to `video.make` leaves in hand.
fn started(reply: &Reply) -> InHand {
    match reply {
        // Stopped as asked: nothing went wrong.
        Reply::Done { data, .. } if data["status"] == "cancelled" => InHand::None,
        Reply::Done { code: code::OK, data, .. } if data["id"].is_string() => InHand::Session(data["id"].as_str().unwrap_or_default().into()),
        Reply::Done { text, .. } => InHand::NotStarted(text.clone()),
        Reply::Waiting { .. } => InHand::None,
    }
}

/// A PNG file as the window draws it. None when it is none: a session can write the sheet's file.
/// It is made no larger than `most` pixels a side. This takes a while: call it in the background.
pub(crate) fn to_image(bytes: &[u8], most: u32) -> Option<Arc<RenderImage>> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(16_384), Some(16_384));
    reader.limits(limits);
    let picture = reader.decode().inspect_err(|error| log::warn!("films: a picture is not shown: {error}")).ok()?;
    let picture = if picture.width() > most || picture.height() > most { picture.thumbnail(most, most) } else { picture };
    let mut pixels = picture.into_rgba8();
    // The window wants blue first.
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

// ----- the look ------------------------------------------------------------------------------------

/// One choice of a field's list: its name, why it cannot be picked, whether it is lit, and what a
/// click does.
struct Choice {
    label: &'static str,
    note: Option<&'static str>,
    on: bool,
    act: Option<Act>,
}

pub(crate) fn quiet(words: impl Into<SharedString>) -> Div {
    div().text_size(theme::sz(12.)).line_height(theme::sz(17.)).text_color(theme::card_soft_text()).child(words.into())
}

/// A field of the form beside its name, which stays with the first line of it; in a `narrow` centre
/// under its name.
fn row(label: &'static str, control: impl IntoElement, narrow: bool) -> Div {
    let name = div().flex().flex_none().items_center().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child(label);
    match narrow {
        true => div().flex().flex_col().gap(theme::sz(5.)).child(name).child(control),
        false => div().flex().items_start().gap(theme::sz(10.)).child(name.h(theme::sz(31.)).w(theme::sz(LABEL))).child(control),
    }
}

impl Workspace {
    /// The tab of `worktree`, in the column a session and a file have.
    pub(crate) fn render_film_tab(&self, worktree: &Path, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.film_tabs.get(worktree) else { return div().into_any_element() };
        let stage = self.film_stage(worktree);
        let below = self.film_below(tab, &stage, cx);
        let body = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(theme::sz(COLUMN))
            .mx_auto()
            .px(theme::sz(18.))
            .py(theme::sz(16.))
            .gap(theme::sz(16.))
            .child(self.film_form(tab, &stage, cx))
            .children(below.map(|below| div().flex().flex_col().gap(theme::sz(12.)).pt(theme::sz(16.)).border_t_1().border_color(theme::border()).children(below)));
        backdrop::glass_strong(theme::sz(14.))
            .when(theme::is_light(), |d| d.shadow_md())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.film_head(tab))
            .child(div().flex().flex_1().min_h_0().child(ui::scroll_area("film-tab", &tab.scroll, body)))
            .into_any_element()
    }

    /// Where it is: the project and the branch, as over a session.
    fn film_head(&self, tab: &FilmTab) -> Div {
        let project = self.state.project(&tab.project).map(|project| project.name.clone()).unwrap_or_default();
        let listed = self.worktrees.get(&tab.project).and_then(|list| list.iter().find(|worktree| worktree.path == tab.worktree)).map(|worktree| worktree.branch.clone());
        let branch = listed.or_else(|| self.state.sessions.iter().find(|session| session.worktree == tab.worktree).map(|session| session.branch.clone())).filter(|branch| !branch.is_empty());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(8.))
            .min_h(theme::sz(42.))
            .px(theme::sz(14.))
            .py(theme::sz(8.))
            .border_b_1()
            .border_color(theme::border())
            .child(icons::icon(icons::FILM, theme::sz(16.), theme::sz(16.), theme::text_soft()))
            .child(div().min_w_0().font_family(theme::MONO_FONT).text_size(theme::sz(12.5)).text_color(theme::text()).child(match branch {
                Some(branch) => format!("{project} / {branch}"),
                None => project,
            }))
    }

    fn film_form(&self, tab: &FilmTab, stage: &Stage, cx: &mut Context<Self>) -> Div {
        let defaults = &self.state.film_defaults;
        let narrow = self.centre_width() < NARROW;
        let choices = self.film_choices(tab);
        let explain = tab.explain.lit(&choices);
        let (pull, missed) = (self.film_pull(tab), self.film_missed(tab));
        let pills = choices.into_iter().map(|choice| {
            let label = match (choice, pull) {
                (Explain::PullRequest, Some(number)) => format!("{} (#{number})", choice.label()),
                (Explain::CatchUp, _) => format!("{}{}", choice.label(), missed.map_or(String::new(), |missed| format!(" ({} {})", missed.turns, if missed.turns == 1 { "turn" } else { "turns" }))),
                _ => choice.label().to_string(),
            };
            does(ui::chip(SharedString::from(format!("film-explain-{}", choice.key())), choice == explain, label), &tab.worktree, Act::Explain(choice), cx)
        });
        let pills: Vec<_> = pills.collect();
        let chosen = tab.length.unwrap_or(defaults.length);
        let lengths: Vec<_> = Length::ALL
            .into_iter()
            .map(|length| {
                let long = if length == Length::Walkthrough { format!("Up to {} seconds, or up to {CHAPTERS} chapters of that length", length.seconds()) } else { format!("About {} seconds", length.seconds()) };
                let segment = ui::segment(SharedString::from(format!("film-length-{}", length.key())), length == chosen, length.label()).tooltip(ui::tip(long));
                does(segment, &tab.worktree, Act::Length(length), cx)
            })
            .collect();
        let narrator = tab.narrator.unwrap_or(defaults.narrator);
        let narrators = Narrator::ALL.into_iter().map(|one| Choice { label: one.label(), note: None, on: one == narrator, act: Some(Act::Narrator(one)) }).collect();
        let (reader, voices) = self.film_voices(tab);
        let agent = self.film_agent(&tab.worktree);
        let agents = self.film_agents();
        let agents = (agents.len() > 1).then(|| agents.into_iter().map(|one| Choice { label: one.name(), note: None, on: one == agent, act: Some(Act::Agent(one)) }).collect());
        // More lines in a narrow centre, under the first field and not under its label.
        let fields = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_x(theme::sz(18.))
            .gap_y(theme::sz(10.))
            .child(self.film_field(tab, Field::Narrator, narrator.label(), narrators, cx))
            .child(self.film_named("Voice", self.film_field(tab, Field::Voice, reader.label(), voices, cx)))
            // With one agent there is nothing to pick.
            .children(agents.map(|agents| self.film_named("Agent", self.film_field(tab, Field::Agent, agent.name(), agents, cx))));
        let installs = tab.ground.as_ref().is_some_and(|ground| ground.needs.first().is_some());
        let make = if matches!(stage, Stage::SettingUp(_)) {
            ui::disabled_button("film-make", "Starting…")
        } else if installs {
            ui::disabled_button("film-make", "Make")
        } else {
            does(ui::primary_button("film-make", "Make"), &tab.worktree, Act::Make, cx)
        };
        let first = tab.storyboard_first.unwrap_or(defaults.storyboard_first);
        let tick = div()
            .id("film-storyboard-first")
            .flex()
            .items_center()
            .gap(theme::sz(8.))
            .cursor_pointer()
            .text_size(theme::sz(12.5))
            .text_color(theme::text())
            .tooltip(ui::tip("You see the pictures before anything is recorded, and can ask for a change."))
            .child(ui::checkbox("film-storyboard-first-box", first))
            .child("Show me the storyboard first");
        let tick = does(tick, &tab.worktree, Act::StoryboardFirst(!first), cx);
        let stays = tab.ground.as_ref().is_some_and(|ground| ground.stays_here) && tab.voice.unwrap_or(defaults.voice) == Reader::Gemini;
        div()
            .flex()
            .flex_col()
            .gap(theme::sz(12.))
            .child(row("Explain", div().flex().flex_1().min_w_0().flex_wrap().gap(theme::sz(6.)).children(pills), narrow))
            .child(tab.words.clone())
            .child(row("Length", div().flex().max_w_full().child(ui::segmented().children(lengths)), narrow))
            .child(row("Narrator", fields, narrow))
            .when(stays, |d| d.child(quiet(NotGemini::StaysHere.to_string())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::sz(10.))
                    .child(tick)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .ml_auto()
                            .gap(theme::sz(10.))
                            .children(tab.missing.map(|missing| div().text_size(theme::sz(12.5)).text_color(theme::removed()).child(missing)))
                            .child(make),
                    ),
            )
    }

    fn film_named(&self, label: &'static str, field: AnyElement) -> Div {
        div().flex().max_w_full().items_center().gap(theme::sz(8.)).child(div().flex_none().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child(label)).child(field)
    }

    /// Who reads the film as things are, and who may: Gemini only with a key, and never for a
    /// project that stays on this computer.
    fn film_voices(&self, tab: &FilmTab) -> (Reader, Vec<Choice>) {
        let chosen = tab.voice.unwrap_or(self.state.film_defaults.voice);
        let stays = tab.ground.as_ref().is_some_and(|ground| ground.stays_here);
        let why = if stays {
            Some("This project stays on this computer")
        } else {
            (self.film_key.has_key() == Some(false)).then_some("Needs a key first")
        };
        let reads = if chosen == Reader::Gemini && why.is_some() { Reader::System } else { chosen };
        let choices = Reader::ALL.map(|reader| {
            let note = why.filter(|_| reader == Reader::Gemini);
            Choice { label: reader.label(), note, on: reader == reads, act: note.is_none().then_some(Act::Voice(reader)) }
        });
        (reads, choices.into())
    }

    /// A field with a list under it.
    fn film_field(&self, tab: &FilmTab, field: Field, value: &'static str, choices: Vec<Choice>, cx: &mut Context<Self>) -> AnyElement {
        let id = format!("film-{field:?}").to_lowercase();
        let button = div()
            .id(SharedString::from(id.clone()))
            .flex()
            .items_center()
            .gap(theme::sz(6.))
            .h(theme::sz(30.))
            .px(theme::sz(10.))
            .rounded(theme::sz(8.))
            .border_1()
            .border_color(theme::border_strong())
            .bg(theme::raised())
            .text_size(theme::sz(13.))
            .text_color(theme::text())
            .cursor_pointer()
            .hover(|s| s.border_color(theme::faint()))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(value))
            .child(icons::icon(icons::CHEVRON_DOWN, theme::sz(11.), theme::sz(11.), theme::card_soft_text()));
        let open = tab.list == Some(field);
        let place = tab.worktree.clone();
        div()
            .relative()
            .min_w_0()
            .child(does(button, &tab.worktree, Act::List(field), cx))
            .when(open, |d| {
                let rows: Vec<_> = choices
                    .into_iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        let line = div()
                            .id(SharedString::from(format!("{id}-{i}")))
                            .flex()
                            .items_center()
                            .gap(theme::sz(8.))
                            .min_h(theme::sz(30.))
                            .px(theme::sz(8.))
                            .py(theme::sz(4.))
                            .rounded(theme::sz(6.))
                            .text_size(theme::sz(13.))
                            .when(choice.on, |d| d.bg(theme::selected()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(if choice.act.is_some() { theme::text() } else { theme::faint() })
                                    .child(choice.label)
                                    .children(choice.note.map(|note| div().text_size(theme::sz(11.5)).text_color(theme::card_soft_text()).child(note))),
                            )
                            .when(choice.on, |d| d.child(icons::icon(icons::CHECK, theme::sz(13.), theme::sz(13.), theme::text())));
                        match choice.act {
                            Some(act) => does(line.cursor_pointer().hover(|s| s.bg(theme::hover())), &tab.worktree, act, cx),
                            None => line,
                        }
                    })
                    .collect();
                d.child(
                    deferred(
                        div()
                            .id(SharedString::from(format!("{id}-list")))
                            .occlude()
                            .absolute()
                            .top(theme::sz(34.))
                            .left_0()
                            .w(theme::sz(230.))
                            .p_1()
                            .flex()
                            .flex_col()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border_strong())
                            .bg(theme::dialog())
                            .shadow_lg()
                            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                if let Some(tab) = this.film_tabs.get_mut(&place).filter(|tab| tab.list == Some(field)) {
                                    (tab.list, tab.closed) = (None, Some((field, Instant::now())));
                                    cx.notify();
                                }
                            }))
                            .children(rows),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }

    /// Under the line: what films need first, or the film in hand.
    fn film_below(&self, tab: &FilmTab, stage: &Stage, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        let needs = tab.ground.as_ref().map(|ground| &ground.needs);
        let mut out: Vec<AnyElement> = Vec::new();
        // Without Node.js nothing can be made, and nothing else matters before that. So it is with an
        // ffmpeg where there is none to fetch.
        let first = needs.filter(|_| matches!(stage, Stage::Nothing | Stage::NotStarted(_)));
        if let Some(words) = first.and_then(Needs::first) {
            out.push(div().text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::text()).child(words.to_string()).into_any_element());
            if first.is_some_and(|needs| needs.node.is_some()) {
                out.push(div().flex().child(does(ui::button("film-node", "Get Node.js"), &tab.worktree, Act::GetNode, cx)).into_any_element());
            }
            return Some(out);
        }
        if *stage == Stage::Nothing {
            if self.film_wants_key(tab) {
                out.push(div().text_size(theme::sz(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child("Let Gemini read your films").into_any_element());
                out.push(quiet("Its voice is better than this computer's. Only the narrator's lines go to Google.").into_any_element());
                out.push(crate::video_settings::key_steps(self, cx));
                out.push(div().flex().child(does(ui::button("film-skip-key", "Skip, use this computer's voice"), &tab.worktree, Act::SkipKey, cx)).into_any_element());
            }
            out.extend(needs.and_then(Needs::fetches).map(|fetches| quiet(fetches).into_any_element()));
            return (!out.is_empty()).then_some(out);
        }
        out.push(self.film_status(tab, stage, cx));
        if let Some(full) = stage.meter() {
            // One step can say a part of itself, and then something else without one.
            let full = if let InHand::Starting { full: most, .. } = &tab.film { full.max(*most) } else { full };
            out.push(div().flex().child(ui::meter(full, false)).into_any_element());
        }
        if matches!(stage, Stage::SettingUp(_)) {
            out.extend(needs.and_then(Needs::fetches).map(|fetches| quiet(fetches).into_any_element()));
        }
        // What the person says of a storyboard stands beside "Record and render", over the pictures:
        // both answers are in sight. Of a film it comes last.
        let change = self.film_change_line(tab, stage, cx);
        let (first, last) = if *stage == Stage::YourTurn { (change, Vec::new()) } else { (Vec::new(), change) };
        out.extend(first);
        out.extend(film_chapters(tab, cx));
        // The sheet that the session left is not what the person decides on.
        let other = tab.shows_sheet() && self.film_waits(tab).is_some_and(|shown| tab.on_screen() != Some(&shown.sheet));
        if *stage == Stage::YourTurn && tab.kept.unseen {
            out.push(quiet("The pictures of this storyboard cannot be shown. Stop it, or ask for a change: then they are drawn again.").into_any_element());
        }
        // A picture of another film is not this one's.
        if let Some((_, image)) = tab.picture.as_ref().filter(|_| tab.film_session().is_some() && tab.kept.picture.is_some() && !other) {
            // A made film leaves room for its Play; a contact sheet has small pictures to look at.
            out.push(film_picture(image.clone(), if tab.shows_sheet() { 380. } else { 230. }));
        }
        // The storyboard of a chapter is no film to play: those are picked over its pictures.
        if let Some(shown) = tab.shown().filter(|shown| !(tab.shows_sheet() && shown.film.chapter.is_some())) {
            out.push(div().text_size(theme::sz(14.)).line_height(theme::sz(20.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child(tab::line(&shown.film)).into_any_element());
            out.push(self.film_actions(tab, shown, cx));
        }
        out.extend(last);
        Some(out)
    }

    /// "Change something", while there is a session to change it.
    fn film_change_line(&self, tab: &FilmTab, stage: &Stage, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        // One that stopped can be told to go on.
        let can = !tab.kept.films.is_empty() || matches!(stage, Stage::Failed { .. } | Stage::YourTurn | Stage::Stopped(_));
        if let Some(session) = tab.film_session().and_then(|id| self.state.session(id)).filter(|_| can) {
            let field = div().flex().flex_1().min_w(theme::sz(220.)).items_center().gap(theme::sz(8.)).child(div().flex_1().min_w_0().child(tab.change.clone())).child(does(ui::button("film-change", "Send"), &tab.worktree, Act::Change, cx));
            let label = div().flex_none().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child("Change something");
            out.push(div().flex().flex_wrap().items_center().gap(theme::sz(10.)).child(label).child(field).into_any_element());
            out.extend(self.ci_fix.deliveries.header(&session.id).map(|waits| quiet(waits).into_any_element()));
        }
        out
    }

    /// The line that says how far it is, with the way to its session and its stop.
    fn film_status(&self, tab: &FilmTab, stage: &Stage, cx: &mut Context<Self>) -> AnyElement {
        let words = match stage {
            Stage::Ready if tab.kept.films.len() > 1 => format!("Your walkthrough is ready, in {} chapters.", tab.kept.films.len()),
            Stage::Ready => "Your film is ready.".to_string(),
            _ => stage.words_of(self.film_chapter(tab)),
        };
        let bad = matches!(stage, Stage::Failed { .. } | Stage::NotStarted(_));
        let step = stage.step().map(|step| format!("step {step} of {STEPS}"));
        let waits = self.film_waits(tab);
        let seconds = match stage {
            Stage::YourTurn => waits.map(|shown| shown.seconds),
            Stage::Looking => self.film_left(tab).and_then(|left| self.video.sheet(&left.folder).map(|sheet| sheet.seconds)),
            _ => None,
        };
        let runs = seconds.map(|seconds| format!("about {} long", glasscode_core::video::answers::length(seconds)));
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        if let Stage::Failed { try_system, .. } = stage {
            if *try_system {
                buttons.push(does(ui::primary_button("film-try-system", "Make it with this computer's voice"), &tab.worktree, Act::Again { system: true }, cx));
            }
            buttons.push(does(ui::button("film-try-again", "Try again"), &tab.worktree, Act::Again { system: false }, cx));
        }
        if *stage == Stage::YourTurn {
            // They agree with what they have before them. A film of an earlier chapter can be there.
            buttons.push(match waits.is_some_and(|shown| tab.on_screen() == Some(&shown.sheet)) {
                true => does(ui::primary_button("film-record", "Record and render"), &tab.worktree, Act::Record, cx),
                false => does(ui::primary_button("film-look", "Look at the storyboard"), &tab.worktree, Act::Chapter(None), cx),
            });
        }
        if matches!(stage, Stage::SettingUp(_) | Stage::Drawing(_) | Stage::YourTurn | Stage::Making(_)) {
            buttons.push(does(ui::button("film-stop", "Stop"), &tab.worktree, Act::Stop, cx));
        }
        if tab.film_session().is_some_and(|id| self.state.session(id).is_some()) {
            buttons.push(does(ui::button("film-see", if stage.goes_on() && !matches!(stage, Stage::Asks | Stage::YourTurn) { "See it working" } else { "See its session" }), &tab.worktree, Act::SeeIt, cx));
        }
        let said = div()
            .flex()
            .flex_col()
            .min_w_0()
            .text_size(theme::sz(13.))
            .line_height(theme::sz(19.))
            .text_color(if bad { theme::error_text() } else { theme::text() })
            .when(bad, |d| d.w_full().px(theme::sz(12.)).py(theme::sz(9.)).rounded(theme::sz(8.)).bg(theme::error_bg()))
            .children(words.lines().map(|line| div().child(line.to_string())));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(theme::sz(10.))
            .gap_y(theme::sz(8.))
            .child(said)
            .children(step.into_iter().chain(runs).map(quiet))
            .child(div().flex().flex_wrap().ml_auto().gap(theme::sz(6.)).children(buttons))
            .into_any_element()
    }

    fn film_actions(&self, tab: &FilmTab, shown: &Shelved, cx: &mut Context<Self>) -> AnyElement {
        if shown.path.is_none() {
            return quiet("Its file is gone from Glasscode's folder. Make it again to have it back.").into_any_element();
        }
        let small = shown.small.is_some().then(|| {
            let button = ui::button("film-copy-small", "Copy path of the small one").tooltip(ui::tip("GitHub takes files up to 10 MB in a comment. This copy fits."));
            does(button, &tab.worktree, Act::CopySmallPath, cx)
        });
        div()
            .flex()
            .flex_wrap()
            .gap(theme::sz(6.))
            .child(does(ui::primary_button("film-play", "Play"), &tab.worktree, Act::Play, cx))
            .child(does(ui::button("film-folder", "Show in folder"), &tab.worktree, Act::ShowInFolder, cx))
            .child(does(ui::button("film-copy", "Copy path"), &tab.worktree, Act::CopyPath, cx))
            .children(small)
            .child(does(ui::button("film-save", "Save a copy…"), &tab.worktree, Act::SaveCopy, cx))
            .into_any_element()
    }
}

/// The chapters of a walkthrough, and the storyboard of the next one, to pick what shows. Nothing
/// for one film.
fn film_chapters(tab: &FilmTab, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    let on = tab.shown()?.film.chapter.as_ref()?.number;
    let made = tab.kept.films.iter().filter_map(|one| one.film.chapter.as_ref().map(|chapter| (Some(chapter.number), format!("{}. {}", chapter.number, one.film.title))));
    let next = tab.kept.sheet.then(|| (None, tab.kept.next().map_or("New storyboard".to_string(), |part| format!("{}. Storyboard", part.number))));
    let lit = if tab.shows_sheet() { None } else { Some(on) };
    let chip = |(number, label): (Option<u32>, String), cx: &mut Context<Workspace>| does(ui::chip(("film-chapter", number.unwrap_or(0) as usize), number == lit, label).max_w_full(), &tab.worktree, Act::Chapter(number), cx);
    let chips: Vec<_> = made.chain(next).map(|one| chip(one, cx)).collect();
    Some(div().flex().flex_wrap().gap(theme::sz(6.)).children(chips).into_any_element())
}

/// The contact sheet or the film's picture: as wide as the column, and at most `high`.
fn film_picture(image: Arc<RenderImage>, high: f32) -> AnyElement {
    let size = image.size(0);
    let shape = size.width.0.max(1) as f32 / size.height.0.max(1) as f32;
    // The box has the picture's shape at every width, so its border lies on the picture.
    let frame = div().w_full().max_w(theme::sz(high * shape)).aspect_ratio(shape).rounded(theme::sz(10.)).border_1().border_color(theme::border());
    div().flex().w_full().child(frame.child(img(image).size_full().rounded(theme::sz(9.)).object_fit(ObjectFit::Contain))).into_any_element()
}

/// `words` that come back to a field in which the person `typed` since.
fn before(words: &str, typed: &str) -> String {
    if typed.trim().is_empty() { words.to_string() } else { format!("{words} {typed}") }
}

// ----- the hook --------------------------------------------------------------------------------------

/// `GLASSCODE_DEBUG_OPEN=video[:<state>][:<theme>][:<scale>]` (a debug build): the tab of the session
/// on screen, in one of its states, to look at. What it shows is made up, and is written to
/// `GLASSCODE_HOME` and to the session's worktree so that it is read as a real film is: without a
/// `GLASSCODE_HOME` of its own the hook does nothing.
///
/// The states: `form`, `voices` (the open list), `node`, `setup`, `key`, `starting`, `refused`,
/// `writing`, `asks`, `sheet`, `waiting` (for the person's word on the storyboard), `rendering`,
/// `ready`, `chapters` (a walkthrough), `next` (one whose last chapter waits for the person),
/// `changing`, `failed`, `stopped`, `missed` (what a session did while the person was away) and
/// `idle` (a worktree without a session).
#[cfg(debug_assertions)]
pub(crate) mod hook {
    use super::*;
    use glasscode_core::agents::AgentActivity;
    use glasscode_core::model::FilmRef;
    use glasscode_core::video::films::{Chapter, Film, Films, Subject};
    use glasscode_core::video::storyboard::{FOLDER, SHEET};

    const SESSION: &str = "film-of-the-hook";
    const NAME: &str = "the-cache-video";

    impl Workspace {
        pub(crate) fn open_film_hook(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
            if std::env::var_os("GLASSCODE_HOME").is_none() {
                return log::warn!("the video hook needs a GLASSCODE_HOME of its own");
            }
            let (choice, scale, state) = crate::palette_ui::parse_hook(mode);
            if choice.is_some() || scale.is_some() {
                self.set_appearance(|a| (a.theme, a.scale) = (choice.unwrap_or(a.theme), scale.unwrap_or(a.scale)), cx);
            }
            cx.spawn_in(window, async move |this, cx| {
                // The window is up, and its worktrees and its keychain are read.
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let place = this.update_in(cx, |ws, window, cx| ws.film_hook_open(&state, window, cx)).ok().flatten();
                let Some(place) = place else { return };
                let (worktree, what) = (place.clone(), state.clone());
                cx.background_spawn(async move { made_up(&worktree, &what) }).await;
                // After its own look at what films need here.
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update(cx, |ws, cx| ws.film_hook_state(&place, &state, cx));
            })
            .detach();
        }

        fn film_hook_open(&mut self, state: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<PathBuf> {
            if state == "idle" {
                let session = self.active_session()?.clone();
                let idle = self.worktrees.get(&session.project_id)?.iter().map(|worktree| worktree.path.clone()).find(|path| self.state.sessions.iter().all(|session| session.worktree != *path))?;
                self.open_film_tab(session.project_id, idle.clone(), None, window, cx);
                return Some(idle);
            }
            self.open_film_tab_here(None, window, cx);
            let place = self.film_tabs.front.as_ref()?.worktree.clone();
            if !matches!(state, "" | "form" | "voices" | "node" | "setup" | "key" | "starting" | "refused" | "missed") {
                let about = self.active_session()?.clone();
                let film = FilmRef { folder: NAME.into(), subject: Subject { kind: SubjectKind::Session, reference: about.id.clone() }, request: String::new(), session: Some(about.id.clone()), length: Length::Standard, voice: None, storyboard_first: false, storyboard_waived: false };
                self.state.sessions.retain(|session| session.id != SESSION);
                self.state.sessions.push(Session { id: SESSION.into(), title: "Film: the cache that lied".into(), agent: AgentKind::Claude, agent_session_id: None, film: Some(film), ..about });
            }
            Some(place)
        }

        fn film_hook_state(&mut self, place: &Path, state: &str, cx: &mut Context<Self>) {
            let storyboard = place.join(FOLDER).join(NAME).join("storyboard.json");
            let said = |step: u32, text: &str| {
                let job = Job::new();
                job.step(step, 3, text);
                job
            };
            let Some(tab) = self.film_tabs.get_mut(place) else { return };
            let ground = |needs: Needs| Some(Ground { needs, stays_here: false });
            match state {
                "voices" => tab.list = Some(Field::Voice),
                "node" => tab.ground = ground(Needs { node: Some(glasscode_core::video::make::node_words(None)), engine: true, ffmpeg: true, ..Needs::default() }),
                "setup" => (tab.ground, tab.voice) = (ground(Needs { engine: true, ffmpeg: true, ..Needs::default() }), Some(Reader::System)),
                "key" => tab.ground = ground(Needs::default()),
                "starting" => {
                    let job = said(2, "fetching the film engine, 40%");
                    let progress = job.progress();
                    tab.take(InHand::Starting { job, progress, full: 0., pull_request: None });
                }
                "refused" => tab.take(InHand::NotStarted("There is no Claude account yet. Add one in Settings › Accounts.".into())),
                "missed" => {
                    tab.explain(Explain::CatchUp, cx);
                    self.catch_up_hook(cx);
                }
                "" | "form" | "idle" => {}
                _ => {
                    tab.take(InHand::Session(SESSION.into()));
                    if state == "changing" {
                        tab.changed = Some(Instant::now());
                    }
                    self.activity.insert(SESSION.into(), if state == "asks" { AgentActivity::NeedsInput } else { AgentActivity::Working });
                    match state {
                        "rendering" => {
                            self.video.begin(storyboard, Some(SESSION.into()), said(2, "drawing the film, 41%"));
                            self.video.making.iter_mut().for_each(|making| making.progress = making.job.progress());
                        }
                        "failed" => {
                            let why = "Gemini could not read the film: it says the key has no more requests today.".into();
                            self.video.failed.insert(storyboard, crate::video_ops::Failure { why, chapter: None, try_system: true });
                        }
                        "waiting" | "next" => {
                            let sheet = storyboard.with_file_name(SHEET);
                            self.video.begin(storyboard, Some(SESSION.into()), said(1, WAITS));
                            self.activity.insert(SESSION.into(), AgentActivity::Idle);
                            let chapter = (state == "next").then_some(Part { number: 3, of: 3 });
                            self.video.making.iter_mut().for_each(|making| (making.waits, making.chapter) = (Some(Shown { seconds: 67., sheet: sheet.clone() }), chapter));
                        }
                        "stopped" | "ready" | "chapters" => {
                            self.activity.insert(SESSION.into(), AgentActivity::Idle);
                        }
                        _ => {}
                    }
                }
            }
            self.film_tab_look(place, cx);
            cx.notify();
        }
    }

    /// What a session and the engine would have left on the disk by `state`.
    fn made_up(worktree: &Path, state: &str) {
        let films = Films::at(&paths::root());
        let folder = worktree.join(FOLDER).join(NAME);
        let write = || -> anyhow::Result<()> {
            if matches!(state, "sheet" | "waiting" | "rendering" | "ready" | "changing" | "failed") {
                std::fs::create_dir_all(&folder)?;
                std::fs::write(folder.join("storyboard.json"), "{}")?;
                scenes(4, 3).save(folder.join(SHEET))?;
            }
            // A film, or the chapters of a walkthrough: the last one of `next` is not made yet.
            let titles = ["The cache that lied", "How the cache forgets", "Two clocks, one hour apart"];
            let made: &[&str] = match state {
                "ready" | "changing" => &titles[..1],
                "next" => &titles[..2],
                "chapters" => &titles,
                _ => &[],
            };
            for (number, title) in (1..).zip(made) {
                std::fs::create_dir_all(&films.dir)?;
                let film = Film {
                    id: format!("the-cache-{number}"),
                    title: title.to_string(),
                    teaches: "Why an old answer came back".into(),
                    subject: Subject { kind: SubjectKind::Session, reference: "s".into() },
                    request: String::new(),
                    project: None,
                    session: None,
                    film_session: Some(SESSION.into()),
                    length: Length::Standard,
                    seconds: 67.,
                    bytes: 3_100_000,
                    voice: Reader::System.key().into(),
                    draft: false,
                    chapter: matches!(state, "next" | "chapters").then(|| Chapter { group: "the-cache".into(), number, of: 3 }),
                    created: 1_790_000_000 + u64::from(number),
                };
                std::fs::write(films.film(&film.id), "no film")?;
                std::fs::write(films.small(&film.id), "no film")?;
                scenes(number, 1).save(films.picture(&film.id))?;
                films.add(film)?;
            }
            if state == "next" {
                std::fs::create_dir_all(&folder)?;
                scenes(4, 3).save(folder.join(SHEET))?;
            }
            Ok(())
        };
        if let Err(error) = write() {
            log::warn!("the video hook could not write its film: {error:#}");
        }
    }

    /// A picture with `across` by `down` scenes: blocks of colour, each with a figure in it.
    pub(crate) fn scenes(across: u32, down: u32) -> image::RgbaImage {
        let (width, height) = (1280, 720);
        image::RgbaImage::from_fn(width, height, |x, y| {
            let (wide, high) = (width / across, height / down);
            let (column, row) = (x / wide, y / high);
            let (dx, dy) = ((x % wide) as f32 / wide as f32 - 0.5, (y % high) as f32 / high as f32 - 0.55);
            if x % wide < 4 || y % high < 4 {
                return image::Rgba([250, 246, 238, 255]);
            }
            let hue = [[214, 233, 240], [246, 222, 196], [220, 235, 212]][((column + row) % 3) as usize];
            let body = (dx * dx * 6. + dy * dy * 5.) < 0.18;
            let [r, g, b] = if body { [226, 118, 74] } else { hue };
            image::Rgba([r, g, b, 255])
        })
    }
}

#[cfg(not(debug_assertions))]
impl Workspace {
    pub(crate) fn open_film_hook(&mut self, _: &str, _: &mut Window, _: &mut Context<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, worktree: &str) -> Session {
        serde_json::from_value(json!({ "id": id, "project_id": "p", "worktree": worktree, "branch": "main", "title": id, "agent": "claude", "created_at": 0 })).unwrap()
    }

    #[test]
    fn a_session_has_the_tab_of_its_worktree_or_of_the_film_it_makes() {
        let tabs = [(Path::new("/w/shop"), Some("film-1")), (Path::new("/w/other"), None)];
        let of = |session: Session| beside(tabs.iter().copied(), &session);
        assert_eq!(of(session("s-1", "/w/shop")), Some(Path::new("/w/shop")));
        // A pull request's film is made in its own worktree.
        assert_eq!(of(session("film-1", "/w/shop-video-42")), Some(Path::new("/w/shop")));
        assert_eq!(of(session("s-2", "/w/elsewhere")), None);
        assert_eq!(of(session("film-1", "/w/other")), Some(Path::new("/w/other")), "its own first");
    }

    #[test]
    fn the_tab_stays_in_front_until_a_session_is_shown() {
        let (before, at) = (Instant::now(), Instant::now() + Duration::from_secs(1));
        let front = Front { worktree: "/w/shop".into(), over: Some("s-1".into()), at };
        assert!(front.stays(Some("s-1"), Some(before)) && front.stays(Some("s-1"), None));
        assert!(!front.stays(Some("s-2"), Some(before)) && !front.stays(None, None));
        assert!(!front.stays(Some("s-1"), Some(at + Duration::from_secs(1))), "a click on its session");
        assert!(Front { over: None, ..front }.stays(None, Some(before)), "a worktree without a session");
    }

    #[test]
    fn a_session_is_at_its_start_until_it_ends_a_turn_or_says_nothing_for_long() {
        let seconds = Duration::from_secs;
        assert!(starts(seconds(5), None) && !starts(seconds(60), None));
        assert!(starts(seconds(5), Some(seconds(300))), "a turn before the person asked");
        assert!(!starts(seconds(30), Some(seconds(2))), "its turn ended since: it does not start any more");
    }

    /// Make on "This pull request", then ▶ on that pull request's page: one film. And a film that
    /// takes the place of one that starts ends that one.
    #[test]
    fn a_pull_requests_film_starts_once() {
        let arguments = |explain: Explain| Asking { explain, words: "the cache", session: Some("s-1"), since_ms: None, pull_request: Some(42), project: "p", length: Length::Quick, narrator: Narrator::Noir, voice: None, agent: "codex", storyboard_first: false }.arguments().unwrap();
        let job = Job::new();
        let starting = InHand::starting(job.clone(), &arguments(Explain::PullRequest));
        assert!(starting.starts_pull_request(42) && !starting.starts_pull_request(7));
        assert!(!InHand::starting(Job::new(), &arguments(Explain::Topic)).starts_pull_request(42), "a topic, on the branch of that pull request");
        assert!(!InHand::Session("film-1".into()).starts_pull_request(42));
        starting.give_way();
        assert!(job.cancelled());
    }

    #[test]
    fn skipping_the_key_changes_what_said_gemini() {
        let skip = |mut own: Option<Reader>, mut default: Reader| {
            let saved = skip_key(&mut own, &mut default);
            (own, default, saved)
        };
        assert_eq!(skip(None, Reader::Gemini), (None, Reader::System, true));
        // It was picked for this film: Settings said something else, and still do.
        assert_eq!(skip(Some(Reader::Gemini), Reader::None), (Some(Reader::System), Reader::None, false));
        assert_eq!(skip(Some(Reader::Gemini), Reader::System), (None, Reader::System, false));
    }

    /// The person was told of the film, and the terminal was stopped before its turn ended: that turn's
    /// end is never told, so the next one's must be.
    #[test]
    fn a_stopped_terminal_takes_along_that_its_film_was_told() {
        let source = include_str!("workspace.rs");
        let stop = &source[source.find("    pub fn stop_terminal(").unwrap()..];
        let stop = &stop[..stop.find("\n    }\n").unwrap()];
        assert!(stop.contains("self.finishes.forget(session_id);") && stop.contains("self.film_not_told(session_id);"), "{stop}");
    }

    /// The person may have begun the next sentence when the first one comes back.
    #[test]
    fn words_that_come_back_stand_before_what_was_typed_since() {
        assert_eq!((before("shorter", ""), before("shorter", "and louder")), ("shorter".into(), "shorter and louder".into()));
    }

    #[test]
    fn the_answer_to_make_settles_what_is_in_hand() {
        assert!(matches!(started(&Reply::ok("Started.", json!({ "id": "film-1" }))), InHand::Session(id) if id == "film-1"));
        assert!(matches!(started(&Reply::fail(code::FAILED, "Films need Node.js.")), InHand::NotStarted(why) if why == "Films need Node.js."));
        let stopped = Reply::Done { code: code::FAILED, text: "Cancelled.".into(), data: json!({ "status": "cancelled" }) };
        assert!(matches!(started(&stopped), InHand::None), "stopped as asked is no failure");
        assert!(refused(&Reply::ok("Sent.", json!({}))).is_none() && refused(&stopped) == Some("Cancelled."));
    }

    /// A session writes the contact sheet: what is no picture is not shown, and a large one is made
    /// smaller.
    #[test]
    fn only_a_picture_is_shown_and_no_larger_than_needed() {
        let png = |width, height| {
            let mut bytes = Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let small = to_image(&png(40, 30), PIXELS).unwrap();
        assert_eq!((small.size(0).width.0, small.size(0).height.0), (40, 30));
        assert_eq!(&small.as_bytes(0).unwrap()[..4], [3, 2, 1, 255], "blue first");
        assert_eq!(to_image(&png(3200, 1800), PIXELS).unwrap().size(0).width.0, 1600);
        assert_eq!(to_image(&png(3200, 1800), 640).unwrap().size(0).height.0, 360);
        assert!(to_image(b"no picture", PIXELS).is_none() && to_image(&png(20_000, 2), PIXELS).is_none());
    }
}
