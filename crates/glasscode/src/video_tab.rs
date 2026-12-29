//! The Show me how tab (docs/show-me-how-design.md, 6.1): a film is asked for here, and watched
//! while it is made. One tab for each worktree, beside its sessions and its files.
//!
//! It shows one thing at a time ([`Screen`]): the form, the work in progress, the storyboard that waits,
//! the film, or what became of it. What can be done at each is said in one place ([`Offer`]).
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
use glasscode_core::video::films::{CHAPTERS, Film, Length, Part, Subject, SubjectKind};
use glasscode_core::video::first_look::{Shown, WAITS};
use glasscode_core::video::shelf::{self, Shelved};
use glasscode_core::video::start::Left;
use glasscode_core::video::tab::{self, Agent, Asking, Explain, Facts, Kept, Needs, STEPS, Stage, Stamp};
use glasscode_core::video::voice::{self, Narrator, NotGemini, Reader};
use glasscode_core::{ops, paths};
use gpui::{AnyElement, AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, ObjectFit, RenderImage, ScrollHandle, SharedString, Stateful, Window, div, prelude::*};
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

/// What has a menu: a field of the form, the film's "…", and the "Details" of what is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Subject,
    Length,
    Narrator,
    Voice,
    Agent,
    More,
    Details,
}

impl Field {
    /// At the head of its menu, and when the pointer rests on it.
    fn name(self) -> &'static str {
        match self {
            Field::Subject => "Explain",
            Field::Length => "Length",
            Field::Narrator => "Narrator",
            Field::Voice => "Voice",
            Field::Agent => "Agent",
            Field::More => "More",
            Field::Details => "Details",
        }
    }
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
    /// The menu opens over what opened it: that is low in the window.
    up: bool,
    /// What opened it with the keyboard, which goes back there.
    from: Option<FocusHandle>,
    /// The list that a press outside it closed, and when: that press may be on its own button.
    closed: Option<(Field, Instant)>,
    change: Entity<TextInput>,
    /// When the person asked for a change, until there is a film with it.
    changed: Option<Instant>,
    film: InHand,
    /// Counts the films that were asked for, so that an answer to an earlier one is not taken.
    turn: u64,
    /// When the film session was started from here.
    begun: Option<Instant>,
    /// The person asked for a new film: the form shows, and the film in hand stays for later.
    composing: bool,
    /// The chapter of a walkthrough that was picked to be shown.
    chapter: Option<u32>,
    /// The picture of the contact sheet that shows large.
    large: Option<usize>,
    ground: Option<Ground>,
    kept: Kept,
    /// The film's picture, or those of its contact sheet, and the file they came from.
    picture: Option<(Stamp, Vec<Arc<RenderImage>>)>,
    /// Counts the looks at the disk.
    look: u64,
    /// The disk was asked about the film in hand.
    looked: bool,
    /// Its picture is read, and not drawn yet.
    drawing: bool,
    scroll: ScrollHandle,
    /// The keyboard is in the tab, and in no field of it.
    focus: FocusHandle,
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

    /// A film that starts at once is made as Settings say, and the fields show that.
    fn as_settings_say(&mut self) {
        (self.length, self.narrator, self.voice, self.agent, self.storyboard_first) = (None, None, None, None, None);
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

    /// Another picture than `old` shows: the window need not keep that one.
    fn show(&self, old: Option<(Stamp, Vec<Arc<RenderImage>>)>, cx: &mut Context<Workspace>) {
        for image in old.into_iter().flat_map(|(_, images)| images) {
            cx.drop_image(image, None);
        }
    }

    /// Close the open menu. The keyboard goes back to what opened it. Whether one was open.
    fn shut(&mut self, window: &mut Window, cx: &mut gpui::App) -> bool {
        if let Some(from) = self.from.take() {
            window.focus(&from, cx);
        }
        self.list.take().is_some()
    }

    /// What it explains; the empty field says what to write for it.
    fn explain(&mut self, explain: Explain, cx: &mut gpui::App) {
        self.explain = explain;
        self.words.update(cx, |words, cx| words.set_placeholder(explain.hint(), cx));
    }

    /// Another film is in hand: what is known of the one before goes.
    fn take(&mut self, film: InHand) {
        self.turn += 1;
        self.film = film;
        self.kept = Kept::default();
        (self.changed, self.begun, self.chapter, self.large) = (None, None, None, None);
        (self.looked, self.drawing) = (false, false);
        self.compose(false);
    }

    /// Show the form, or the film in hand again.
    fn compose(&mut self, composing: bool) {
        self.composing = composing;
        self.scroll.set_offset(gpui::Point::default());
    }

    fn menu_place(&self, right: bool) -> ui::MenuPlace {
        ui::MenuPlace { right, up: self.up }
    }

    fn new(project: String, worktree: PathBuf, words: Entity<TextArea>, change: Entity<TextInput>, focus: FocusHandle) -> FilmTab {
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
            up: false,
            from: None,
            closed: None,
            change,
            changed: None,
            film: InHand::None,
            turn: 0,
            begun: None,
            composing: false,
            chapter: None,
            large: None,
            ground: None,
            kept: Kept::default(),
            picture: None,
            look: 0,
            looked: false,
            drawing: false,
            scroll: ScrollHandle::new(),
            focus,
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
    /// Open or close a menu.
    List(Field),
    Narrator(Narrator),
    Voice(Reader),
    Agent(AgentKind),
    /// Tick "Show me the storyboard first", or take the tick away.
    StoryboardFirst(bool),
    Make,
    /// Show the form, for a new film.
    New,
    /// Show the film in hand again.
    Back,
    /// Show the film that this session made before.
    Earlier(String),
    /// Stop the setting up, or the render.
    Stop,
    /// "Record and render": the person agrees with the storyboard.
    Record,
    /// Show this chapter; None: the storyboard of the next one.
    Chapter(Option<u32>),
    /// Ask the film's session for a chapter that is missing.
    MakeChapter(Part),
    /// Show this picture of the contact sheet large; None: all of them.
    Large(Option<usize>),
    GetNode,
    /// Settings, where a Gemini key is saved.
    AddKey,
    /// Go on without a Gemini key.
    SkipKey,
    SeeIt,
    Play,
    ShowInFolder,
    CopyPath,
    CopySmallPath,
    SaveCopy,
    Delete,
    Change,
    /// Render the storyboard once more, as it was asked for or with this computer's voice.
    Again { system: bool },
}

/// `element` does `act` in the tab of `worktree`.
fn does(element: Stateful<Div>, worktree: &Path, act: Act, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let worktree = worktree.to_path_buf();
    element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
        if let (Act::List(_), Some(tab)) = (&act, this.film_tabs.get_mut(&worktree)) {
            tab.up = event.position().y > window.viewport_size().height * 0.68;
            tab.from = window.focused(cx).filter(|_| matches!(event, ClickEvent::Keyboard(_)));
        }
        this.film_act(&worktree, act.clone(), window, cx)
    }))
}

