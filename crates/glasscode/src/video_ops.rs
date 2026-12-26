//! The films' ops (`video.*`, docs/show-me-how-design.md, 6.6): who calls and from which worktree,
//! then the core makes, lists and shows them (`glasscode_core::video`), off the main thread. What
//! the window shows of a film while it is made is kept here too ([`VideoState`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use glasscode_core::caller::Caller as Channel;
use glasscode_core::control::{Kind, Reply};
use glasscode_core::ops::job::{Job, Progress};
use glasscode_core::ops::{self, Op, World};
use glasscode_core::video::answers::{self, told};
use glasscode_core::video::films::{self, Chapter, Film, Films, Filter, Part};
use glasscode_core::video::first_look::{FirstLook, Said, Shown, WAITS};
use glasscode_core::video::make::{self, About, Order, Source, Strangers};
use glasscode_core::video::shelf;
use glasscode_core::video::start::{self, Left};
use glasscode_core::video::storyboard::Place;
use glasscode_core::video::voice::{self, Chooser, Reader};
use glasscode_core::{gate, model, paths};
use gpui::{AppContext as _, Context};
use serde_json::json;

use crate::control_ui::Caller;
use crate::ops_run::{Handler, Planned, checked, failed, plan, read_later, usage};
use crate::workspace::Workspace;

pub(crate) const HANDLERS: &[(&str, Handler)] = &[
    ("video.make", video_make),
    ("video.check", video_check),
    ("video.guide", video_guide),
    ("video.lint", video_lint),
    ("video.preview", video_preview),
    ("video.render", video_render),
    ("video.list", video_list),
    ("video.open", video_open),
    ("video.delete", video_delete),
];

/// How often the window looks at how far a film is.
const LOOK: Duration = Duration::from_millis(500);

/// The films of this run of the app, for the window: those being made, those that came out, and
/// what went wrong. The list of all films is on the disk (`video::films`).
#[derive(Default)]
pub struct VideoState {
    /// Being made, in the order they were asked for; all but one wait for their turn.
    pub making: Vec<Making>,
    /// The contact sheet last drawn for each session; for the person's own command, under "".
    pub sheets: HashMap<String, Sheet>,
    /// The films that came out, oldest first, by id.
    pub ready: Vec<String>,
    /// Why the last film a storyboard was to be is not there, until it is tried again.
    pub failed: HashMap<PathBuf, Failure>,
    /// What film sessions left that is still in use (`Workspace::clean_films`).
    pub(crate) gone: crate::video_make::Gone,
    /// The voice of Settings as it is now, for the films that wait.
    default_voice: Arc<Mutex<Reader>>,
    /// Counts the films asked for.
    asked: u64,
}

/// A film being made.
pub struct Making {
    pub(crate) number: u64,
    pub storyboard: PathBuf,
    /// The session that asked.
    pub session: Option<String>,
    /// Its stop.
    pub job: Arc<Job>,
    /// How far it was when the window last looked.
    pub progress: Option<Progress>,
    /// Which chapter of a walkthrough it is.
    pub chapter: Option<Part>,
    /// The person sees its storyboard before it is recorded; their word goes in here.
    first_look: Option<Arc<FirstLook>>,
    /// What waited for that word when the window last looked.
    pub waits: Option<Shown>,
    /// The person was told that it waits.
    pub(crate) told: bool,
}

impl Making {
    fn is_from(&self, session: &str, folder: &Path) -> bool {
        self.session.as_deref() == Some(session) || paths::below(folder, &self.storyboard).is_some()
    }

    /// The person's word on the storyboard. False when it does not wait for one any more.
    pub(crate) fn say(&mut self, said: Said) -> bool {
        self.waits = None;
        self.first_look.as_ref().is_some_and(|look| look.say(said))
    }

    /// How far it is, for the person. That it waits for them is not said once they answered: the job
    /// says so until its next step.
    pub(crate) fn says(&self) -> Option<&Progress> {
        self.progress.as_ref().filter(|progress| self.waits.is_some() || progress.text != WAITS)
    }

    /// The storyboard's pictures are drawn for the person, who has not seen them yet.
    pub(crate) fn draws_first(&self) -> bool {
        self.first_look.is_some() && self.waits.is_none() && !self.told
    }

    /// The person sees its storyboard first, and has not decided on it yet. It is asked of the render
    /// itself, which can be ahead of what the window knows.
    fn undecided(&self) -> bool {
        self.first_look.as_ref().is_some_and(|look| look.undecided())
    }
}

/// What the jobs say that the window did not know yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum News {
    Nothing,
    Words,
    /// A storyboard was put before the person: there is a new contact sheet.
    Storyboard,
}

/// A contact sheet.
pub struct Sheet {
    pub storyboard: PathBuf,
    /// How long the film will run.
    pub seconds: f64,
}

/// Why there is no film.
pub struct Failure {
    pub why: String,
    /// The chapter it was to be, so that it is made as that one again.
    pub chapter: Option<Part>,
    /// Gemini could not read it, and this computer's voice still may: the tab offers it.
    pub try_system: bool,
}

impl VideoState {
    pub(crate) fn begin(&mut self, storyboard: PathBuf, session: Option<String>, job: Arc<Job>) -> u64 {
        self.asked += 1;
        self.failed.remove(&storyboard);
        self.making.push(Making { number: self.asked, storyboard, session, job, progress: None, chapter: None, first_look: None, waits: None, told: false });
        self.asked
    }

    /// The film `number` ended with `reply`; `made` is its id, and the ids of those it replaced.
    fn end(&mut self, number: u64, made: Option<&(String, Vec<String>)>, reply: &Reply) {
        let Some(at) = self.making.iter().position(|making| making.number == number) else { return };
        let making = self.making.remove(at);
        match (made, reply) {
            (Some((id, replaced)), _) => {
                self.ready.retain(|ready| !replaced.contains(ready));
                self.ready.push(id.clone());
                // One that was asked for meanwhile, and refused; and the same film from another file of
                // its folder. Another chapter that is not there still says why.
                self.forget_failures(&making.storyboard, |failure| match (failure.chapter, making.chapter) {
                    (Some(failed), Some(made)) => failed.number == made.number,
                    _ => true,
                });
            }
            // The person, or whoever asked for it, stopped it, or the person asks for a change
            // first: nothing went wrong. A film that was refused because this one waited has that no more.
            (None, Reply::Done { data, .. }) if data["status"] == "cancelled" || data["status"] == answers::NOT_RENDERED => self.forget_failures(&making.storyboard, |_| true),
            (None, Reply::Done { text, data, .. }) => {
                // Without the words for the command line, when there are some.
                let why = data["why"].as_str().unwrap_or(text).to_string();
                self.failed.insert(making.storyboard, Failure { why, chapter: making.chapter, try_system: data["try_voice"] == Reader::System.key() });
            }
            (None, Reply::Waiting { .. }) => {}
        }
    }

