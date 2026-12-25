//! The films' ops (`video.*`, docs/show-me-how-design.md, 6.6): who calls and from which worktree,
//! then the core makes, lists and shows them (`glasscode_core::video`), off the main thread. What
//! the window shows of a film while it is made is kept here too ([`VideoState`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use glasscode_core::caller::Caller as Channel;
use glasscode_core::control::{Kind, Reply};
use glasscode_core::ops::Op;
use glasscode_core::ops::job::{Job, Progress};
use glasscode_core::paths;
use glasscode_core::video::films::{Films, Filter};
use glasscode_core::video::make::{self, About, Order};
use glasscode_core::video::storyboard::Place;
use glasscode_core::video::{Tts, answers};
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
#[allow(dead_code)] // The Show me how tab shows it (S7 of docs/show-me-how-slices.md).
pub struct Sheet {
    pub storyboard: PathBuf,
    pub path: PathBuf,
    /// How long the film will run.
    pub seconds: f64,
}

/// Why there is no film.
#[allow(dead_code)] // The Show me how tab says it (S7).
pub struct Failure {
    pub session: Option<String>,
    pub why: String,
    /// The narrator could not read it: another voice still may.
    pub narrator: bool,
}

impl VideoState {
    fn begin(&mut self, storyboard: PathBuf, session: Option<String>, job: Arc<Job>) -> u64 {
        self.asked += 1;
        self.failed.remove(&storyboard);
        self.making.push(Making { number: self.asked, storyboard, session, job, progress: None });
        self.asked
    }