impl Workspace {
    fn film_act(&mut self, worktree: &Path, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let default = self.state.film_defaults.voice;
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        cx.notify();
        if !matches!(act, Act::List(_)) {
            tab.shut(window, cx);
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
            Act::New | Act::Back => {
                tab.compose(act == Act::New);
                let to = if act == Act::New { tab.words.read(cx).focus_handle(cx) } else { tab.focus.clone() };
                window.focus(&to, cx);
                self.film_ground_look(worktree, cx);
            }
            Act::Earlier(session) => {
                if tab.film_session() == Some(session.as_str()) {
                    tab.compose(false);
                } else {
                    tab.film.give_way();
                    tab.take(InHand::Session(session));
                }
                self.film_tab_look(worktree, cx);
            }
            Act::Large(at) => tab.large = at,
            Act::Chapter(number) => {
                (tab.chapter, tab.large) = (number, None);
                self.film_tab_look(worktree, cx);
            }
            Act::Record => self.film_record(worktree, cx),
            Act::List(field) => {
                let just_closed = tab.closed.take().is_some_and(|(closed, at)| closed == field && at.elapsed() < Duration::from_millis(400));
                tab.list = if tab.list == Some(field) || just_closed { None } else { Some(field) };
            }
            Act::Make => self.film_make(worktree, window, cx),
            Act::Stop => self.film_stop(worktree),
            Act::MakeChapter(part) => self.film_change(worktree, format!("Make chapter {} of {} now.", part.number, part.of), window, cx),
            Act::AddKey => {
                self.open_settings(crate::settings_ui::Section::Integrations, window, cx);
                // Its card is the last one there.
                self.settings_to_the_end();
            }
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
            Act::Delete => {
                if let Some(id) = tab.shown().map(|shown| shown.film.id.clone()) {
                    self.film_do(&id, shelf::Deed::Delete, window, cx);
                }
            }
            Act::Change => {
                let words = tab.change.read(cx).text().trim().to_string();
                if !words.is_empty() {
                    tab.change.update(cx, |change, cx| change.set_text("", cx));
                    self.film_change(worktree, words, window, cx);
                }
            }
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
        (tab.session, tab.pull_request, tab.composing) = (about, None, false);
        match film.or(earlier.filter(|_| matches!(tab.film, InHand::None))) {
            Some(film) if tab.film_session() != Some(&film) => tab.take(InHand::Session(film)),
            _ => {}
        }
        // The form is ready for words. A film has nothing to type in at first.
        let to = if matches!(tab.film, InHand::None | InHand::NotStarted(_)) { tab.words.read(cx).focus_handle(cx) } else { tab.focus.clone() };
        window.focus(&to, cx);
        self.film_tab_look(&place, cx);
    }

    /// "New film": the form of the tab that "Show me how…" opens here, also when a film is in hand.
    pub(crate) fn open_film_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_film_tab_here(None, window, cx);
        if let Some(front) = self.film_tabs.front.as_ref().map(|front| front.worktree.clone()) {
            self.film_act(&front, Act::New, window, cx);
        }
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
            tab.compose(true);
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
        (tab.pull_request, tab.composing) = (Some(number), false);
        if session.is_some() {
            tab.session = session;
        }
        tab.as_settings_say();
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

    /// ▶ Catch me up over a session: a film of what it did while the person was away starts at once, as
    /// Settings say, and the tab shows how far it is.
    pub(crate) fn film_catch_up(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(id).cloned().filter(|_| self.visits.missed_of(id).is_some()) else { return };
        self.open_film_tab(session.project_id, session.worktree.clone(), Some(session.id), window, cx);
        let Some(tab) = self.film_tabs.get_mut(&session.worktree) else { return };
        if matches!(tab.film, InHand::Starting { .. }) {
            return self.show_toast("Another film starts here now. Try again once its session is there.", cx);
        }
        tab.explain(Explain::CatchUp, cx);
        tab.as_settings_say();
        self.film_start_plain(&session.worktree, "", window, cx);
    }

    /// Start the film the tab's fields say, about `words`.
    fn film_start_plain(&mut self, worktree: &Path, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        let asking = self.film_asking(tab, words);
        let explain = asking.explain;
        // One of this worktree: a topic is explained where it was asked.
        let asked_in = asking.asked_in().and_then(|id| self.state.session(id)).filter(|session| session.worktree == worktree).map(|session| session.id.clone());
        match asking.arguments() {
            Ok(arguments) => {
                // The strip has nothing more to offer.
                if let Some(id) = tab.session.clone().filter(|_| explain == Explain::CatchUp) {
                    self.visits.put_away(&id);
                }
                self.film_start(worktree, arguments, asked_in, window, cx);
            }
            // The form says what is missing.
            Err(_) => {
                if let Some(tab) = self.film_tabs.get_mut(worktree) {
                    tab.compose(true);
                    window.focus(&tab.words.read(cx).focus_handle(cx), cx);
                }
            }
        }
    }

    /// The film that the tab's fields say, about `words`.
    fn film_asking<'a>(&'a self, tab: &'a FilmTab, words: &'a str) -> Asking<'a> {
        let defaults = &self.state.film_defaults;
        Asking {
            explain: tab.explain.lit(&self.film_choices(tab)),
            words,
            session: self.film_about(tab).map(|session| session.id.as_str()),
            since_ms: self.film_missed(tab).map(|missed| missed.since_ms),
            pull_request: self.film_pull(tab),
            project: &tab.project,
            length: tab.length.unwrap_or(defaults.length),
            narrator: tab.narrator.unwrap_or(defaults.narrator),
            voice: tab.voice,
            agent: agent_word(self.film_agent(&tab.worktree)),
            storyboard_first: tab.storyboard_first.unwrap_or(defaults.storyboard_first),
        }
    }

    /// The tab with the film that the film session `id` makes, in front.
    pub(crate) fn film_tab_of(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.state.session(id).cloned() {
            self.open_film_tab(session.project_id, session.worktree, Some(session.id), window, cx);
        }
    }

    /// Where the tab of `film` is: the one that has it in hand, that of a session of it that is still
    /// there, or its project's. None for a film that no session made, or whose project was removed.
    pub(crate) fn film_place(&self, film: &Film) -> Option<(String, PathBuf)> {
        let maker = film.film_session.as_deref()?;
        if let Some(tab) = self.film_tabs.tabs.iter().find(|tab| tab.film_session() == Some(maker)) {
            return Some((tab.project.clone(), tab.worktree.clone()));
        }
        let session = [Some(maker), film.session.as_deref()].into_iter().flatten().find_map(|id| self.state.session(id));
        let project = || self.state.project(film.project.as_deref()?).map(|project| (project.id.clone(), project.root.clone()));
        session.map(|session| (session.project_id.clone(), session.worktree.clone())).or_else(project)
    }

    /// Show `film` in its tab, also when its session was closed. False when it has none
    /// ([`Workspace::film_place`]).
    pub(crate) fn open_film_in_tab(&mut self, film: &Film, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((project, place)) = self.film_place(film) else { return false };
        let maker = film.film_session.clone().unwrap_or_default();
        let about = film.session.clone().filter(|id| self.state.session(id).is_some());
        let beside = self.state.session(&maker).map(|session| session.id.clone()).or_else(|| about.clone());
        self.film_tab_show(project, &place, beside, window, cx);
        let Some(tab) = self.film_tabs.get_mut(&place) else { return false };
        if tab.film_session() != Some(maker.as_str()) {
            tab.film.give_way();
            tab.take(InHand::Session(maker));
            tab.session = about;
        }
        tab.compose(false);
        tab.chapter = film.chapter.as_ref().map(|chapter| chapter.number);
        window.focus(&tab.focus, cx);
        self.film_tab_look(&place, cx);
        true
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
        let words = cx.new(|cx| TextArea::new(Explain::Session.hint(), 3, cx).bare().reached());
        let change = cx.new(|cx| TextInput::new(CHANGE, cx).bare().reached());
        let (make, send) = (worktree.clone(), worktree.clone());
        cx.subscribe_in(&words, window, move |this: &mut Workspace, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit => this.film_act(&make, Act::Make, window, cx),
            // Make film waits for the first word of a topic.
            InputEvent::Changed => cx.notify(),
            InputEvent::Cancel => this.film_escape(&make, window, cx),
        })
        .detach();
        cx.subscribe_in(&change, window, move |this: &mut Workspace, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit => this.film_act(&send, Act::Change, window, cx),
            InputEvent::Changed => cx.notify(),
            InputEvent::Cancel => this.film_escape(&send, window, cx),
        })
        .detach();
        FilmTab::new(project, worktree, words, change, cx.focus_handle())
    }

    /// The tab comes in front of the session on screen, and of a file there.
    pub(crate) fn film_tab_to_front(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let over = self.active_session().map(|session| session.id.clone());
        self.film_tabs.bring_to_front(worktree, over.as_deref());
        self.gh.files.tabs.session_to_front();
        self.close_drawer();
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

    /// Start a film session with `video.make`, as the person who stands in `worktree`, and for a topic
    /// in the session `asked_in`.
    fn film_start(&mut self, worktree: &Path, arguments: Value, asked_in: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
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
        let caller = Caller { cwd: Some(worktree.to_path_buf()), session: asked_in, ..Caller::you() };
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
    fn film_change(&mut self, worktree: &Path, words: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.film_tabs.get(worktree) else { return };
        let Some(id) = tab.film_session().map(str::to_string) else { return };
        let (message, follower) = match self.film_left(tab) {
            Some(left) => self.video.change(&left.session, &left.folder, &words),
            None => (words.clone(), None),
        };
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        tab.changed = Some(Instant::now());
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
            let bytes = kept.picture.as_mut().and_then(|picture| picture.bytes.take());
            Some((film, kept, bytes, waits.is_some()))
        });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let Some((film, kept, bytes, waits)) = task.await else { return };
            let _ = this.update(cx, |ws, cx| {
                let there = ws.state.session(&film).is_some();
                let Some(tab) = ws.film_tabs.get_mut(&worktree).filter(|tab| tab.look == look && tab.turn == turn) else { return };
                // Its film was deleted, and its session is closed: nothing is left to show.
                if !tab.kept.films.is_empty() && kept.films.is_empty() && !there {
                    tab.take(InHand::None);
                    return cx.notify();
                }
                tab.looked = true;
                if matches!(tab.film, InHand::None) {
                    tab.film = InHand::Session(film);
                }
                // The change that was asked for is in this one.
                let made = |kept: &Kept| kept.films.iter().map(|one| (one.film.id.clone(), one.film.created)).collect::<Vec<_>>();
                if !tab.kept.films.is_empty() && made(&kept) != made(&tab.kept) {
                    tab.changed = None;
                }
                // The one before stays until this one is drawn, when it is of the same file.
                let stays = kept.picture.as_ref().is_some_and(|picture| tab.picture.as_ref().is_some_and(|(stamp, _)| stamp.0 == picture.stamp.0));
                let old = if stays { None } else { tab.picture.take() };
                (tab.kept, tab.drawing) = (kept, bytes.is_some());
                tab.show(old, cx);
                let words = if tab.kept.films.is_empty() && !tab.kept.sheet { "Tell it how to go on…" } else { CHANGE };
                tab.change.update(cx, |change, cx| change.set_placeholder(words, cx));
                cx.notify();
            });
            // A large sheet takes a while to draw. What the film is shows before that.
            let Some(bytes) = bytes else { return };
            let drawn = cx.background_spawn(async move { to_images(&bytes, PIXELS) }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(tab) = ws.film_tabs.get_mut(&worktree).filter(|tab| tab.look == look && tab.turn == turn) else { return };
                tab.drawing = false;
                tab.kept.unseen |= waits && drawn.is_none();
                let old = match (&tab.kept.picture, drawn) {
                    (Some(picture), Some(images)) => {
                        // The large one was of the pictures before.
                        tab.large = None;
                        tab.picture.replace((picture.stamp.clone(), images))
                    }
                    _ => tab.picture.take(),
                };
                tab.show(old, cx);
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
            making: making.map(|making| making.says()),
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
    Some(drawn(read_png(bytes)?, most))
}

/// As [`to_image`], and a contact sheet as the pictures that are on it ([`cut`]).
fn to_images(bytes: &[u8], most: u32) -> Option<Vec<Arc<RenderImage>>> {
    let picture = read_png(bytes)?;
    // A sheet has no see-through part, so nothing of it is lost here.
    let sheet = picture.to_rgba8();
    Some(match cut(&sheet) {
        Some(pictures) => pictures.into_iter().map(|picture| drawn(picture.into(), most)).collect(),
        None => vec![drawn(picture, most)],
    })
}

fn read_png(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(16_384), Some(16_384));
    reader.limits(limits);
    reader.decode().inspect_err(|error| log::warn!("films: a picture is not shown: {error}")).ok()
}