    /// Why there is no film of the storyboards beside `storyboard` is said no more, for `those`.
    fn forget_failures(&mut self, storyboard: &Path, those: impl Fn(&Failure) -> bool) {
        let folder = storyboard.parent().unwrap_or(storyboard);
        self.failed.retain(|failed, failure| paths::below(folder, failed).is_none() || !those(failure));
    }

    /// What Settings say now of who reads films. A film that waited for hours goes by this, and not
    /// by what they said when it was asked for.
    pub(crate) fn reads_by(&self, default: Reader) {
        *self.default_voice.lock().unwrap_or_else(PoisonError::into_inner) = default;
    }

    /// Take what the jobs say now.
    fn look(&mut self) -> News {
        let mut news = News::Nothing;
        for making in &mut self.making {
            let (progress, waits) = (making.job.progress(), making.first_look.as_ref().and_then(|look| look.waits()));
            if progress != making.progress || waits != making.waits {
                news = news.max(News::Words);
            }
            if let Some(shown) = waits.as_ref().filter(|_| making.waits.is_none()) {
                self.sheets.insert(making.session.clone().unwrap_or_default(), Sheet { storyboard: making.storyboard.clone(), seconds: shown.seconds });
                news = News::Storyboard;
            }
            (making.progress, making.waits) = (progress, waits);
        }
        news
    }

    /// The film of `folder` or `session` whose storyboard waits for the person.
    pub(crate) fn waiting<'a>(&'a mut self, session: &str, folder: &Path) -> Option<&'a mut Making> {
        self.making.iter_mut().find(|making| making.waits.is_some() && making.is_from(session, folder))
    }

    /// The person asks for a change of the storyboard that waits for them, if one does: the message that
    /// tells the session so, and the render that ends with the same words when somebody follows it.
    /// They are not lost on one who asked once and went away: the message is for when that answer is
    /// not taken (`Job::taken`).
    pub(crate) fn change(&mut self, session: &str, folder: &Path, words: &str) -> (String, Option<Arc<Job>>) {
        let Some(making) = self.waiting(session, folder) else { return (words.to_string(), None) };
        let follower = making.job.followed().then(|| making.job.clone());
        if !making.say(Said::Change(words.to_string())) {
            return (words.to_string(), None);
        }
        match answers::asked(words) {
            Reply::Done { text, .. } => (text, follower),
            Reply::Waiting { .. } => (words.to_string(), None),
        }
    }

    /// The person sees the storyboard of a film of `folder` or `session` first, and has not decided on
    /// it yet.
    fn undecided(&self, session: &str, folder: &Path) -> bool {
        self.made_from(session, folder).any(Making::undecided)
    }

    /// The film session `left` is no more. What it asked the person about is asked no more either: only
    /// its tab could show it, and the render would wait for ever. A film they agreed with is still made,
    /// unless its folder goes with the worktree (`goes`).
    pub(crate) fn leave(&self, left: &Left, goes: bool) {
        if goes {
            // Its pictures and its storyboard are about to go: a film of them cannot be finished.
            self.stop_from(&left.session, &left.folder);
        }
        self.stop_undecided(&left.session);
    }

    /// What waits for the person of the film of `folder` or `session`.
    pub(crate) fn waits(&self, session: &str, folder: &Path) -> Option<&Shown> {
        self.making.iter().filter(|making| making.is_from(session, folder)).find_map(|making| making.waits.as_ref())
    }

    /// The person agrees with the storyboard whose sheet is `on_screen`, and with no other: each render
    /// has its own. False when none waits for them with that one.
    pub(crate) fn agree(&mut self, on_screen: Option<&Path>) -> bool {
        let Some(on_screen) = on_screen else { return false };
        self.making.iter_mut().find(|making| making.waits.as_ref().is_some_and(|shown| shown.sheet == on_screen)).is_some_and(|making| making.say(Said::Render))
    }

    /// The film of `folder` or `session` that is worked on: one that waits for the person comes first.
    pub(crate) fn in_hand<'a>(&'a self, session: &'a str, folder: &'a Path) -> Option<&'a Making> {
        self.made_from(session, folder).find(|making| making.waits.is_some()).or_else(|| self.made_from(session, folder).next())
    }

    /// The films being made from `folder`, or asked for by `session`.
    pub(crate) fn made_from<'a>(&'a self, session: &'a str, folder: &'a Path) -> impl Iterator<Item = &'a Making> {
        self.making.iter().filter(move |making| making.is_from(session, folder))
    }

    pub(crate) fn is_from(&self, session: &str, folder: &Path) -> bool {
        self.made_from(session, folder).next().is_some()
    }

    /// Stop what `session` asked the person about, while they have not decided.
    pub(crate) fn stop_undecided(&self, session: &str) {
        self.making.iter().filter(|making| making.session.as_deref() == Some(session) && making.undecided()).for_each(|making| making.job.cancel());
    }

    pub(crate) fn stop_from(&self, session: &str, folder: &Path) {
        self.made_from(session, folder).for_each(|making| making.job.cancel());
    }

    /// Why the last film of `folder` is not there, with the storyboard it was to be made from. The
    /// person's own render has no session, so the folder tells whose it is.
    pub(crate) fn failure(&self, folder: &Path) -> Option<(&Path, &Failure)> {
        self.failed.iter().find(|(storyboard, _)| paths::below(folder, storyboard).is_some()).map(|(storyboard, failure)| (storyboard.as_path(), failure))
    }

    /// The contact sheet that was drawn in `folder` in this run of the app.
    pub(crate) fn sheet(&self, folder: &Path) -> Option<&Sheet> {
        self.sheets.values().find(|sheet| paths::below(folder, &sheet.storyboard).is_some())
    }

    fn is_making(&self, number: u64) -> bool {
        self.making.iter().any(|making| making.number == number)
    }
}

