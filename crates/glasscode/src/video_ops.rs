//! The films' ops (`video.*`, docs/show-me-how-design.md, 6.6): who calls and from which worktree,
//! then the core makes, lists and shows them (`glasscode_core::video`), off the main thread. What
//! the window shows of a film while it is made is kept here too ([`VideoState`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use glasscode_core::caller::Caller as Channel;
use glasscode_core::control::{Kind, Reply};
use glasscode_core::ops::job::{Job, Progress};
use glasscode_core::ops::{self, Op, World};
use glasscode_core::video::answers::{self, told};
use glasscode_core::video::films::{Film, Films, Filter};
use glasscode_core::video::make::{self, About, Order, Source, Stranger};
use glasscode_core::video::start::{self, Left};
use glasscode_core::video::storyboard::Place;
use glasscode_core::video::voice::{self, Reader};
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
    /// Counts the films asked for.
    asked: u64,
}

/// A film being made.
pub struct Making {
    number: u64,
    pub storyboard: PathBuf,
    /// The session that asked.
    pub session: Option<String>,
    /// Its stop.
    pub job: Arc<Job>,
    /// How far it was when the window last looked.
    pub progress: Option<Progress>,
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
    /// Gemini could not read it, and this computer's voice still may: the tab offers it.
    pub try_system: bool,
}

impl VideoState {
    pub(crate) fn begin(&mut self, storyboard: PathBuf, session: Option<String>, job: Arc<Job>) -> u64 {
        self.asked += 1;
        self.failed.remove(&storyboard);
        self.making.push(Making { number: self.asked, storyboard, session, job, progress: None });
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
                // One that was asked for meanwhile, and refused.
                self.failed.remove(&making.storyboard);
            }
            // The person, or whoever asked for it, stopped it: nothing went wrong.
            (None, Reply::Done { data, .. }) if data["status"] == "cancelled" => {}
            (None, Reply::Done { text, data, .. }) => {
                // Without the words for the command line, when there are some.
                let why = data["why"].as_str().unwrap_or(text).to_string();
                self.failed.insert(making.storyboard, Failure { why, try_system: data["try_voice"] == Reader::System.key() });
            }
            (None, Reply::Waiting { .. }) => {}
        }
    }

    /// Take what the jobs say now; whether any of it is new.
    fn look(&mut self) -> bool {
        let mut new = false;
        for making in &mut self.making {
            let progress = making.job.progress();
            new |= progress != making.progress;
            making.progress = progress;
        }
        new
    }

    /// The films being made from `folder`, or asked for by `session`.
    pub(crate) fn made_from<'a>(&'a self, session: &'a str, folder: &'a Path) -> impl Iterator<Item = &'a Making> {
        self.making.iter().filter(move |making| making.session.as_deref() == Some(session) || paths::below(folder, &making.storyboard).is_some())
    }

    pub(crate) fn is_from(&self, session: &str, folder: &Path) -> bool {
        self.made_from(session, folder).next().is_some()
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
    strangers: Arc<Vec<Stranger>>,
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
        // A button of the app names the whole path.
        Channel::Ui => Place::Folder(whole(None).parent().unwrap_or(Path::new("")).to_path_buf()),
        _ => match &caller.cwd {
            Some(cwd) => Place::Folder(cwd.clone()),
            None => return Err(failed("Run this in the worktree the storyboard is in.")),
        },
    };
    let path = glasscode_core::sys::clean_path(&whole(caller.cwd.as_deref().or(match &place {
        Place::Worktree(worktree) => Some(worktree.as_path()),
        Place::Folder(_) => None,
    })));
    Ok(Asked { place, path, world: Arc::new(world), strangers: Arc::new(strangers(ws)) })
}

/// Where the quarantined sessions work. It is asked of the worktree and not of who calls: the
/// person's own click films such a session's storyboard with the same worktree around it.
pub(crate) fn strangers(ws: &Workspace) -> Vec<Stranger> {
    let quarantined = ws.state.sessions.iter().filter(|session| ws.control.authority.origin(&session.id) == gate::SessionOrigin::Quarantine);
    quarantined.map(|session| Stranger { worktree: session.worktree.clone(), checkout: ws.state.project(&session.project_id).map(|project| project.root.clone()) }).collect()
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
        _ => ws.state.sessions.iter().filter_map(makes).find(|(session, _)| Left::of(session).is_some_and(|left| paths::below(&left.folder, storyboard).is_some())),
    }
}

/// What the list says of a film this caller makes, beside what its storyboard says. The one place
/// that knows whose film it is: a film session's is about what the session was started for, and any
/// other about its title.
fn about(ws: &Workspace, caller: &Caller, storyboard: &Path) -> About {
    if let Some((session, film)) = film_session(ws, caller, storyboard) {
        return About {
            subject: Some(film.subject.clone()),
            request: film.request.clone(),
            project: Some(session.project_id.clone()),
            session: film.session.clone(),
            film_session: Some(session.id.clone()),
            length: Some(film.length),
            chapter: None,
        };
    }
    let session = caller.session.as_deref().and_then(|id| ws.state.session(id));
    let project = session.map(|session| session.project_id.clone()).or_else(|| ws.world(caller).project_at(storyboard));
    About { project, session: session.map(|session| session.id.clone()), ..About::default() }
}