fn drawn(picture: image::DynamicImage, most: u32) -> Arc<RenderImage> {
    let picture = if picture.width() > most || picture.height() > most { picture.thumbnail(most, most) } else { picture };
    let mut pixels = picture.into_rgba8();
    // The window wants blue first.
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

// ----- what shows -----------------------------------------------------------------------------------

/// What the tab shows. One of them at a time: work in progress and a film never stand under the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    /// What a new film is to explain.
    Compose,
    /// The film in hand is not read from the disk yet.
    Opening,
    Working,
    /// The storyboard waits for the person.
    YourTurn,
    Ready,
    /// Nobody works on it any more, and it is not whole.
    Ended,
}

impl Screen {
    /// `composing`: the person asked for a new film. `looked`: the disk was asked about the one in
    /// hand, so a film that is not there is not there.
    fn of(stage: &Stage, composing: bool, looked: bool) -> Screen {
        if composing {
            return Screen::Compose;
        }
        match stage {
            Stage::Nothing | Stage::NotStarted(_) => Screen::Compose,
            Stage::SettingUp(_) | Stage::Writing | Stage::Asks | Stage::Looking | Stage::Drawing(_) | Stage::Making(_) | Stage::Changing => Screen::Working,
            Stage::YourTurn => Screen::YourTurn,
            Stage::Ready => Screen::Ready,
            Stage::Stopped(_) if !looked => Screen::Opening,
            Stage::Failed { .. } | Stage::Stopped(_) => Screen::Ended,
        }
    }
}

/// What the actions of a stage depend on besides the stage.
#[derive(Clone, Copy, Debug, Default)]
struct Have {
    /// The film's session is not closed.
    session: bool,
    /// The film's file is there.
    file: bool,
    /// The storyboard that waits is the one the person has before them.
    before_them: bool,
    /// The film was asked for in this tab, whose fields still say what for.
    asked_here: bool,
}

/// What can be done now: the next step, which has the one filled button, and the quiet ones.
#[derive(Debug, Default, PartialEq)]
struct Offer {
    main: Option<Act>,
    quiet: Vec<Act>,
}

impl Offer {
    fn of(stage: &Stage, have: Have) -> Offer {
        let see = have.session.then_some(Act::SeeIt);
        let offer = |main: Option<Act>, quiet: &[Option<Act>]| Offer { main, quiet: quiet.iter().flatten().cloned().collect() };
        match stage {
            // The form has Make film.
            Stage::Nothing | Stage::NotStarted(_) => Offer::default(),
            Stage::SettingUp(_) => offer(None, &[Some(Act::Stop)]),
            Stage::Writing | Stage::Looking | Stage::Changing => offer(None, &[see]),
            Stage::Drawing(_) | Stage::Making(_) => offer(None, &[see, Some(Act::Stop)]),
            Stage::Asks => offer(see, &[]),
            // They agree with what they have before them. A film of an earlier chapter can be there.
            Stage::YourTurn => offer(Some(if have.before_them { Act::Record } else { Act::Chapter(None) }), &[Some(Act::Stop), see]),
            Stage::Ready => offer(Some(if have.file { Act::Play } else { Act::New }), &[]),
            // This computer's voice is the way on when Gemini did not read it.
            Stage::Failed { try_system, .. } => offer(Some(Act::Again { system: *try_system }), &[see, try_system.then_some(Act::Again { system: false })]),
            Stage::Stopped(_) => offer(Some(see.unwrap_or(if have.asked_here { Act::Make } else { Act::New })), &[]),
        }
    }
}

/// The names of the steps ([`STEPS`]).
const STEP_NAMES: [&str; STEPS as usize] = ["Set up", "Story", "Pictures", "Film"];

/// The step the row of steps is at, from 0. A question, and a change that is written, are of the story.
fn step_of(stage: &Stage) -> usize {
    stage.step().unwrap_or(2).clamp(1, STEPS) as usize - 1
}

/// The voice as its pill says it; the menu has its whole name.
fn voice_word(reader: Reader) -> &'static str {
    match reader {
        Reader::Gemini => "Gemini",
        Reader::System => "Computer voice",
        Reader::None => "No voice",
    }
}

/// How long a film of `length` gets. Its name says it of the one that has no number.
fn long(length: Length) -> Option<String> {
    let time = match length.seconds()? {
        seconds if seconds < 60 => format!("{seconds} s"),
        seconds => format!("{} min", seconds / 60),
    };
    Some(if length == Length::Walkthrough { format!("up to {time}, or {CHAPTERS} chapters") } else { format!("about {time}") })
}

// ----- the look ------------------------------------------------------------------------------------

/// One choice of a field's menu: its name, what else is to be said of it, whether it is lit, and what
/// a click does.
struct Choice {
    label: SharedString,
    note: Option<SharedString>,
    on: bool,
    act: Option<Act>,
}

impl Choice {
    fn new(label: impl Into<SharedString>, on: bool, act: Act) -> Choice {
        Choice { label: label.into(), note: None, on, act: Some(act) }
    }
}

pub(crate) fn quiet(words: impl Into<SharedString>) -> Div {
    div().text_size(theme::sz(12.)).line_height(theme::sz(17.)).text_color(theme::card_soft_text()).child(words.into())
}

/// A quiet line under the form, with what can be done about it.
fn aside(words: impl Into<SharedString>, links: Vec<AnyElement>) -> AnyElement {
    quiet("").flex().flex_wrap().items_center().gap_x(theme::sz(4.)).px(theme::sz(2.)).child(div().min_w_0().child(words.into())).children(links).into_any_element()
}