/// The storyboard a caller names, before the disk is looked at.
#[derive(Clone)]
struct Asked {
    /// Where it must lie.
    place: Place,
    /// The whole path it named.
    path: PathBuf,
    /// The projects and worktrees when it was asked: which project the gate decided on.
    world: Arc<World>,
    strangers: Arc<Strangers>,
}

impl Asked {
    /// Find it: on a background task, before anyone is asked and again when it is used.
    fn find(&self) -> Result<Source, String> {
        let (worktree, storyboard) = self.place.find(&self.path)?;
        // The gate read the rules of the project the path names. One that gets into a worktree by
        // another name of it would go by the wrong ones. A session is held to its own worktree,
        // whose project's rules the gate always reads.
        if matches!(self.place, Place::Folder(_)) && !self.world.is_in_the_project_of(&worktree, &self.path) {
            return Err(format!("{} leads into a project by another name: run this in the project's own folder.", self.path.display()));
        }
        let look = make::look_from(&worktree, &self.strangers);
        Ok(Source { worktree, storyboard, look })
    }
}

fn asked(ws: &Workspace, caller: &Caller, op: &Op) -> Result<Asked, Reply> {
    let given = op.text("storyboard").unwrap_or_default().trim().to_string();
    let world = ws.world(caller);
    let whole = |base: Option<&Path>| world.expand(&given, base);
    let place = match &caller.channel {
        // The app's own record: a session names no other worktree by standing in it.
        Channel::Session { id, .. } => match ws.state.session(id) {
            Some(session) => Place::Worktree(session.worktree.clone()),
            None => return Err(failed("This session has no worktree on this computer, so no film is made of it here.")),
        },
        Channel::Ui => place_of(&ws.state.sessions, &whole(None)),
        _ => match &caller.cwd {
            Some(cwd) => Place::Folder(cwd.clone()),
            None => return Err(failed("Run this in the worktree the storyboard is in.")),
        },
    };
    let path = glasscode_core::sys::clean_path(&whole(caller.cwd.as_deref().or(match &place {
        Place::Worktree(worktree) => Some(worktree.as_path()),
        Place::Folder(_) => None,
    })));
    Ok(Asked { place, path, world: Arc::new(world), strangers: Arc::new(strangers(ws)?) })
}

/// Where the storyboard lies whose whole path a button of the app names: in the worktree of its film
/// session, as the app has it, which can be a folder without git.
fn place_of(sessions: &[model::Session], storyboard: &Path) -> Place {
    match maker(sessions, None, storyboard) {
        Some(session) => Place::Worktree(session.worktree.clone()),
        None => Place::Folder(storyboard.parent().unwrap_or(Path::new("")).to_path_buf()),
    }
}

/// The film session that makes a film of `storyboard`: the one that asked for it, whichever folder of
/// its worktree that lies in, else the one whose folder it is. The person's own render names none.
pub(crate) fn maker<'a>(sessions: &'a [model::Session], asker: Option<&str>, storyboard: &Path) -> Option<&'a model::Session> {
    let asked = sessions.iter().find(|session| asker == Some(session.id.as_str()) && session.film.is_some());
    asked.or_else(|| sessions.iter().find(|session| Left::of(session).is_some_and(|left| paths::below(&left.folder, storyboard).is_some())))
}

/// Which worktrees have a stranger's files. It is asked of the worktree and not of who calls: the
/// person's own click films a quarantined session's storyboard with the same worktree around it.
pub(crate) fn strangers(ws: &Workspace) -> Result<Strangers, Reply> {
    Strangers::of(&ws.state, &ws.control.authority).map_err(failed)
}

/// The project a film is of: the one its storyboard lies in, whose rules say whether Gemini may read
/// it. A shell tab of one project can stand in another, so the tab's own is only for a storyboard in
/// no project that the app knows.
fn project_of(world: &World, storyboard: &Path, asker: Option<&model::Session>) -> Option<String> {
    world.project_at(storyboard).or_else(|| asker.map(|session| session.project_id.clone()))
}

/// The films `caller` may be told of: none of a project that is switched off, which is as hidden as
/// its sessions, and none of one whose list the gate would keep from this caller.
fn shown(ws: &Workspace, caller: &Caller) -> impl Fn(&Film) -> bool + Send + 'static {
    let person = ws.caller_is_person(caller);
    let (list, policy) = (ops::typed("video.list", json!({})).ok(), ws.control_policy_set());
    let may_tell = |id: &str| match (ws.control.project_keys.get(id), &list) {
        (Some(key), Some(list)) => gate::may_tell(&caller.channel, list, key, &policy),
        // No rule names a project without a key.
        (None, _) => true,
        (_, None) => false,
    };
    let told: HashSet<String> = ws.state.projects.iter().map(|project| project.id.clone()).filter(|id| person || may_tell(id)).collect();
    let hidden = ws.state.hidden_projects.clone();
    move |film| film.project.as_ref().is_none_or(|project| !hidden.contains(project) && (person || told.contains(project)))
}

/// The film session whose film a storyboard is: the caller itself, or for the person the one whose
/// folder it is in, as when they make its film again by hand. Another session that names a film
/// session's storyboard makes a film of its own: it does not take the place of that one's.
fn film_session<'a>(ws: &'a Workspace, caller: &Caller, storyboard: &Path) -> Option<(&'a model::Session, &'a model::FilmRef)> {
    let makes = |session: &'a model::Session| session.film.as_ref().map(|film| (session, film));
    match caller.session.as_deref().and_then(|id| ws.state.session(id)) {
        Some(session) if session.film.is_some() || !ws.caller_is_person(caller) => makes(session),
        _ if !ws.caller_is_person(caller) => None,
        _ => maker(&ws.state.sessions, None, storyboard).and_then(makes),
    }
}