    /// The film `number` ended with `reply`; `made` is its id, and the id of the film it replaced.
    fn end(&mut self, number: u64, made: Option<&(String, Option<String>)>, reply: &Reply) {
        let Some(at) = self.making.iter().position(|making| making.number == number) else { return };
        let making = self.making.remove(at);
        match (made, reply) {
            (Some((id, replaced)), _) => {
                self.ready.retain(|ready| Some(ready) != replaced.as_ref());
                self.ready.push(id.clone());
            }
            // The person, or whoever asked for it, stopped it: nothing went wrong.
            (None, Reply::Done { data, .. }) if data["status"] == "cancelled" => {}
            (None, Reply::Done { text, data, .. }) => {
                self.failed.insert(making.storyboard, Failure { session: making.session, why: text.clone(), narrator: data["narrator_failed"] == true });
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

    fn is_making(&self, number: u64) -> bool {
        self.making.iter().any(|making| making.number == number)
    }
}

/// Where the storyboard a caller names must lie, and the whole path it named.
fn place(ws: &Workspace, caller: &Caller, op: &Op) -> Result<(Place, PathBuf), Reply> {
    let given = op.text("storyboard").unwrap_or_default().trim().to_string();
    let whole = |base: Option<&Path>| ws.world(caller).expand(&given, base);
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
    let path = whole(caller.cwd.as_deref().or(match &place {
        Place::Worktree(worktree) => Some(worktree.as_path()),
        Place::Folder(_) => None,
    }));
    Ok((place, path))
}

/// What the list says of a film this caller makes, beside what its storyboard says. The one place
/// that knows whose film it is: a film session's subject and request come here (S6 of
/// docs/show-me-how-slices.md); until then a film is about its title.
fn about(ws: &Workspace, caller: &Caller, storyboard: &Path) -> About {
    let session = caller.session.as_deref().and_then(|id| ws.state.session(id));
    let project = session.map(|session| session.project_id.clone()).or_else(|| ws.world(caller).project_at(storyboard));
    About { project, session: session.map(|session| session.id.clone()), ..About::default() }
}

/// "a-video/storyboard.json", for the words of an op.
fn short(storyboard: &Path) -> String {
    let name = |path: Option<&Path>| path.and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{}/{}", name(storyboard.parent()), name(Some(storyboard)))
}

fn video_make(_: &mut Workspace, _: &Caller, _: &Op) -> Planned {
    Err(failed("Not yet: films are started from here in a later slice."))
}

fn video_check(ws: &mut Workspace, _: &Caller, _: &Op) -> Planned {
    let env = ws.env.clone();
    read_later(move || answers::check(&paths::root(), &env))
}

fn video_guide(ws: &mut Workspace, _: &Caller, _: &Op) -> Planned {
    let env = ws.env.clone();
    read_later(move || answers::guide(&paths::root(), &env))
}

fn video_lint(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let (place, path) = place(ws, caller, op)?;
    let env = ws.env.clone();
    read_later(move || match place.find(&path) {
        Ok((worktree, storyboard)) => answers::lint(&paths::root(), &env, &worktree, &storyboard, &Tts::System),
        Err(why) => failed(why),
    })
}

fn video_preview(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let (place, path) = place(ws, caller, op)?;
    let at = make::seconds(op.text("at")).map_err(usage)?;
    let (env, session) = (ws.env.clone(), caller.session.clone());
    let planned = plan(Kind::Board, format!("draw the contact sheet of {}", short(&path)), {
        let (place, path) = (place.clone(), path.clone());
        move |_, r, _, cx| {
            let job = r.job();
            let task = cx.background_spawn(async move {
                let drawn = place.find(&path).map_err(make::Unmade::from).and_then(|(worktree, storyboard)| {
                    // It hears nothing: the voice only settles how long the lines take.
                    let sheet = make::preview(&paths::root(), &env, &worktree, &storyboard, &at, &Tts::System, job.as_deref())?;
                    Ok((storyboard, sheet))
                });
                let sheet = drawn.as_ref().ok().map(|(storyboard, sheet)| Sheet { storyboard: storyboard.clone(), path: sheet.out.clone(), seconds: sheet.seconds });
                (sheet, answers::preview(drawn.map(|(_, sheet)| sheet), job.as_deref()))
            });
            cx.spawn(async move |this, cx| {
                let (sheet, reply) = task.await;
                let _ = this.update(cx, |ws, cx| {
                    if let Some(sheet) = sheet {
                        ws.video.sheets.insert(session.unwrap_or_default(), sheet);
                        cx.notify();
                    }
                    ws.reply(r, reply);
                });
            })
            .detach();
        }
    });
    checked(planned, move || place.find(&path).map(drop).map_err(failed))
}

fn video_render(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let (place, path) = place(ws, caller, op)?;
    let voice = make::voice_for(op.text("voice")).map_err(usage)?;
    let draft = op.on("draft");
    let about = about(ws, caller, &path);
    let (env, session) = (ws.env.clone(), caller.session.clone());
    let planned = plan(Kind::Board, format!("make a film from {}", short(&path)), {
        let (place, path) = (place.clone(), path.clone());
        move |ws, r, _, cx| {
            // `glasscode wait` and `glasscode cancel` reach the caller's job. One that only waits for
            // the answer has none: the window still shows how far it is, and stops it.
            let job = r.job().unwrap_or_else(Job::new);
            let number = ws.video.begin(path.clone(), session, job.clone());
            ws.watch_film(number, cx);
            let task = cx.background_spawn(async move {
                let root = paths::root();
                let made = place.find(&path).map_err(make::Unmade::from).and_then(|(worktree, storyboard)| {
                    make::render(&Order { root: root.clone(), env: (*env).clone(), worktree, storyboard, draft, tts: voice.tts, about }, &job)
                });
                let film = made.as_ref().ok().map(|made| (made.film.id.clone(), made.replaced.as_ref().map(|film| film.id.clone())));
                let title = made.as_ref().ok().map(|made| made.film.title.clone());
                (film, title, answers::render(&Films::at(&root), made, voice.note.as_deref(), &job))
            });
            cx.spawn(async move |this, cx| {
                let (film, title, reply) = task.await;
                let _ = this.update(cx, |ws, cx| {
                    ws.video.end(number, film.as_ref(), &reply);
                    match title {
                        Some(title) => ws.show_toast(format!("Film ready: {title}"), cx),
                        None => cx.notify(),
                    }
                    ws.reply(r, reply);
                });
            })
            .detach();
        }
    });
    checked(planned, move || place.find(&path).map(drop).map_err(failed))
}

fn video_list(ws: &mut Workspace, caller: &Caller, op: &Op) -> Planned {
    let filter = Filter {
        project: op.text("project").map(|word| ws.find_project_as(caller, word)).transpose()?,
        session: op.text("session").map(|word| ws.find_session(word, caller)).transpose()?,
        pr: op.number("pr"),
    };
    // A film of a project that is switched off is as hidden as its sessions.
    let hidden = ws.state.hidden_projects.clone();
    let names: HashMap<String, String> = ws.state.projects.iter().map(|project| (project.id.clone(), project.name.clone())).collect();
    read_later(move || {
        let shown = |project: Option<&String>| project.is_none_or(|project| !hidden.contains(project));
        answers::list(&Films::at(&paths::root()), &filter, |film| shown(film.project.as_ref()), |project| names.get(project).cloned())
    })
}

fn video_open(_: &mut Workspace, _: &Caller, op: &Op) -> Planned {
    let (word, folder) = (op.text("film").unwrap_or_default().to_string(), op.on("folder"));
    plan(Kind::Show, format!("open the film {word}"), move |_, r, _, cx| {
        let task = cx.background_spawn(async move {
            let films = Films::at(&paths::root());
            let film = films.find(&word).map_err(|error| format!("{error:#}"))?;
            let file = films.film(&film.id);
            if file.is_file() { Ok((film, file)) } else { Err(format!("The film “{}” is in the list, but its file is gone: {}.", film.title, file.display())) }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |ws, cx| {
                let (film, file) = match found {
                    Ok(found) => found,
                    Err(why) => return ws.reply(r, failed(why)),
                };
                let path = file.clone();
                crate::center::start_outside(
                    move || if folder { glasscode_core::sys::reveal_path(&path) } else { glasscode_core::sys::open_path(&path) },
                    move |ws, result, _| {
                        let place = if folder { " in its folder" } else { "" };
                        ws.reply(r, match result {
                            Ok(()) => Reply::ok(format!("Opened “{}”{place}.", film.title), json!({ "id": film.id, "path": file })),
                            Err(error) => failed(format!("Could not open “{}”{place}: {error}", film.title)),
                        });
                    },
                    cx,
                );
            });
        })
        .detach();
    })
}

fn video_delete(_: &mut Workspace, _: &Caller, op: &Op) -> Planned {
    let word = op.text("film").unwrap_or_default().to_string();
    plan(Kind::Remove, format!("delete the film {word}"), move |_, r, _, cx| {
        let task = cx.background_spawn(async move { answers::delete(&Films::at(&paths::root()), &word) });
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |ws, cx| {
                if let Reply::Done { data, .. } = &reply {
                    ws.video.ready.retain(|id| data["id"] != id.as_str());
                    cx.notify();
                }
                ws.reply(r, reply);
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

    fn made(id: &str, replaced: Option<&str>) -> (String, Option<String>) {
        (id.into(), replaced.map(str::to_string))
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
        state.end(first, None, &Reply::Done { code: 1, text: "The narrator could not record it.".into(), data: json!({ "narrator_failed": true }) });
        let failure = &state.failed[&storyboard];
        assert!(!state.is_making(first) && failure.narrator && failure.session.as_deref() == Some("s-1") && failure.why.contains("narrator"));
        let second = state.begin(storyboard.clone(), Some("s-1".into()), Job::new());
        assert!(state.failed.is_empty() && first != second);

        // Stopped as asked is no failure.
        state.end(second, None, &Reply::Done { code: 1, text: "Cancelled.".into(), data: json!({ "status": "cancelled" }) });
        assert!(state.failed.is_empty() && state.making.is_empty() && state.ready.is_empty());

        // A film made again takes the place of the earlier one.
        for film in [made("a", None), made("b", None), made("c", Some("a"))] {
            let number = state.begin(storyboard.clone(), None, Job::new());
            state.end(number, Some(&film), &Reply::ok("Film ready.", json!({})));
        }
        assert_eq!(state.ready, ["b", "c"]);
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
            assert!(kind == Some(format!("{:?}", op.kind_v1)) || op.name == "video.make", "{}: {kind:?}", op.name);
        }
    }
}