/// The one large line of a stage, what is known of the film under it, and at the right end what leads
/// away from it.
fn head(title: impl Into<SharedString>, facts: Option<String>, away: Option<AnyElement>) -> AnyElement {
    let words = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(theme::sz(2.))
        .child(div().text_size(theme::sz(17.)).line_height(theme::sz(24.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(title.into()))
        .children(facts.filter(|facts| !facts.is_empty()).map(quiet));
    div().flex().items_start().gap(theme::sz(12.)).child(words).children(away).into_any_element()
}

impl Workspace {
    /// The tab of `worktree`, in the column a session and a file have.
    pub(crate) fn render_film_tab(&self, worktree: &Path, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.film_tabs.get(worktree) else { return div().into_any_element() };
        let stage = self.film_stage(worktree);
        let screen = Screen::of(&stage, tab.composing, tab.looked);
        let parts = match screen {
            Screen::Compose => self.film_form(tab, &stage, window, cx),
            Screen::Opening => vec![crate::motion::skeleton("film-opening-title", 220., 20.).into_any_element(), ui::picture_waits("film-opening", 12.).into_any_element()],
            Screen::Working | Screen::YourTurn | Screen::Ready | Screen::Ended => self.film_in_hand(tab, &stage, screen, window, cx),
        };
        let column = || div().flex().flex_col().w_full().max_w(theme::sz(COLUMN)).mx_auto().px(theme::sz(18.));
        let body = column().pt(theme::sz(18.)).pb(theme::sz(28.)).gap(theme::sz(16.)).children(parts);
        // What the person decides stays in view, however long the storyboard is.
        let dock = (screen == Screen::YourTurn).then(|| div().flex_none().border_t_1().border_color(theme::border()).child(column().py(theme::sz(12.)).gap(theme::sz(8.)).children(self.film_dock(tab, &stage, window, cx))));
        let place = worktree.to_path_buf();
        backdrop::glass_strong(theme::sz(14.))
            .when(theme::is_light(), |d| d.shadow_md())
            .track_focus(&tab.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| this.film_key_down(&place, event, window, cx)))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.film_head(tab))
            .child(div().relative().flex().flex_1().min_h_0().overflow_hidden().child(ui::scroll_area("film-tab", &tab.scroll, crate::motion::fade_in(("film-screen", screen as usize), body))))
            .children(dock)
            .into_any_element()
    }

    /// Esc closes the menu that is open, and then the large picture.
    fn film_escape(&mut self, worktree: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.film_tabs.get_mut(worktree)
            && (tab.shut(window, cx) || tab.large.take().is_some())
        {
            cx.notify();
        }
    }

    /// Tab goes from control to control, and the arrows through an open menu, or through the pictures
    /// while one of them is large.
    fn film_key_down(&mut self, worktree: &Path, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ui::tab_moves(event, window, cx) {
            return;
        }
        let Some(tab) = self.film_tabs.get_mut(worktree) else { return };
        let shown = tab.large.zip(tab.picture.as_ref().map(|(_, pictures)| pictures.len()));
        match (event.keystroke.key.as_str(), shown) {
            ("escape", _) if tab.list.is_some() || tab.large.is_some() => self.film_escape(worktree, window, cx),
            // Only a menu that the keyboard opened has it.
            ("down", _) if tab.list.is_some() && tab.from.is_some() => window.focus_next(cx),
            ("up", _) if tab.list.is_some() && tab.from.is_some() => window.focus_prev(cx),
            ("left", Some((at, _))) if at > 0 => tab.large = Some(at - 1),
            ("right", Some((at, of))) if at + 1 < of => tab.large = Some(at + 1),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The keyboard stands in the tab while it is in front, so that Tab moves in it. Fields, menus and
    /// dialogs that have it keep it.
    pub(crate) fn film_tab_keys(&mut self, worktree: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_none()
            && self.palette.is_none()
            && self.focus_handle_ref().is_focused(window)
            && let Some(tab) = self.film_tabs.get(worktree)
        {
            self.films.keys = true;
            window.focus(&tab.focus, cx);
        }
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

    /// `act` as a button: the filled one, or a quiet one.
    fn film_button(&self, tab: &FilmTab, stage: &Stage, act: &Act, main: bool, cx: &mut Context<Self>) -> AnyElement {
        let (id, glyph, words): (_, Option<&'static [u8]>, _) = match act {
            Act::SeeIt if *stage == Stage::Asks => ("film-see", None, "Answer in its session"),
            Act::SeeIt => ("film-see", None, "See its session"),
            Act::Stop => ("film-stop", None, "Stop"),
            Act::Record => ("film-record", None, "Record and render"),
            Act::Chapter(_) => ("film-look", None, "Look at the storyboard"),
            Act::Play => ("film-play", Some(icons::PLAY), "Play"),
            Act::New => ("film-new", Some(icons::PLUS), "New film"),
            Act::Make => ("film-make-again", None, "Make it again"),
            Act::Again { system: true } => ("film-try-system", None, "Use this computer's voice"),
            Act::Again { system: false } => ("film-try-again", Some(icons::REFRESH), "Try again"),
            // The others have controls of their own.
            _ => return div().into_any_element(),
        };
        // Beside the title, and beside the filled button, a narrow tab has room for a sign.
        let sign = match act {
            Act::New => Some(icons::PLUS),
            Act::SeeIt if *stage == Stage::YourTurn => Some(icons::SESSIONS),
            _ => None,
        };
        let button = match sign.filter(|_| self.film_room() < TIGHT) {
            _ if main => ui::main_button(id, glyph, words),
            Some(sign) => ui::quiet_icon(id, sign, words).border_color(theme::button_edge()),
            None => ui::quiet_button(id, glyph, words),
        };
        does(button, &tab.worktree, act.clone(), cx).into_any_element()
    }

    // ----- the form ----------------------------------------------------------------------------------

    /// What a new film is to explain, in one card: what it is about, the words, and under them how it is
    /// made.
    fn film_form(&self, tab: &FilmTab, stage: &Stage, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let needs = tab.ground.as_ref().map(|ground| &ground.needs);
        let mut out = Vec::new();
        let back = (tab.composing && !matches!(tab.film, InHand::None)).then(|| {
            let words = if stage.goes_on() { "Back to the film being made" } else { "Back to the film" };
            let button = if self.film_room() < TIGHT { ui::quiet_icon("film-back", icons::BACK, words).border_color(theme::button_edge()) } else { ui::quiet_button("film-back", Some(icons::BACK), words) };
            does(button, &tab.worktree, Act::Back, cx).into_any_element()
        });
        out.push(head("What should the film explain?", None, back));
        // Without Node.js nothing can be made, and nothing else matters before that. So it is with an
        // ffmpeg where there is none to fetch.
        let first = needs.and_then(Needs::first);
        if let Some(words) = first {
            let get = needs.is_some_and(|needs| needs.node.is_some()).then(|| does(ui::main_button("film-node", Some(icons::OPEN_OUTSIDE), "Get Node.js"), &tab.worktree, Act::GetNode, cx).into_any_element());
            out.push(ui::notice(ui::Tone::Attention, words.to_string(), None, get.into_iter().collect()).into_any_element());
        } else if let Stage::NotStarted(why) = stage {
            out.push(ui::notice(ui::Tone::Bad, "The film did not start.", Some(why.clone().into()), Vec::new()).into_any_element());
        }
        out.push(self.film_card_of_form(tab, first.is_some(), window, cx));
        let mut asides = self.film_asides(tab, first.is_some(), cx);
        if !asides.is_empty() {
            out.push(div().flex().flex_col().gap(theme::sz(4.)).children(asides.drain(..)).into_any_element());
        }
        out.extend(self.film_earlier(tab, cx));
        out
    }

    fn film_card_of_form(&self, tab: &FilmTab, blocked: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let defaults = &self.state.film_defaults;
        let choices = self.film_choices(tab);
        let explain = tab.explain.lit(&choices);
        let named = |choice: Explain| match choice {
            Explain::PullRequest => self.film_pull(tab).map_or(choice.label().to_string(), |number| format!("{} (#{number})", choice.label())),
            _ => choice.label().to_string(),
        };
        let subjects = choices
            .iter()
            .map(|&choice| Choice {
                note: self.film_missed(tab).filter(|_| choice == Explain::CatchUp).map(|missed| format!("{} {}", missed.turns, if missed.turns == 1 { "turn" } else { "turns" }).into()),
                ..Choice::new(named(choice), choice == explain, Act::Explain(choice))
            })
            .collect();
        let glyph = match explain {
            Explain::Session => icons::SESSIONS,
            Explain::CatchUp => icons::ACTIVITY,
            Explain::Branch => icons::BRANCH,
            Explain::PullRequest => icons::PULL_REQUEST,
            Explain::Topic => icons::SEARCH,
        };
        let mark = |glyph| icons::icon(glyph, theme::sz(14.), theme::sz(14.), theme::text_soft()).into_any_element();
        let subject = self.film_field(tab, Field::Subject, Some(mark(glyph)), named(explain).into(), subjects, cx);

        let chosen = tab.length.unwrap_or(defaults.length);
        let lengths = Length::ALL.into_iter().map(|one| Choice { note: long(one).map(Into::into), ..Choice::new(one.label(), one == chosen, Act::Length(one)) }).collect();
        let narrator = tab.narrator.unwrap_or(defaults.narrator);
        let narrators = Narrator::ALL.into_iter().map(|one| Choice::new(one.label(), one == narrator, Act::Narrator(one))).collect();
        let (reader, voices) = self.film_voices(tab);
        let agent = self.film_agent(&tab.worktree);
        let agents = self.film_agents();
        // With one agent there is nothing to pick.
        let agents = (agents.len() > 1).then(|| agents.into_iter().map(|one| Choice::new(one.name(), one == agent, Act::Agent(one))).collect());
        // In a narrow tab the voice and the agent are a sign each, and the row stays one row.
        let tight = self.film_room() < TIGHT;
        let pills = div()
            .flex()
            .max_w_full()
            .min_w_0()
            .items_center()
            .gap(theme::sz(if tight { 0. } else { 2. }))
            .child(self.film_field(tab, Field::Length, None, chosen.label().into(), lengths, cx))
            .child(self.film_field(tab, Field::Narrator, None, narrator.label().into(), narrators, cx))
            .child(self.film_field(tab, Field::Voice, tight.then(|| mark(icons::VOLUME)), if tight { "" } else { voice_word(reader) }.into(), voices, cx))
            .children(agents.map(|agents| self.film_field(tab, Field::Agent, Some(icons::brand(icons::agent_brand(agent), 14.)), if tight { "" } else { agent.name() }.into(), agents, cx)));

        let first = tab.storyboard_first.unwrap_or(defaults.storyboard_first);
        let tick = div()
            .id("film-storyboard-first")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(7.))
            .h(theme::sz(ui::COMPACT))
            .px(theme::sz(4.))
            .rounded(theme::sz(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .text_size(theme::sz(12.5))
            .text_color(theme::text_soft())
            .hover(|s| s.text_color(theme::text()))
            .tooltip(ui::tip("You see the pictures before anything is recorded, and can ask for a change."))
            .child(ui::checkbox("film-storyboard-first-box", first))
            .child("Storyboard first");
        let tick = does(ui::reach(tick), &tab.worktree, Act::StoryboardFirst(!first), cx);
        let words = tab.words.read(cx).text();
        let make = if matches!(tab.film, InHand::Starting { .. }) {
            ui::main_button_off("film-make", "Starting…").tooltip(ui::tip("Another film starts here now. Try again once its session is there."))
        } else if blocked {
            ui::main_button_off("film-make", "Make film").tooltip(ui::tip("Something is missing on this computer first: the line over the form says what."))
        } else if let Err(missing) = self.film_asking(tab, &words).arguments() {
            ui::main_button_off("film-make", "Make film").tooltip(ui::tip(missing))
        } else {
            let keys = crate::keymap::label(&crate::text_area::Submit);
            does(ui::main_button("film-make", None, "Make film"), &tab.worktree, Act::Make, cx).tooltip(ui::tip(format!("Make film  {keys}")))
        };
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(theme::sz(8.))
            .gap_y(theme::sz(6.))
            .p(theme::sz(8.))
            .border_t_1()
            .border_color(theme::border())
            .child(pills)
            .child(div().flex().flex_none().items_center().ml_auto().gap(theme::sz(10.)).child(tick).child(make));
        let focused = tab.words.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .rounded(theme::sz(14.))
            .border_1()
            .border_color(if focused { theme::border_strong() } else { theme::border() })
            .bg(theme::raised())
            .when(theme::is_light(), |d| d.shadow_sm())
            .child(div().flex().px(theme::sz(8.)).pt(theme::sz(8.)).child(subject))
            .child(div().px(theme::sz(16.)).pt(theme::sz(6.)).pb(theme::sz(10.)).child(tab.words.clone()))
            .child(bar)
            .into_any_element()
    }

    /// The quiet lines under the form: what is still to be said, who reads the film when that is not who
    /// was meant to, and what the first film fetches.
    fn film_asides(&self, tab: &FilmTab, blocked: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let words = tab.words.read(cx).text();
        if let Err(missing) = self.film_asking(tab, &words).arguments() {
            out.push(aside(missing, Vec::new()));
        }
        if blocked {
            return out;
        }
        let gemini = tab.voice.unwrap_or(self.state.film_defaults.voice) == Reader::Gemini;
        if gemini && tab.ground.as_ref().is_some_and(|ground| ground.stays_here) {
            out.push(aside(NotGemini::StaysHere.to_string(), Vec::new()));
        } else if self.film_wants_key(tab) {
            let add = does(ui::word_link("film-add-key", "Add a key").whitespace_nowrap(), &tab.worktree, Act::AddKey, cx).into_any_element();
            let keep = does(ui::word_link("film-skip-key", "Keep this voice").whitespace_nowrap(), &tab.worktree, Act::SkipKey, cx).tooltip(ui::tip("This computer's voice reads your films from now on. You can change it in Settings.")).into_any_element();
            out.push(aside("Read by this computer's voice. Gemini sounds better.", vec![add, keep]));
        }
        if let Some((short, whole)) = tab.ground.as_ref().and_then(|ground| ground.needs.fetches_in_short().zip(ground.needs.fetches())) {
            let link = does(ui::opens(ui::word_link("film-details", "Details"), tab.list == Some(Field::Details)), &tab.worktree, Act::List(Field::Details), cx);
            let more = (tab.list == Some(Field::Details)).then(|| self.film_menu(tab, Field::Details, 320., vec![quiet(whole).p(theme::sz(8.)).into_any_element()], cx));
            out.push(aside(short, vec![ui::below(link, more, tab.menu_place(false)).into_any_element()]));
        }
        out
    }

    /// The films there are of this session or of this worktree's project, small: a click shows one here.
    fn film_earlier(&self, tab: &FilmTab, cx: &mut Context<Self>) -> Option<AnyElement> {
        const WIDE: f32 = 136.;
        let of = |film: &Film| match (&tab.session, film.session.as_ref()) {
            (Some(here), about) => about == Some(here),
            (None, None) => film.project.as_deref() == Some(tab.project.as_str()),
            (None, Some(_)) => false,
        };
        let mut seen = std::collections::HashSet::new();
        let room = ((self.film_room() + 8.) / (WIDE + 8.)).floor().clamp(1., 5.) as usize;
        let tiles: Vec<_> = self
            .films_cards()
            .into_iter()
            .filter(|card| of(&card[0].film))
            .filter_map(|card| Some((card[0].film.film_session.clone().filter(|maker| seen.insert(maker.clone()))?, card)))
            .take(room)
            .map(|(maker, card)| {
                let film = &card[0].film;
                let group = SharedString::from(format!("film-earlier-{}", film.id));
                let tile = div()
                    .id(group.clone())
                    .group(group.clone())
                    .w(theme::sz(WIDE))
                    .rounded(theme::sz(8.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .tooltip(ui::tip(film.title.clone()))
                    .child(self.film_thumb_box(&film.id, 7., cx).child(div().absolute().inset_0().group_hover(group, |s| s.bg(gpui::black().opacity(0.18)))).child(ui::picture_badge(glasscode_core::video::answers::length(shelf::seconds(&card)))));
                does(ui::reach(tile), &tab.worktree, Act::Earlier(maker), cx)
            })
            .collect();
        (!tiles.is_empty()).then(|| {
            let name = quiet("Earlier films").font_weight(FontWeight::MEDIUM);
            div().flex().flex_col().gap(theme::sz(8.)).pt(theme::sz(8.)).child(name).child(div().flex().gap(theme::sz(8.)).children(tiles)).into_any_element()
        })
    }

    /// The width of the column, as at 100 %.
    fn film_room(&self) -> f32 {
        // The centre's margins, the card's edges and the column's padding.
        (self.centre_width() - 2. * 12. - 2. - 2. * 18.).min(COLUMN - 2. * 18.)
    }

    /// Who reads the film as things are, and who may: Gemini only with a key, and never for a
    /// project that stays on this computer.
    fn film_voices(&self, tab: &FilmTab) -> (Reader, Vec<Choice>) {
        let chosen = tab.voice.unwrap_or(self.state.film_defaults.voice);
        let stays = tab.ground.as_ref().is_some_and(|ground| ground.stays_here);
        let no_key = !stays && self.film_key.has_key() == Some(false);
        let reads = if chosen == Reader::Gemini && (stays || no_key) { Reader::System } else { chosen };
        let choices = Reader::ALL.map(|reader| {
            let gemini = reader == Reader::Gemini;
            Choice {
                note: match gemini {
                    true if stays => Some("This project stays on this computer".into()),
                    true if no_key => Some("Needs a key · Add one".into()),
                    _ => None,
                },
                act: match gemini {
                    true if stays => None,
                    true if no_key => Some(Act::AddKey),
                    _ => Some(Act::Voice(reader)),
                },
                ..Choice::new(reader.label(), reader == reads, Act::Voice(reader))
            }
        });
        (reads, choices.into())
    }

    /// A field: its value, and under it its menu.
    fn film_field(&self, tab: &FilmTab, field: Field, mark: Option<AnyElement>, value: SharedString, choices: Vec<Choice>, cx: &mut Context<Self>) -> AnyElement {
        let open = tab.list == Some(field);
        let id = format!("film-{field:?}").to_lowercase();
        let whole = choices.iter().find(|choice| choice.on).map_or_else(|| value.clone(), |choice| choice.label.clone());
        let mut pill = ui::value_pill(SharedString::from(id.clone()), mark, value, open).aria_label(format!("{}: {whole}", field.name()));
        if self.film_room() < TIGHT {
            pill = pill.px(theme::sz(5.)).gap(theme::sz(3.));
        }
        // The menu has its name on it.
        if !open {
            pill = pill.tooltip(ui::tip(format!("{}: {whole}", field.name())));
        }
        let menu = open.then(|| {
            let rows = choices.into_iter().enumerate().map(|(i, choice)| {
                let row = ui::menu_row(SharedString::from(format!("{id}-{i}")), choice.label, choice.note, choice.on, choice.act.is_some());
                match choice.act {
                    Some(act) => does(row, &tab.worktree, act, cx).into_any_element(),
                    None => row.into_any_element(),
                }
            });
            let rows: Vec<_> = std::iter::once(ui::menu_title(field.name()).into_any_element()).chain(rows).collect();
            self.film_menu(tab, field, if field == Field::Agent { 180. } else { 270. }, rows, cx)
        });
        ui::below(does(ui::opens(pill, open), &tab.worktree, Act::List(field), cx), menu, tab.menu_place(false)).into_any_element()
    }

    /// The open menu of `field`: a press anywhere else closes it.
    fn film_menu(&self, tab: &FilmTab, field: Field, width: f32, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let place = tab.worktree.clone();
        ui::menu(SharedString::from(format!("film-menu-{field:?}")), width)
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if let Some(tab) = this.film_tabs.get_mut(&place).filter(|tab| tab.list == Some(field)) {
                    (tab.list, tab.closed) = (None, Some((field, Instant::now())));
                    cx.notify();
                }
            }))
            .children(rows)
            .into_any_element()
    }

    // ----- the film in hand --------------------------------------------------------------------------

    /// What is known of the film in hand, and what can be done with it, from the top: its name, how far
    /// it is or what became of it, its picture, and the field that asks for a change.
    fn film_in_hand(&self, tab: &FilmTab, stage: &Stage, screen: Screen, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // The storyboard of a chapter is no film to play: those are picked under its pictures.
        let shown = tab.shown().filter(|shown| !(tab.shows_sheet() && shown.film.chapter.is_some()));
        let offer = Offer::of(stage, self.film_has(tab));
        let away = (matches!(screen, Screen::Ready | Screen::Ended) && offer.main != Some(Act::New)).then(|| self.film_button(tab, stage, &Act::New, false, cx));
        let mut out = vec![head(self.film_title(tab), Some(self.film_facts(tab, stage)), away)];
        match screen {
            Screen::Working => out.push(self.film_progress(tab, stage, &offer, cx)),
            Screen::YourTurn => {
                out.push(div().flex().items_start().gap(theme::sz(12.)).child(div().flex_1().min_w_0().text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::text()).child(stage.words_of(self.film_chapter(tab)))).children(self.film_runs(tab, stage).map(|runs| quiet(runs).flex_none().pt(theme::sz(1.)))).into_any_element());
                if tab.kept.unseen {
                    out.push(ui::notice(ui::Tone::Attention, "The pictures of this storyboard cannot be shown.", Some("Stop it, or ask for a change: then they are drawn again.".into()), Vec::new()).into_any_element());
                }
            }
            Screen::Ended => out.push(self.film_ended(tab, stage, &offer, cx)),
            Screen::Compose | Screen::Opening | Screen::Ready => {}
        }
        // The sheet that the session left is not what the person decides on.
        let other = tab.shows_sheet() && self.film_waits(tab).is_some_and(|waits| tab.on_screen() != Some(&waits.sheet));
        let pictures = tab.picture.as_ref().filter(|_| tab.film_session().is_some() && tab.kept.picture.is_some() && !other).map(|(_, pictures)| pictures.as_slice());
        let plays = shown.filter(|shown| shown.path.is_some() && !tab.shows_sheet());
        match pictures {
            Some(pictures) if tab.shows_sheet() => out.push(film_sheet(tab, pictures, self.film_room() < SHEET_NARROW, cx)),
            Some([poster, ..]) => out.push(film_poster(tab, Some(poster.clone()), plays, cx)),
            // Its place is kept, so that nothing moves when the picture comes.
            _ if tab.drawing => out.push(ui::picture_waits("film-picture-comes", 12.).into_any_element()),
            _ if shown.is_some() && !tab.shows_sheet() => out.push(film_poster(tab, None, plays, cx)),
            _ if screen == Screen::Working && *stage != Stage::Asks => out.push(ui::picture_waits("film-picture-comes", 12.).into_any_element()),
            _ if matches!(screen, Screen::Working | Screen::YourTurn) => out.push(ui::picture_blank(12.).into_any_element()),
            _ => {}
        }
        out.extend(self.film_chapters(tab, stage, cx));
        if let Some(shown) = shown {
            if tab.shows_sheet() {
                out.push(quiet(format!("Its film as it is now: {}", tab::line(&shown.film))).into_any_element());
            }
            out.push(self.film_actions(tab, stage, shown, screen == Screen::Ready, cx));
        }
        // In the dock while the storyboard waits.
        if screen != Screen::YourTurn {
            out.extend(self.film_change_line(tab, stage, window, cx));
        }
        // The field for a change is gone with the session that would make it.
        if screen == Screen::Ready && tab.film_session().is_some_and(|id| self.state.session(id).is_none()) {
            out.push(quiet("Its session was closed, so this film can no longer be changed. “New film” makes another.").into_any_element());
        }
        out
    }

    fn film_has(&self, tab: &FilmTab) -> Have {
        Have {
            session: tab.film_session().is_some_and(|id| self.state.session(id).is_some()),
            file: tab.shown().is_some_and(|shown| shown.path.is_some()),
            before_them: self.film_waits(tab).is_some_and(|waits| tab.on_screen() == Some(&waits.sheet)),
            asked_here: tab.begun.is_some(),
        }
    }

    /// What the film is called: by its own title once it has one.
    fn film_title(&self, tab: &FilmTab) -> String {
        if let Some(shown) = tab.shown().filter(|_| !tab.shows_sheet()) {
            return shown.film.title.clone();
        }
        match tab.film_session().and_then(|id| self.state.session(id)) {
            Some(session) => shelf::working_title(Some(&self.session_title(session)), Path::new("")),
            None => "Your film".into(),
        }
    }

    /// "This session · 0:32 · 3.7 MB · Today" of a film, and of one in the making what it is made with.
    fn film_facts(&self, tab: &FilmTab, stage: &Stage) -> String {
        let about = |subject: &Subject| match subject.kind {
            SubjectKind::Session if Some(&subject.reference) == tab.session.as_ref() => "This session".to_string(),
            SubjectKind::Session => self.state.session(&subject.reference).map_or("A closed session".into(), |session| format!("Session “{}”", self.session_title(session))),
            SubjectKind::PullRequest => format!("Pull request {}", subject.reference),
            SubjectKind::Branch => format!("Branch {}", subject.reference),
            SubjectKind::Topic => "A topic".into(),
        };
        if let Some(Shelved { film, .. }) = tab.shown().filter(|_| !tab.shows_sheet()) {
            let chapter = film.chapter.as_ref().map(|chapter| format!("Chapter {} of {}", chapter.number, chapter.of));
            let day = shelf::when(film.created, glasscode_core::day::today());
            return [Some(about(&film.subject)), chapter, Some(glasscode_core::video::answers::length(film.seconds)), Some(glasscode_core::video::answers::size(film.bytes)), Some(day)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        }
        let maker = tab.film_session().and_then(|id| self.state.session(id));
        let made = maker.and_then(|session| session.film.as_ref());
        // The fields say it of a film that was asked for here, until its session says it.
        let here = tab.begun.is_some() || matches!(stage, Stage::SettingUp(_));
        let subject = match made {
            Some(film) => Some(about(&film.subject)),
            None => here.then(|| tab.explain.lit(&self.film_choices(tab)).label().to_string()),
        };
        let length = made.map(|film| film.length).or_else(|| here.then(|| tab.length.unwrap_or(self.state.film_defaults.length)));
        let narrator = here.then(|| tab.narrator.unwrap_or(self.state.film_defaults.narrator).label().to_string());
        let agent = maker.map(|session| session.agent).or_else(|| here.then(|| self.film_agent(&tab.worktree))).map(|agent| agent.name().to_string());
        [subject, length.map(|length| length.label().to_string()), narrator, agent].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    /// "about 1:07", of a storyboard that is drawn and not recorded.
    fn film_runs(&self, tab: &FilmTab, stage: &Stage) -> Option<String> {
        let seconds = match stage {
            Stage::YourTurn => self.film_waits(tab)?.seconds,
            Stage::Looking => self.video.sheet(&self.film_left(tab)?.folder)?.seconds,
            _ => return None,
        };
        Some(format!("about {}", glasscode_core::video::answers::length(seconds)))
    }

    /// How far it is: the steps, what is done now, and one thin line.
    fn film_progress(&self, tab: &FilmTab, stage: &Stage, offer: &Offer, cx: &mut Context<Self>) -> AnyElement {
        let asks = *stage == Stage::Asks;
        let steps = ui::stepper("film-step", &STEP_NAMES, step_of(stage), if asks { ui::StepMark::Waits } else { ui::StepMark::Works });
        let words = stage.words_of(self.film_chapter(tab));
        let main: Vec<_> = offer.main.iter().map(|act| self.film_button(tab, stage, act, true, cx)).collect();
        let quiets: Vec<_> = offer.quiet.iter().map(|act| self.film_button(tab, stage, act, false, cx)).collect();
        let said = if asks {
            ui::notice(ui::Tone::Attention, words, Some("Nothing goes on until you answer.".into()), main)
        } else {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::sz(8.))
                .min_h(theme::sz(ui::COMPACT))
                .child(div().flex_1().min_w(theme::sz(160.)).text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::text()).child(words))
                .children(self.film_runs(tab, stage).map(|runs| quiet(runs).flex_none()))
                .child(div().flex().flex_none().gap(theme::sz(6.)).children(quiets))
        };
        // One step can say a part of itself, and then something else without one.
        let full = stage.meter().map(|full| if let InHand::Starting { full: most, .. } = &tab.film { full.max(*most) } else { full });
        let fetches = matches!(stage, Stage::SettingUp(_)).then(|| tab.ground.as_ref().and_then(|ground| ground.needs.fetches_in_short())).flatten();
        div()
            .flex()
            .flex_col()
            .gap(theme::sz(10.))
            .child(steps)
            .child(said)
            .when(!asks, |d| d.child(ui::thin_bar(full)))
            .children(fetches.map(quiet))
            .into_any_element()
    }

    /// What became of a film that nobody works on any more, and the ways on.
    fn film_ended(&self, tab: &FilmTab, stage: &Stage, offer: &Offer, cx: &mut Context<Self>) -> AnyElement {
        let words = stage.words_of(self.film_chapter(tab));
        let (tone, what, why) = match (stage, &offer.main) {
            (Stage::Failed { .. }, _) => (ui::Tone::Bad, "The film was not made.".to_string(), words),
            (_, Some(Act::Make)) => (ui::Tone::Note, words, "What you asked for is still here. Make it again, or start a new one.".into()),
            (_, Some(Act::New)) => (ui::Tone::Note, words, "Start a new film to have one.".into()),
            _ => (ui::Tone::Note, words, "Tell it to go on in the field below, or look at what it did.".into()),
        };
        let buttons = offer.quiet.iter().map(|act| (act, false)).chain(offer.main.iter().map(|act| (act, true)));
        let buttons: Vec<_> = buttons.map(|(act, main)| self.film_button(tab, stage, act, main, cx)).collect();
        ui::notice(tone, what, Some(why.into()), buttons).into_any_element()
    }

    /// What the person answers to the storyboard: a change, or that it is recorded as it is.
    fn film_dock(&self, tab: &FilmTab, stage: &Stage, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let offer = Offer::of(stage, self.film_has(tab));
        // Words in the field are to be sent first: then that is the next step.
        let typed = !tab.change.read(cx).text().trim().is_empty();
        let mut out = self.film_change_line(tab, stage, window, cx);
        let quiets: Vec<_> = offer.quiet.iter().map(|act| self.film_button(tab, stage, act, false, cx)).collect();
        let main: Vec<_> = offer.main.iter().map(|act| self.film_button(tab, stage, act, !typed, cx)).collect();
        out.push(div().flex().flex_wrap().items_center().gap(theme::sz(6.)).children(quiets).child(div().flex().flex_none().ml_auto().children(main)).into_any_element());
        out
    }

    /// "Change something", while there is a session to change it: one field, with its send button in it.
    fn film_change_line(&self, tab: &FilmTab, stage: &Stage, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // One that stopped can be told to go on.
        let can = !tab.kept.films.is_empty() || matches!(stage, Stage::Failed { .. } | Stage::YourTurn | Stage::Stopped(_));
        let Some(session) = tab.film_session().and_then(|id| self.state.session(id)).filter(|_| can) else { return Vec::new() };
        let field = tab.change.read(cx);
        let (typed, focused) = (!field.text().trim().is_empty(), field.focus_handle_clone().is_focused(window));
        let send = div()
            .id("film-change")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::sz(28.))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(if typed { theme::accent() } else { theme::hover() })
            .when(typed, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.76)))
            .aria_label("Send")
            .tooltip(ui::tip(if typed { "Send" } else { "Say what to change first." }))
            .child(icons::icon(icons::SEND, theme::sz(14.), theme::sz(14.), if typed { theme::on_accent() } else { theme::faint() }));
        let line = div()
            .flex()
            .items_center()
            .gap(theme::sz(8.))
            .w_full()
            .pl(theme::sz(14.))
            .pr(theme::sz(6.))
            .rounded(theme::sz(12.))
            .border_1()
            .border_color(if focused { theme::border_strong() } else { theme::border() })
            .bg(theme::raised())
            .child(div().flex_1().min_w_0().child(tab.change.clone()))
            .child(does(ui::reach(send), &tab.worktree, Act::Change, cx));
        let mut out = vec![line.into_any_element()];
        out.extend(self.ci_fix.deliveries.header(&session.id).map(|waits| quiet(waits).into_any_element()));
        out
    }

    /// Play, and what else is done with a film: the rest as icons, and in the "…" menu.
    fn film_actions(&self, tab: &FilmTab, stage: &Stage, shown: &Shelved, main: bool, cx: &mut Context<Self>) -> AnyElement {
        let there = shown.path.is_some();
        let icon = |id: &'static str, glyph: &'static [u8], act: Act, name: &'static str, cx: &mut Context<Self>| does(ui::quiet_icon(id, glyph, name), &tab.worktree, act, cx);
        let session = tab.film_session().is_some_and(|id| self.state.session(id).is_some());
        // The page's own list has it, so it can be deleted from here.
        let listed = self.film_is_listed(&shown.film.id);
        let mut rows: Vec<(&'static str, &'static str, Act)> = Vec::new();
        if session {
            rows.push(("film-more-session", "See its session", Act::SeeIt));
        }
        if tab.kept.sheet && !tab.shows_sheet() {
            rows.push(("film-more-sheet", "Look at the storyboard", Act::Chapter(None)));
        }
        if there && shown.small.is_some() {
            rows.push(("film-more-small", shelf::Deed::CopySmallPath.label(), Act::CopySmallPath));
        }
        let open = tab.list == Some(Field::More);
        let menu = open.then(|| {
            let mut lines: Vec<AnyElement> = Vec::new();
            let any = !rows.is_empty();
            for (id, name, act) in rows.clone() {
                let row = ui::menu_row(id, name, None, false, true).when(act == Act::CopySmallPath, |d| d.tooltip(ui::tip("GitHub takes files up to 10 MB in a comment. This copy fits.")));
                lines.push(does(row, &tab.worktree, act, cx).into_any_element());
            }
            if listed {
                lines.extend(any.then(|| ui::menu_line().into_any_element()));
                lines.push(does(ui::menu_row("film-more-delete", shelf::Deed::Delete.label(), None, false, true).text_color(theme::removed()), &tab.worktree, Act::Delete, cx).into_any_element());
            }
            self.film_menu(tab, Field::More, 230., lines, cx)
        });
        let more = (listed || !rows.is_empty()).then(|| ui::below(does(ui::opens(ui::quiet_icon("film-more", icons::MORE, "More"), open), &tab.worktree, Act::List(Field::More), cx), menu, tab.menu_place(false)));
        let line = div().flex().items_center().gap(theme::sz(4.));
        if !there {
            return line.child(quiet("Its file is gone from Glasscode's folder. Make it again to have it back.").flex_1().min_w_0()).children(more).into_any_element();
        }
        line.child(self.film_button(tab, stage, &Act::Play, main, cx))
            .child(div().w(theme::sz(4.)))
            .child(icon("film-folder", icons::FOLDER, Act::ShowInFolder, "Show in folder", cx))
            .child(icon("film-copy", icons::COPY, Act::CopyPath, "Copy path", cx))
            .child(icon("film-save", icons::SAVE_COPY, Act::SaveCopy, "Save a copy…", cx))
            .children(more)
            .into_any_element()
    }

    /// The chapters of a walkthrough as small pictures, to pick what shows: the ones there are, the one
    /// in the making and the ones that are missing. Nothing for one film.
    fn film_chapters(&self, tab: &FilmTab, stage: &Stage, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on = tab.shown()?.film.chapter.as_ref()?;
        let session = tab.film_session().is_some_and(|id| self.state.session(id).is_some());
        let lit = if tab.shows_sheet() { None } else { Some(on.number) };
        // The storyboard is of the chapter that comes next, or of one that is changed.
        let next = tab.kept.next().map(|part| part.number);
        let making = self.film_chapter(tab).filter(|_| stage.goes_on()).map(|part| part.number).or(next.filter(|_| tab.kept.sheet));
        let tile = |number: u32, id: &str, picture: Div, words: String, lit: bool| {
            let id = SharedString::from(format!("film-chapter-{id}"));
            div()
                .id(id.clone())
                .group(id)
                .flex()
                .flex_col()
                .min_w_0()
                .gap(theme::sz(4.))
                .p(theme::sz(3.))
                .rounded(theme::sz(10.))
                .border_1()
                .border_color(if lit { theme::faint() } else { gpui::transparent_black() })
                .when(lit, |d| d.bg(theme::tint()))
                .child(picture)
                .child(
                    div()
                        .flex()
                        .gap(theme::sz(5.))
                        .px(theme::sz(2.))
                        .text_size(theme::sz(12.))
                        .line_height(theme::sz(17.))
                        .text_color(if lit { theme::text() } else { theme::card_soft_text() })
                        .when(number > 0, |d| d.child(div().flex_none().text_color(theme::muted()).child(number.to_string())))
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(words)),
                )
        };
        let pressed = |tile: Stateful<Div>, act: Act, cx: &mut Context<Self>| does(ui::reach(tile.cursor_pointer().hover(|s| s.bg(theme::tint()))), &tab.worktree, act, cx).into_any_element();
        let mut tiles: Vec<AnyElement> = Vec::new();
        for number in 1..=on.of {
            let made = tab.kept.films.iter().find(|one| one.film.chapter.as_ref().is_some_and(|chapter| chapter.number == number && chapter.of == on.of));
            tiles.push(if let Some(one) = made {
                let picture = self.film_thumb_box(&one.film.id, 7., cx).child(ui::picture_badge(glasscode_core::video::answers::length(one.film.seconds)));
                pressed(tile(number, &number.to_string(), picture, one.film.title.clone(), lit == Some(number)).tooltip(ui::tip(one.film.title.clone())), Act::Chapter(Some(number)), cx)
            } else if making == Some(number) {
                let sheet = tab.kept.sheet;
                let (picture, words) = match stage {
                    Stage::YourTurn | Stage::Asks => (ui::picture_blank(7.), if *stage == Stage::Asks { "Needs you" } else { "Storyboard" }),
                    _ if stage.goes_on() => (ui::picture_waits(("film-chapter-comes", number as usize), 7.), STEP_WORDS[step_of(stage)]),
                    _ => (ui::picture_blank(7.), "Storyboard"),
                };
                let tile = tile(number, &number.to_string(), picture, words.into(), lit.is_none() && sheet);
                if sheet { pressed(tile, Act::Chapter(None), cx) } else { tile.into_any_element() }
            } else {
                let hollow = |words: &str| {
                    div().relative().w_full().aspect_ratio(16. / 9.).flex().items_center().justify_center().rounded(theme::sz(7.)).border_1().border_dashed().border_color(theme::border_strong()).text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(words.to_string())
                };
                match next.filter(|next| *next == number && session && !stage.goes_on()) {
                    Some(_) => pressed(tile(number, &number.to_string(), hollow(&format!("Make chapter {number}")), "Not made yet".into(), false).tooltip(ui::tip("Asks its session for this chapter.")), Act::MakeChapter(Part { number, of: on.of }), cx),
                    None => tile(number, &number.to_string(), hollow(""), "Not made yet".into(), false).into_any_element(),
                }
            });
        }
        // A chapter of a whole walkthrough is told anew.
        if tab.kept.sheet && next.is_none() {
            tiles.push(pressed(tile(0, "sheet", ui::picture_blank(7.), "New storyboard".into(), lit.is_none()), Act::Chapter(None), cx));
        }
        // No chapter alone in a row.
        let across = match tiles.len() {
            4 if self.film_room() < SHEET_NARROW => 2,
            4 => 4,
            _ => 3,
        };
        Some(div().grid().grid_cols(across).gap(theme::sz(6.)).mx(theme::sz(-4.)).children(tiles).into_any_element())
    }
}