/// What the list says of a film this caller makes, beside what its storyboard says. The one place
/// that knows whose film it is: a film session's is about what the session was started for, and any
/// other about its title. Only the first has chapters: they are parts of what was asked for.
fn about(ws: &Workspace, caller: &Caller, storyboard: &Path, chapter: Option<Part>) -> Result<About, Reply> {
    if let Some((session, film)) = film_session(ws, caller, storyboard) {
        let group = || films::story(&film.subject, &film.request, Some(&session.project_id));
        return Ok(About {
            subject: Some(film.subject.clone()),
            request: film.request.clone(),
            project: Some(session.project_id.clone()),
            session: film.session.clone(),
            film_session: Some(session.id.clone()),
            length: Some(film.length),
            chapter: chapter.map(|part| Chapter { group: group(), number: part.number, of: part.of }),
        });
    }
    if chapter.is_some() {
        return Err(usage("--chapter is for a session that was started to make a film: start one with `glasscode video make --length walkthrough`."));
    }
    let session = caller.session.as_deref().and_then(|id| ws.state.session(id));
    Ok(About { project: project_of(&ws.world(caller), storyboard, session), session: session.map(|session| session.id.clone()), ..About::default() })
}

/// The voice that was asked for when a storyboard's film session was started.
fn film_voice(ws: &Workspace, caller: &Caller, storyboard: &Path) -> Option<Reader> {
    film_session(ws, caller, storyboard).and_then(|(_, film)| film.voice)
}

/// Whether a render waits until the person has seen its storyboard: as its film session was started,
/// and else as their settings say now (`always`). Only the tab of a film session can show one, so with
/// that setting no other agent makes a film.
fn shown_first(person: bool, film: Option<&model::FilmRef>, always: bool) -> Result<bool, &'static str> {
    match film {
        // The person who makes it themselves has seen what they make.
        _ if person => Ok(false),
        Some(film) => Ok(film.storyboard_first || (always && !film.storyboard_waived)),
        None if always => Err("The person wants to see every storyboard before it is filmed, and only a session that was started for a film can show them one. Start it with `glasscode video make`, and say there what the film is about."),
        None => Ok(false),
    }
}

/// "a-video/storyboard.json", for the words of an op.
fn short(storyboard: &Path) -> String {
    let name = |path: Option<&Path>| path.and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{}/{}", name(storyboard.parent()), name(Some(storyboard)))
}

fn video_make(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let ask = crate::video_make::ask(ws, caller, op)?;
    plan(Kind::Start, ask.words(ws), move |ws, r, window, cx| crate::video_make::start(ws, ask, r, window, cx))
}

fn video_check(ws: &mut Workspace, _: &Caller, _: &Op) -> Planned {
    let env = ws.env.clone();
    read_later(move || answers::check(&paths::root(), &env, voice::key().is_some()))
}

fn video_guide(ws: &mut Workspace, _: &Caller, _: &Op) -> Planned {
    let env = ws.env.clone();
    read_later(move || answers::guide(&paths::root(), &env))
}

fn video_lint(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let asked = asked(ws, caller, op)?;
    let (env, person) = (ws.env.clone(), ws.caller_is_person(caller));
    let tts = film_voice(ws, caller, &asked.path).unwrap_or(ws.state.film_defaults.voice).to_look();
    read_later(move || match asked.find() {
        Ok(source) => told(person, answers::lint(&paths::root(), &env, &source, &tts)),
        Err(why) => failed(why),
    })
}

fn video_preview(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let asked = asked(ws, caller, op)?;
    // They look at the app's own copy, so this could not change it. It would only leave the session
    // with another storyboard than the one that is decided on.
    let theirs = ws.video.undecided(caller.session.as_deref().unwrap_or_default(), asked.path.parent().unwrap_or(&asked.path));
    if theirs && !ws.caller_is_person(caller) {
        return Err(failed("This film's storyboard is shown to the person, so it is not drawn again now. The render that waits for them ends with their answer: go on from that."));
    }
    let at = make::seconds(op.text("at")).map_err(usage)?;
    let tts = film_voice(ws, caller, &asked.path).unwrap_or(ws.state.film_defaults.voice).to_look();
    let (env, session, person) = (ws.env.clone(), caller.session.clone(), ws.caller_is_person(caller));
    let planned = plan(Kind::Board, format!("draw the contact sheet of {}", short(&asked.path)), {
        let asked = asked.clone();
        move |_, r, _, cx| {
            let job = r.job();
            let task = cx.background_spawn(async move {
                let drawn = asked.find().map_err(make::Unmade::from).and_then(|source| {
                    // It hears nothing: the voice only settles how long the lines take.
                    let sheet = make::preview(&paths::root(), &env, &source, &at, &tts, job.as_deref())?;
                    Ok((source.storyboard, sheet))
                });
                let sheet = drawn.as_ref().ok().map(|(storyboard, sheet)| Sheet { storyboard: storyboard.clone(), seconds: sheet.seconds });
                (sheet, told(person, answers::preview(drawn.map(|(_, sheet)| sheet), job.as_deref())))
            });
            cx.spawn(async move |this, cx| {
                let (sheet, reply) = task.await;
                let _ = this.update(cx, |ws, cx| {
                    if let Some(sheet) = sheet {
                        ws.video.sheets.insert(session.unwrap_or_default(), sheet);
                        ws.film_tabs_look(cx);
                        cx.notify();
                    }
                    ws.reply(r, reply);
                });
            })
            .detach();
        }
    });
    checked(planned, move || asked.find().map(drop).map_err(failed))
}