/// The voice that was asked for when a storyboard's film session was started.
fn film_voice(ws: &Workspace, caller: &Caller, storyboard: &Path) -> Option<Reader> {
    film_session(ws, caller, storyboard).and_then(|(_, film)| film.voice)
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
    let default = ws.state.film_defaults.voice;
    let draft = op.on("draft");
    let about = about(ws, caller, &asked.path);
    let (env, session, person) = (ws.env.clone(), caller.session.clone(), ws.caller_is_person(caller));
    let planned = plan(Kind::Board, format!("make a film from {}", short(&asked.path)), {
        let asked = asked.clone();
        move |ws, r, _, cx| {
            // `glasscode wait` and `glasscode cancel` reach the caller's job. One that only waits for
            // the answer has none: the window still shows how far it is, and stops it.
            let job = r.job().unwrap_or_else(Job::new);
            let number = ws.video.begin(asked.path.clone(), session, job.clone());
            ws.watch_film(number, cx);
            let task = cx.background_spawn(async move {
                let root = paths::root();
                let voice = voice::for_film(asked_voice, default, about.project.as_deref());
                let made = asked.find().map_err(make::Unmade::from).and_then(|source| make::render(&Order { root: root.clone(), env: (*env).clone(), source, draft, tts: voice.tts.clone(), about }, &job));
                let film = made.as_ref().ok().map(|made| (made.film.id.clone(), made.replaced.iter().map(|film| film.id.clone()).collect()));
                let ready = made.as_ref().ok().map(|made| made.film.clone());
                (film, ready, answers::render(&Films::at(&root), made, &voice, &job))
            });
            cx.spawn(async move |this, cx| {
                let (film, ready, reply) = task.await;
                let _ = this.update(cx, |ws, cx| {
                    ws.video.end(number, film.as_ref(), &reply);
                    ws.film_tabs_look(cx);
                    ws.clean_films(cx);
                    if let Some(ready) = ready {
                        ws.films_look(cx);
                        ws.film_is_ready(&ready, cx);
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
            let root = paths::root();
            // While the film is there: the engine looks at it before it removes what it was made from.
            start::deleted(&root, &env, &open, &word, &shown);
            answers::delete(&Films::at(&root), &word, shown)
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
                    if ws.video.look() {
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

    #[test]
    fn the_window_knows_which_films_are_made_ready_and_failed() {
        let mut state = VideoState::default();
        let storyboard = PathBuf::from("/wt/shop/.show-me-how/a-video/storyboard.json");
        let job = Job::new();
        let first = state.begin(storyboard.clone(), Some("s-1".into()), job.clone());
        assert!(!state.look(), "nothing said yet");
        job.step(2, 3, "drawing the film, 41%");
        assert!(state.look() && !state.look(), "only what is new");
        assert_eq!(state.making[0].progress.as_ref().map(|progress| progress.text.as_str()), Some("drawing the film, 41%"));

        // It failed, by the narrator; tried again, that is forgotten.
        let why = "The narrator could not record it.";
        state.end(first, None, &Reply::Done { code: 1, text: format!("{why}\nadd --voice system."), data: json!({ "narrator_failed": true, "why": why, "try_voice": "system" }) });
        let failure = &state.failed[&storyboard];
        assert!(!state.is_making(first) && failure.try_system && failure.why == why);
        let second = state.begin(storyboard.clone(), Some("s-1".into()), Job::new());
        assert!(state.failed.is_empty() && first != second);

        // Stopped as asked is no failure.
        state.end(second, None, &Reply::Done { code: 1, text: "Cancelled.".into(), data: json!({ "status": "cancelled" }) });
        assert!(state.failed.is_empty() && state.making.is_empty() && state.ready.is_empty());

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
        state.failed.insert(folder.join("storyboard.json"), Failure { why: "No.".into(), try_system: false });
        state.sheets.insert(String::new(), Sheet { storyboard: folder.join("storyboard.json"), seconds: 65. });
        assert!(state.failure(folder).is_some_and(|(storyboard, failure)| storyboard.ends_with("storyboard.json") && failure.why == "No.") && state.failure(other).is_none());
        assert!(state.sheet(folder).is_some() && state.sheet(other).is_none());
        assert!(state.is_from("s-1", folder) && state.is_from("s-2", Path::new("/wt/shop/.show-me-how/a-vide")));
        assert!(!state.is_from("s-1", Path::new("/wt/shop/.show-me-how/a-vide")));
        state.stop_from("s-1", folder);
        assert!(job.cancelled() && !state.making[1].job.cancelled());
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