/// What the empty field under a film says. A narrow tab has room for this much.
const CHANGE: &str = "Change something…";

/// Under this width of the column there is no room for the words of all fields.
const TIGHT: f32 = 380.;
/// Under this width of the column a contact sheet has two pictures in a row, and not three.
const SHEET_NARROW: f32 = 460.;

/// What is done with the chapter in the making, at each of the [`STEPS`].
const STEP_WORDS: [&str; STEPS as usize] = ["Setting up…", "Writing…", "Drawing…", "Recording…"];

/// The film's picture, as wide as the column. A press plays the film that `plays`.
fn film_poster(tab: &FilmTab, picture: Option<Arc<RenderImage>>, plays: Option<&Shelved>, cx: &mut Context<Workspace>) -> AnyElement {
    let poster = match picture {
        Some(picture) => ui::picture_box(Some(picture), ObjectFit::Contain, 12.),
        None => ui::picture_blank(12.),
    };
    if plays.is_none() {
        return poster.into_any_element();
    }
    let poster = poster.id("film-poster").group("film-poster").cursor_pointer().aria_label("Play").child(ui::play_mark("film-poster", 56.));
    does(ui::reach(poster), &tab.worktree, Act::Play, cx).into_any_element()
}

/// The contact sheet: each of its pictures in a box of its own, and one of them large after a press on
/// it. A sheet that is one picture is as wide as the column.
fn film_sheet(tab: &FilmTab, pictures: &[Arc<RenderImage>], narrow: bool, cx: &mut Context<Workspace>) -> AnyElement {
    let of = pictures.len();
    if let [one] = pictures {
        let size = one.size(0);
        let shape = size.width.0.max(1) as f32 / size.height.0.max(1) as f32;
        return ui::picture_box(Some(one.clone()), ObjectFit::Contain, 12.).aspect_ratio(shape).into_any_element();
    }
    if let Some((at, picture)) = tab.large.and_then(|at| Some((at, pictures.get(at)?))) {
        let step = |id: &'static str, glyph: &'static [u8], name: &'static str, to: Option<usize>, cx: &mut Context<Workspace>| {
            let button = ui::quiet_icon(id, glyph, name);
            match to {
                Some(to) => does(button, &tab.worktree, Act::Large(Some(to)), cx),
                None => button.opacity(0.35),
            }
        };
        let large = ui::picture_box(Some(picture.clone()), ObjectFit::Contain, 12.).id("film-large").cursor_pointer().aria_label("All pictures");
        let line = div()
            .flex()
            .items_center()
            .gap(theme::sz(4.))
            .child(step("film-large-before", icons::BACK, "The picture before", at.checked_sub(1), cx))
            .child(step("film-large-next", icons::FORWARD, "The next picture", Some(at + 1).filter(|next| *next < of), cx))
            .child(quiet(format!("Picture {} of {of}", at + 1)).pl(theme::sz(4.)).flex_1())
            .child(does(ui::quiet_button("film-large-all", Some(icons::GRID), "All pictures"), &tab.worktree, Act::Large(None), cx));
        return div().flex().flex_col().gap(theme::sz(8.)).child(does(ui::reach(large), &tab.worktree, Act::Large(None), cx)).child(line).into_any_element();
    }
    let tiles: Vec<_> = pictures
        .iter()
        .enumerate()
        .map(|(i, picture)| {
            let tile = ui::picture_box(Some(picture.clone()), ObjectFit::Cover, 8.).id(("film-panel", i)).cursor_pointer().aria_label(format!("Picture {} of {of}, large", i + 1)).tooltip(ui::tip("Look at it large"));
            does(ui::reach(tile), &tab.worktree, Act::Large(Some(i)), cx)
        })
        .collect();
    div().grid().grid_cols(if narrow { 2 } else { 3 }).gap(theme::sz(8.)).children(tiles).into_any_element()
}