fn video_render(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let asked = asked(ws, caller, op)?;
    // One it was started with counts as asked for, when the session forgets to pass it on.
    let asked_voice = Reader::asked(op.text("voice")).map_err(usage)?.or_else(|| film_voice(ws, caller, &asked.path));
    let to_look = asked_voice.unwrap_or(ws.state.film_defaults.voice).to_look();
    let draft = op.on("draft");
    let chapter = op.text("chapter").map(Part::parse).transpose().map_err(usage)?;
    let about = about(ws, caller, &asked.path, chapter)?;
    let (env, session, person) = (ws.env.clone(), caller.session.clone(), ws.caller_is_person(caller));
    let shown_first = shown_first(person, film_session(ws, caller, &asked.path).map(|(_, film)| film), ws.state.film_defaults.storyboard_first).map_err(failed)?;
    let planned = plan(Kind::Board, format!("make a film from {}", short(&asked.path)), {
        let asked = asked.clone();
        move |ws, r, _, cx| {
            // `glasscode wait` and `glasscode cancel` reach the caller's job. One that only waits for
            // the answer has none: the window still shows how far it is, and stops it.
            let job = r.job().unwrap_or_else(Job::new);
            let asker = session.clone();
            let number = ws.video.begin(asked.path.clone(), session, job.clone());
            ws.video.reads_by(ws.state.film_defaults.voice);
            let default_voice = ws.video.default_voice.clone();
            let first_look = shown_first.then(FirstLook::new);
            if let Some(making) = ws.video.making.last_mut() {
                (making.chapter, making.first_look) = (chapter, first_look.clone());
            }
            // The session was closed while the person was asked whether it may.
            if let Some(gone) = asker.as_deref().filter(|id| ws.state.session(id).is_none()) {
                ws.video.stop_undecided(gone);
            }
            ws.watch_film(number, cx);
            let task = cx.background_spawn(async move {
                let root = paths::root();
                let project = about.project.clone();
                let voice = Chooser::new(move || {
                    let default = *default_voice.lock().unwrap_or_else(PoisonError::into_inner);
                    voice::for_film(asked_voice, default, project.as_deref())
                });
                let made = asked.find().map_err(make::Unmade::from).and_then(|source| make::render(&Order { root: root.clone(), env: (*env).clone(), source, draft, voice: voice.clone(), to_look, about, first_look }, &job));
                let film = made.as_ref().ok().map(|made| (made.film.id.clone(), made.replaced.iter().map(|film| film.id.clone()).collect()));
                // The list says whether a walkthrough has all its chapters now.
                let ready = made.as_ref().ok().map(|made| shelf::news(&shelf::read(&root).unwrap_or_default(), &made.film));
                (film, ready, answers::render(&Films::at(&root), made, voice.chosen(), &job))
            });
            cx.spawn(async move |this, cx| {
                let (film, ready, reply) = task.await;
                let _ = this.update(cx, |ws, cx| {
                    ws.video.end(number, film.as_ref(), &reply);
                    // It was told that its storyboard waits, and now it has more to say.
                    if film.is_none() && let Some(session) = &asker {
                        ws.film_not_told(session);
                    }
                    ws.film_tabs_look(cx);
                    ws.clean_films(cx);
                    if let Some(news) = ready {
                        ws.films_look(cx);
                        if let Some((film, name)) = news {
                            ws.film_is_ready(&film, name, cx);
                        }
                    }
                    cx.notify();
                    // The window keeps the plain words: they are for the person.
                    ws.reply(r, told(person, reply));
                });
            })
            .detach();
        }
    });
    checked(planned, move || asked.find().map(drop).map_err(failed))
}

fn video_list(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let filter = Filter {
        project: op.text("project").map(|word| ws.find_project_as(caller, word)).transpose()?,
        session: op.text("session").map(|word| ws.find_session(word, caller)).transpose()?,
        pr: op.number("pr"),
    };
    let (shown, person) = (shown(ws, caller), ws.caller_is_person(caller));
    let names: HashMap<String, String> = ws.state.projects.iter().map(|project| (project.id.clone(), project.name.clone())).collect();
    read_later(move || told(person, answers::list(&Films::at(&paths::root()), &filter, shown, |project| names.get(project).cloned())))
}

fn video_open(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let (word, folder) = (op.text("film").unwrap_or_default().to_string(), op.on("folder"));
    let (shown, person) = (shown(ws, caller), ws.caller_is_person(caller));
    plan(Kind::Show, format!("open the film {word}"), move |_, r, _, cx| {
        let task = cx.background_spawn(async move {
            let films = Films::at(&paths::root());
            let film = films.find(&word, shown).map_err(|error| format!("{error:#}"))?;
            let file = films.film(&film.id);
            if file.is_file() { Ok((film, file)) } else { Err(format!("The film “{}” is in the list, but its file is gone: {}.", film.title, file.display())) }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |ws, cx| {
                let (film, file) = match found {
                    Ok(found) => found,
                    Err(why) => return ws.reply(r, told(person, failed(why))),
                };
                let path = file.clone();
                crate::center::start_outside(
                    move || if folder { glasscode_core::sys::reveal_path(&path) } else { glasscode_core::sys::open_path(&path) },
                    move |ws, result, _| {
                        let place = if folder { " in its folder" } else { "" };
                        let reply = match result {
                            Ok(()) => Reply::ok(format!("Opened “{}”{place}.", film.title), json!({ "id": film.id, "path": file })),
                            Err(error) => failed(format!("Could not open “{}”{place}: {error}", film.title)),
                        };
                        ws.reply(r, told(person, reply));
                    },
                    cx,
                );
            });
        })
        .detach();
    })
}

fn video_delete(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let word = op.text("film").unwrap_or_default().to_string();
    let (shown, person) = (shown(ws, caller), ws.caller_is_person(caller));
    plan(Kind::Remove, format!("delete the film {word}"), move |ws, r, _, cx| {
        let (env, open) = (ws.env.clone(), ws.film_folders());
        let task = cx.background_spawn(async move {
            answers::delete(start::delete(&paths::root(), &env, &open, &word, shown))
        });
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |ws, cx| {
                if let Reply::Done { data, .. } = &reply {
                    ws.video.ready.retain(|id| data["id"] != id.as_str());
                    ws.film_tabs_look(cx);
                    ws.films_look(cx);
                    cx.notify();
                }
                ws.reply(r, told(person, reply));
            });
        })
        .detach();
    })
}

impl Workspace {
    /// While the film `number` is made, the window hears when its job says something new.
    fn watch_film(&self, number: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let going = this.update(cx, |ws, cx| {
                    ws.video.reads_by(ws.state.film_defaults.voice);
                    let news = ws.video.look();
                    if news == News::Storyboard {
                        ws.film_storyboards_wait(cx);
                    }
                    if news > News::Nothing {
                        cx.notify();
                    }
                    ws.video.is_making(number)
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(id: &str, replaced: &[&str]) -> (String, Vec<String>) {
        (id.into(), replaced.iter().map(|id| id.to_string()).collect())
    }

    /// `glasscode video render` in a shell tab of one project, typed in the folder of another whose
    /// rules keep its text on this computer.
    #[test]
    fn a_film_belongs_to_the_project_its_storyboard_is_in() {
        let project = |id: &str| ops::ProjectView { id: id.into(), name: id.into(), root: format!("/code/{id}").into(), hidden: false, key: None, repo: None };
        let world = World { projects: vec![project("shop"), project("secret")], ..World::default() };
        let tab: model::Session = serde_json::from_value(json!({ "id": "s-tab", "project_id": "shop", "worktree": "/code/shop", "branch": "main", "title": "Shell", "agent": "shell", "created_at": 1 })).unwrap();
        let of = |storyboard: &str, asker| project_of(&world, Path::new(storyboard), asker);
        assert_eq!(of("/code/secret/.show-me-how/a-video/storyboard.json", Some(&tab)).as_deref(), Some("secret"));
        assert_eq!(of("/code/shop/.show-me-how/a-video/storyboard.json", Some(&tab)).as_deref(), Some("shop"));
        assert_eq!(of("/elsewhere/a-video/storyboard.json", Some(&tab)).as_deref(), Some("shop"));
        assert_eq!(of("/elsewhere/a-video/storyboard.json", None), None);
    }

    #[test]
    fn the_window_knows_which_films_are_made_ready_and_failed() {
        let mut state = VideoState::default();
        let storyboard = PathBuf::from("/wt/shop/.show-me-how/a-video/storyboard.json");
        let job = Job::new();
        let first = state.begin(storyboard.clone(), Some("s-1".into()), job.clone());
        assert_eq!(state.look(), News::Nothing, "nothing said yet");
        job.step(2, 3, "drawing the film, 41%");
        assert_eq!((state.look(), state.look()), (News::Words, News::Nothing), "only what is new");
        assert_eq!(state.making[0].progress.as_ref().map(|progress| progress.text.as_str()), Some("drawing the film, 41%"));

        // The person agreed, and the job has not said anything since.
        job.step(1, 3, WAITS);
        state.look();
        state.making[0].waits = Some(Shown { seconds: 67., sheet: storyboard.with_file_name("sheet.png") });
        assert!(state.making[0].says().is_some());
        state.making[0].say(Said::Render);
        assert_eq!(state.making[0].says(), None);

        // It failed, by the narrator; tried again, that is forgotten.
        let why = "The narrator could not record it.";
        state.end(first, None, &Reply::Done { code: 1, text: format!("{why}\nadd --voice system."), data: json!({ "narrator_failed": true, "why": why, "try_voice": "system" }) });
        let failure = &state.failed[&storyboard];
        assert!(!state.is_making(first) && failure.try_system && failure.why == why);
        let second = state.begin(storyboard.clone(), Some("s-1".into()), Job::new());
        assert!(state.failed.is_empty() && first != second);

        // Stopped as asked is no failure.
        state.end(second, None, &Reply::Done { code: 1, text: "Cancelled.".into(), data: json!({ "status": "cancelled" }) });
        // Nor is a storyboard the person wants changed.
        let third = state.begin(storyboard.clone(), Some("s-1".into()), Job::new());
        state.end(third, None, &answers::asked("make the ending shorter"));
        assert!(state.failed.is_empty() && state.making.is_empty() && state.ready.is_empty());

        // A chapter that failed is made as that chapter again.
        let chapter = Part { number: 2, of: 3 };
        let number = state.begin(storyboard.clone(), None, Job::new());
        state.making[0].chapter = Some(chapter);
        state.end(number, None, &Reply::fail(1, "The disk is full."));
        assert_eq!(state.failed.remove(&storyboard).and_then(|failure| failure.chapter), Some(chapter));

        // A film made again takes the place of the earlier one.
        for film in [made("a", &[]), made("b", &[]), made("c", &["a"])] {
            let number = state.begin(storyboard.clone(), None, Job::new());
            state.end(number, Some(&film), &Reply::ok("Film ready.", json!({})));
        }
        assert_eq!(state.ready, ["b", "c"]);

        // One that was refused while another of the same storyboard waited: that one came out.
        let (waits, refused) = (state.begin(storyboard.clone(), None, Job::new()), state.begin(storyboard.clone(), None, Job::new()));
        state.end(refused, None, &Reply::fail(1, "A film of this session waits for its turn already."));
        assert!(state.failed.len() == 1 && !state.failed[&storyboard].try_system && state.failed[&storyboard].why.starts_with("A film of this session waits"));
        state.end(waits, Some(&made("d", &["b", "c"])), &Reply::ok("Film ready.", json!({})));
        assert!(state.failed.is_empty() && state.ready == ["d"]);
    }

    /// A failure is of the film, not of the file that was to be it.
    #[test]
    fn a_failure_goes_with_what_made_up_for_it() {
        let mut state = VideoState::default();
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let part = |number: u32| Some(Part { number, of: 3 });
        let end = |state: &mut VideoState, file: &str, chapter: Option<Part>, film: Option<&(String, Vec<String>)>, reply: Reply| {
            let number = state.begin(folder.join(file), Some("s-1".into()), Job::new());
            state.making.last_mut().unwrap().chapter = chapter;
            state.end(number, film, &reply);
        };
        let left = |state: &VideoState| state.failure(folder).map(|(storyboard, _)| storyboard.file_name().unwrap().to_string_lossy().into_owned());
        let failed = || Reply::fail(1, "The disk is full.");
        let ready = || Reply::ok("Film ready.", json!({}));

        // The agent wrote the storyboard anew, under another name.
        end(&mut state, "storyboard.json", None, None, failed());
        end(&mut state, "storyboard-2.json", None, Some(&made("a", &[])), ready());
        assert_eq!(left(&state), None);

        // A chapter that is not there is not made up for by the next one, and is by itself.
        end(&mut state, "storyboard-1.json", part(1), None, failed());
        end(&mut state, "storyboard-2.json", part(2), Some(&made("b", &[])), ready());
        assert_eq!(left(&state).as_deref(), Some("storyboard-1.json"));
        end(&mut state, "again.json", part(1), Some(&made("c", &[])), ready());
        assert_eq!(left(&state), None);

        // One was refused because another waited, and that one is stopped, or is to be changed.
        for reply in [Reply::Done { code: 1, text: "Cancelled.".into(), data: json!({ "status": "cancelled" }) }, answers::asked("shorter")] {
            let waits = state.begin(folder.join("storyboard-1.json"), Some("s-1".into()), Job::new());
            end(&mut state, "storyboard-2.json", None, None, Reply::fail(1, "A film of this session waits for its turn already."));
            assert_eq!(left(&state).as_deref(), Some("storyboard-2.json"));
            state.end(waits, None, &reply);
            assert_eq!(left(&state), None);
        }

        // Another film's folder is its own.
        state.failed.insert("/wt/shop/.show-me-how/another/storyboard.json".into(), Failure { why: "No.".into(), chapter: None, try_system: false });
        end(&mut state, "storyboard.json", None, Some(&made("d", &[])), ready());
        assert_eq!(state.failed.len(), 1);
    }

    /// A film session's folder is not cleaned while a film is made from it, by whoever.
    #[test]
    fn a_film_being_made_is_known_by_its_session_and_by_its_folder() {
        let mut state = VideoState::default();
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let job = Job::new();
        // The person makes it again.
        state.begin(folder.join("storyboard.json"), None, job.clone());
        state.begin("/wt/shop/.show-me-how/another/storyboard.json".into(), Some("s-2".into()), Job::new());
        // What went wrong and what was drawn are found by the folder too: the person's own command
        // names no session.
        let other = Path::new("/wt/shop/.show-me-how/a-vide");
        state.failed.insert(folder.join("storyboard.json"), Failure { why: "No.".into(), chapter: None, try_system: false });
        state.sheets.insert(String::new(), Sheet { storyboard: folder.join("storyboard.json"), seconds: 65. });
        assert!(state.failure(folder).is_some_and(|(storyboard, failure)| storyboard.ends_with("storyboard.json") && failure.why == "No.") && state.failure(other).is_none());
        assert!(state.sheet(folder).is_some() && state.sheet(other).is_none());
        assert!(state.is_from("s-1", folder) && state.is_from("s-2", Path::new("/wt/shop/.show-me-how/a-vide")));
        assert!(!state.is_from("s-1", Path::new("/wt/shop/.show-me-how/a-vide")));
        state.stop_from("s-1", folder);
        assert!(job.cancelled() && !state.making[1].job.cancelled());
    }

    /// The person has the storyboard of `state`'s last film before them.
    fn show(state: &mut VideoState) {
        let making = state.making.last_mut().unwrap();
        let (look, shown) = (FirstLook::new(), Shown { seconds: 61., sheet: "/home/work/take-1/sheet.png".into() });
        look.show(shown.clone());
        (making.first_look, making.waits) = (Some(look), Some(shown));
    }

    /// Only the tab of a film session can show its storyboard: once it is closed nobody can answer.
    #[test]
    fn a_storyboard_is_not_waited_for_once_its_session_is_closed() {
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let left = Left { session: "s-1".into(), worktree: "/wt/shop".into(), folder: folder.to_path_buf() };
        let mut state = VideoState::default();
        // Before the person, still drawn for them, agreed with, and one that nobody has to see.
        for file in ["waits.json", "drawn.json", "agreed.json", "plain.json"] {
            state.begin(folder.join(file), Some("s-1".into()), Job::new());
            match file {
                "waits.json" => show(&mut state),
                "drawn.json" => state.making.last_mut().unwrap().first_look = Some(FirstLook::new()),
                "agreed.json" => {
                    show(&mut state);
                    assert!(state.making.last_mut().unwrap().say(Said::Render));
                }
                _ => {}
            }
        }
        // Another film session makes one of its folder, and is there to show it.
        state.begin(folder.join("other.json"), Some("s-2".into()), Job::new());
        show(&mut state);
        let stopped = |state: &VideoState| state.making.iter().map(|making| making.job.cancelled()).collect::<Vec<_>>();
        state.leave(&left, false);
        assert_eq!(stopped(&state), [true, true, false, false, false]);
        state.leave(&left, true);
        assert_eq!(stopped(&state), [true; 5], "the folder goes with its worktree");
    }

    /// A session that asks once how far its render is and ends its turn looks for a moment as one that
    /// follows it. The person's words are there to be sent all the same.
    #[test]
    fn the_words_of_the_person_are_kept_until_somebody_has_them() {
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let change = |waits: bool, asks: bool| {
            let mut state = VideoState::default();
            state.begin(folder.join("storyboard.json"), Some("s-1".into()), Job::new());
            if waits {
                show(&mut state);
            }
            if asks {
                state.making[0].job.ask();
            }
            state.change("s-1", folder, "shorter")
        };
        let (message, follower) = change(true, true);
        assert!(message.starts_with("Not rendered, the person asks: shorter"), "{message:?}");
        assert!(follower.is_some_and(|job| job.followed() && !job.taken()));
        let (message, follower) = change(true, false);
        assert!(message.starts_with("Not rendered, the person asks: shorter") && follower.is_none());
        // No render waits for them: the words go as they are.
        assert!(matches!(change(false, true), (message, None) if message == "shorter"));
    }

    /// The window looks every half second, and the pictures take a while to be drawn.
    #[test]
    fn a_storyboard_is_the_persons_from_the_first_picture_on() {
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let mut state = VideoState::default();
        state.begin(folder.join("storyboard.json"), Some("s-1".into()), Job::new());
        assert!(!state.undecided("s-1", folder), "nobody has to see this one");
        state.making[0].first_look = Some(FirstLook::new());
        assert!(state.undecided("s-1", folder) && !state.undecided("s-2", Path::new("/wt/shop/.show-me-how/another")));
        show(&mut state);
        state.making[0].waits = None;
        assert!(state.undecided("s-1", folder), "the window has not looked yet");
        state.making[0].say(Said::Render);
        assert!(!state.undecided("s-1", folder));
    }

    fn film_session(id: &str, worktree: &Path, folder: &str) -> model::Session {
        let film = json!({ "folder": folder, "subject": { "kind": "topic", "reference": "t" }, "length": "quick", "storyboard_first": true });
        serde_json::from_value(json!({ "id": id, "project_id": "p", "worktree": worktree, "branch": "", "title": id, "agent": "claude", "created_at": 0, "film": film })).unwrap()
    }

    /// A film session can name another folder of its worktree. It is told of, and shown, as its film.
    #[test]
    fn a_film_is_made_by_the_session_that_asked_for_it() {
        let worktree = Path::new("/wt/shop");
        let sessions = [film_session("f-1", worktree, "a-video"), film_session("f-2", worktree, "b-video")];
        let storyboard = |folder: &str| worktree.join(".show-me-how").join(folder).join("storyboard.json");
        let of = |asker: Option<&str>, folder: &str| maker(&sessions, asker, &storyboard(folder)).map(|session| session.id.as_str());
        assert_eq!(of(Some("f-1"), "other"), Some("f-1"));
        assert_eq!(of(Some("f-1"), "b-video"), Some("f-1"));
        // The person's own, and one of a session that makes no film.
        assert_eq!((of(None, "b-video"), of(Some("s-1"), "b-video"), of(None, "other")), (Some("f-2"), Some("f-2"), None));
    }

    /// "Try again" in a project that is a plain folder.
    #[test]
    fn a_button_finds_the_storyboard_of_a_folder_without_git() {
        let shop = Path::new("/notes/shop");
        let folder = shop.join(".show-me-how").join("a-video");
        let place = |sessions: &[model::Session]| place_of(sessions, &folder.join("storyboard.json"));
        assert_eq!(place(&[film_session("f-1", shop, "a-video")]), Place::Worktree(shop.into()), "git is not asked");
        assert_eq!(place(&[]), Place::Folder(folder.clone()), "no film session: where git says");
    }

    /// A film that waits for the person is not one that is only being made.
    #[test]
    fn a_film_knows_whether_its_storyboard_is_shown_first() {
        let mut state = VideoState::default();
        state.begin("/wt/shop/.show-me-how/a-video/storyboard.json".into(), Some("s-1".into()), Job::new());
        let making = &mut state.making[0];
        assert!(!making.draws_first(), "this one goes straight to its film");
        making.first_look = Some(FirstLook::new());
        assert!(making.draws_first());
        making.told = true;
        assert!(!making.draws_first(), "they have it before them, or have answered");
        // It is not one that waits for the person.
        assert!(!making.say(Said::Render) && state.waiting("s-1", Path::new("/elsewhere")).is_none());
    }

    /// Two storyboards of one session wait. The person agrees with the one whose pictures they see.
    #[test]
    fn the_person_agrees_with_the_storyboard_on_the_screen() {
        let mut state = VideoState::default();
        let folder = Path::new("/wt/shop/.show-me-how/a-video");
        let shown = |take: &str| Shown { seconds: 61., sheet: Path::new("/home/work").join(take).join("sheet.png") };
        for (file, take) in [("storyboard.json", "take-1"), ("storyboard-2.json", "take-2")] {
            state.begin(folder.join(file), Some("s-1".into()), Job::new());
            let making = state.making.last_mut().unwrap();
            (making.first_look, making.waits) = (Some(FirstLook::new()), Some(shown(take)));
        }
        let left = |state: &VideoState| state.making.iter().map(|making| making.waits.is_some()).collect::<Vec<_>>();
        // The picture that lies beside the storyboard is the session's, and a film's picture is no storyboard.
        for other in [None, Some(folder.join("sheet.png")), Some("/home/films/one.png".into())] {
            assert!(!state.agree(other.as_deref()) && left(&state) == [true, true], "{other:?}");
        }
        state.agree(Some(&shown("take-2").sheet));
        assert_eq!(left(&state), [true, false]);
        assert_eq!(state.waits("s-1", folder), Some(&shown("take-1")));
        // One that waits comes before one that is only being made.
        state.making.reverse();
        assert_eq!(state.in_hand("s-1", folder).map(|making| making.number), Some(1));
    }

    /// The setting holds where a film is made, whoever asks: also for a session that nobody started
    /// for a film, and for a film session that was started before it was switched on.
    #[test]
    fn no_agent_makes_a_film_past_the_person_who_wants_to_see_it_first() {
        let film = |first: bool, waived: bool| -> model::FilmRef { serde_json::from_value(json!({ "folder": "a-video", "subject": { "kind": "topic", "reference": "t" }, "length": "quick", "storyboard_first": first, "storyboard_waived": waived })).unwrap() };
        assert!(shown_first(false, None, true).unwrap_err().contains("glasscode video make"));
        assert_eq!(shown_first(false, None, false), Ok(false));
        assert_eq!(shown_first(true, None, true), Ok(false), "the person's own command");
        for (first, waived, always, shows) in [(false, false, false, false), (true, false, false, true), (false, false, true, true), (true, false, true, true), (false, true, true, false), (false, true, false, false)] {
            assert_eq!(shown_first(false, Some(&film(first, waived)), always), Ok(shows), "{first}, {waived}, {always}");
        }
    }

    #[test]
    fn an_op_names_a_storyboard_by_its_folder_and_file() {
        assert_eq!(short(Path::new("/wt/shop/.show-me-how/a-video/storyboard.json")), "a-video/storyboard.json");
    }

    /// Each handler plans its op's kind (Settings › Permissions asks by it), and every op of the
    /// noun has one.
    #[test]
    fn every_video_op_has_a_handler_that_plans_its_kind() {
        let source = include_str!("video_ops.rs");
        let source = &source[..source.find("#[cfg(test)]\nmod tests").unwrap()];
        for op in glasscode_core::ops::OPS.iter().filter(|op| op.name.starts_with("video.")) {
            let function = op.name.replace('.', "_");
            assert_eq!(HANDLERS.iter().filter(|(name, _)| *name == op.name).count(), 1, "{}", op.name);
            let body = source.split(&format!("\nfn {function}(")).nth(1).unwrap().split("\nfn ").next().unwrap();
            let planned = body.split("plan(Kind::").nth(1).map(|rest| rest.split(',').next().unwrap().to_string());
            let kind = planned.or_else(|| body.contains("read_later(").then(|| "Read".into()));
            assert!(kind == Some(format!("{:?}", op.kind_v1)), "{}: {kind:?}", op.name);
        }
    }
}