/// The pictures of a contact sheet, cut out of it, in order. The engine lays them on a mat of one grey,
/// in rows of up to four with the same gap around each, and leaves the end of the last row empty: that
/// is not a picture, and none of the grey is. None for what is not laid out so.
fn cut(sheet: &image::RgbaImage) -> Option<Vec<image::RgbaImage>> {
    const MAT: image::Rgba<u8> = image::Rgba([0x99, 0x99, 0x99, 0xff]);
    const GAP: u32 = 8;
    let (width, height) = sheet.dimensions();
    let is_mat = |x: u32, y: u32, w: u32, h: u32| (y..y + h).all(|y| (x..x + w).all(|x| *sheet.get_pixel(x, y) == MAT));
    // Rows and columns of one size: the size, and how many.
    let split = |room: u32, count: u32| Some((room.checked_sub(GAP * (count + 1))?, count)).filter(|(room, count)| *room > 0 && room % count == 0).map(|(room, count)| room / count);
    (1..=4).rev().find_map(|across| {
        let wide = split(width, across)?;
        let high = (wide * 9 + 8) / 16;
        let down = height.checked_sub(GAP)? / (high + GAP);
        if down == 0 || GAP + down * (high + GAP) != height {
            return None;
        }
        let bands = (0..=across).all(|i| is_mat(i * (wide + GAP), 0, GAP, height)) && (0..=down).all(|i| is_mat(0, i * (high + GAP), width, GAP));
        bands.then(|| {
            let places = (0..down).flat_map(|row| (0..across).map(move |column| (GAP + column * (wide + GAP), GAP + row * (high + GAP))));
            places.filter(|(x, y)| !is_mat(*x, *y, wide, high)).map(|(x, y)| image::imageops::crop_imm(sheet, x, y, wide, high).to_image()).collect()
        })
    })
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
                let about = this.update(cx, |ws, _| ws.active_session().map(|session| session.id.clone())).ok().flatten().unwrap_or_default();
                cx.background_spawn(async move { made_up(&worktree, &about, &what) }).await;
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
                    tab.compose(state == "again");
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
                        "stopped" | "ready" | "again" | "chapters" => {
                            self.activity.insert(SESSION.into(), AgentActivity::Idle);
                        }
                        _ => {}
                    }
                }
            }
            // The earlier films of the session are of the list.
            self.films_look(cx);
            self.film_tab_look(place, cx);
            cx.notify();
        }
    }

    /// What a session and the engine would have left on the disk by `state`.
    fn made_up(worktree: &Path, about: &str, state: &str) {
        let films = Films::at(&paths::root());
        let folder = worktree.join(FOLDER).join(NAME);
        let write = || -> anyhow::Result<()> {
            if matches!(state, "sheet" | "waiting" | "rendering" | "ready" | "again" | "changing" | "failed") {
                std::fs::create_dir_all(&folder)?;
                std::fs::write(folder.join("storyboard.json"), "{}")?;
                contact(8).save(folder.join(SHEET))?;
            }
            // A film, or the chapters of a walkthrough: the last one of `next` is not made yet.
            let titles = ["The cache that lied", "How the cache forgets", "Two clocks, one hour apart"];
            let made: &[&str] = match state {
                "ready" | "again" | "changing" => &titles[..1],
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
                    subject: Subject { kind: SubjectKind::Session, reference: about.into() },
                    request: String::new(),
                    project: None,
                    session: Some(about.into()),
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
                contact(8).save(folder.join(SHEET))?;
            }
            Ok(())
        };
        if let Err(error) = write() {
            log::warn!("the video hook could not write its film: {error:#}");
        }
    }

    /// A contact sheet with this `many` pictures, laid out as the engine does it.
    fn contact(many: u32) -> image::RgbaImage {
        let (wide, high, gap, across) = (760, 428, 8, 3);
        let mut sheet = image::RgbaImage::from_pixel(gap + across * (wide + gap), gap + many.div_ceil(across) * (high + gap), image::Rgba([0x99, 0x99, 0x99, 255]));
        for i in 0..many {
            image::imageops::replace(&mut sheet, &scenes_in(wide, high, 1 + i % 3, 1 + i % 2), (gap + (i % across) * (wide + gap)).into(), (gap + (i / across) * (high + gap)).into());
        }
        sheet
    }

    /// A picture with `across` by `down` scenes: blocks of colour, each with a figure in it.
    pub(crate) fn scenes(across: u32, down: u32) -> image::RgbaImage {
        scenes_in(1280, 720, across, down)
    }

    fn scenes_in(width: u32, height: u32, across: u32, down: u32) -> image::RgbaImage {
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

    fn stages() -> Vec<Stage> {
        let progress = || Some(Progress { step: 1, of: 3, text: "drawing the film, 41%".into() });
        vec![
            Stage::Nothing,
            Stage::NotStarted("no account".into()),
            Stage::SettingUp(None),
            Stage::Writing,
            Stage::Asks,
            Stage::Looking,
            Stage::Drawing(progress()),
            Stage::YourTurn,
            Stage::Making(progress()),
            Stage::Ready,
            Stage::Changing,
            Stage::Failed { why: "no more requests today".into(), try_system: true },
            Stage::Failed { why: "it broke".into(), try_system: false },
            Stage::Stopped("Its session stopped.".into()),
        ]
    }

    #[test]
    fn the_tab_shows_one_thing_at_a_time() {
        for stage in stages() {
            let screen = Screen::of(&stage, false, true);
            assert_eq!(matches!(screen, Screen::Working | Screen::YourTurn), stage.goes_on(), "{stage:?}");
            assert_eq!(Screen::of(&stage, true, true), Screen::Compose, "the person asked for the form: {stage:?}");
            assert!(step_of(&stage) < STEP_NAMES.len());
        }
        assert_eq!(Screen::of(&Stage::Nothing, false, true), Screen::Compose);
        // Before the disk was asked nobody knows that there is no film.
        assert_eq!(Screen::of(&Stage::Stopped("Its session was closed.".into()), false, false), Screen::Opening);
    }

    /// Every stage leaves a way on, and none has two filled buttons: the type has room for one.
    #[test]
    fn each_stage_offers_what_can_be_done() {
        let have = |session| Have { session, file: true, before_them: true, asked_here: false };
        for stage in stages() {
            for session in [true, false] {
                let offer = Offer::of(&stage, have(session));
                let form = Screen::of(&stage, false, true) == Screen::Compose;
                // A closed session does not work or ask.
                assert!(form || offer.main.is_some() || !offer.quiet.is_empty() || !session, "{stage:?} is a dead end");
                assert!(session || !offer.quiet.contains(&Act::SeeIt) && offer.main != Some(Act::SeeIt), "{stage:?}: a closed session is not opened");
                assert!(offer.main.iter().all(|main| !offer.quiet.contains(main)), "{stage:?} offers one thing twice");
            }
        }
        let main = |stage: Stage, have: Have| Offer::of(&stage, have).main;
        let failed = |try_system| Stage::Failed { why: String::new(), try_system };
        assert_eq!(main(Stage::YourTurn, have(true)), Some(Act::Record));
        assert_eq!(main(Stage::YourTurn, Have { before_them: false, ..have(true) }), Some(Act::Chapter(None)), "they agree with what they see");
        assert_eq!(main(failed(false), have(true)), Some(Act::Again { system: false }));
        assert_eq!(Offer::of(&failed(true), have(true)), Offer { main: Some(Act::Again { system: true }), quiet: vec![Act::SeeIt, Act::Again { system: false }] });
        assert_eq!((main(Stage::Ready, have(false)), main(Stage::Ready, Have { file: false, ..have(false) })), (Some(Act::Play), Some(Act::New)));
        let stopped = || Stage::Stopped("Its session was closed.".into());
        assert_eq!(main(stopped(), have(true)), Some(Act::SeeIt));
        assert_eq!(main(stopped(), have(false)), Some(Act::New));
        assert_eq!(main(stopped(), Have { asked_here: true, ..have(false) }), Some(Act::Make), "the fields still say what was asked for");
        for stage in [Stage::SettingUp(None), Stage::Drawing(None), Stage::Making(None), Stage::YourTurn] {
            assert!(Offer::of(&stage, have(true)).quiet.contains(&Act::Stop), "{stage:?} can be stopped");
        }
    }

    #[test]
    fn a_length_says_how_long_it_is() {
        assert_eq!(Length::ALL.map(long), [None, Some("about 30 s".into()), Some("about 1 min".into()), Some("about 2 min".into()), Some("up to 5 min, or 4 chapters".into())]);
    }

    /// The engine's sheet has a grey mat, and grey where the last row ends: only pictures come out of it.
    #[test]
    fn a_contact_sheet_is_cut_into_its_pictures() {
        let sheet = |many: u32, across: u32, down: u32| {
            let mut sheet = image::RgbaImage::from_pixel(8 + across * 768, 8 + down * 436, image::Rgba([0x99, 0x99, 0x99, 255]));
            for i in 0..many {
                let picture = image::RgbaImage::from_pixel(760, 428, image::Rgba([i as u8, 200, 100, 255]));
                image::imageops::replace(&mut sheet, &picture, (8 + (i % across) * 768).into(), (8 + (i / across) * 436).into());
            }
            sheet
        };
        for (many, across, down) in [(8, 3, 3), (7, 3, 3), (6, 3, 2), (4, 2, 2), (3, 2, 2), (1, 1, 1)] {
            let pictures = cut(&sheet(many, across, down)).unwrap();
            assert_eq!(pictures.len(), many as usize, "{many} pictures, {across} in a row");
            assert!(pictures.iter().enumerate().all(|(i, picture)| picture.dimensions() == (760, 428) && picture.get_pixel(0, 0).0[0] == i as u8 && picture.get_pixel(759, 427).0[0] == i as u8), "whole, and in order");
        }
        // A film's picture is no sheet, and neither is one whose mat has something on it.
        assert!(cut(&image::RgbaImage::from_pixel(1920, 1080, image::Rgba([255; 4]))).is_none());
        let mut drawn_over = sheet(8, 3, 3);
        drawn_over.put_pixel(2, 700, image::Rgba([0, 0, 0, 255]));
        assert!(cut(&drawn_over).is_none());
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

    /// Catch me up made a film of one minute, whatever there was to tell.
    #[test]
    fn a_film_that_starts_at_once_has_no_length_of_its_own() {
        let source = include_str!("video_tab.rs");
        for start in ["film_catch_up", "film_pull_request"] {
            let from = source.find(&format!("    pub(crate) fn {start}(")).unwrap();
            let body = &source[from..from + source[from..].find("\n    }\n").unwrap()];
            assert!(body.contains("tab.as_settings_say();") && !body.contains("Length::"), "{body}");
        }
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
