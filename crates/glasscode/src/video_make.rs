//! Starting the session that makes a film (`glasscode video make`, docs/show-me-how-design.md, 6.4),
//! and removing what it leaves when it is done with. The core settles what the film is about, whose
//! text it reads and what it is told (`glasscode_core::video::start`); here is what the app alone
//! knows: its sessions, their accounts, and who asked.
//!
//! Three parts: [`ask`] reads the words and [`start`] what the window knows, both on the main thread;
//! then everything that needs the disk, git, GitHub or the engine runs in the background; then
//! [`begin`] starts the session on the main thread, and marks it quarantined before its agent runs.

use std::path::{Path, PathBuf};

use glasscode_core::control::Reply;
use glasscode_core::gate::SessionOrigin;
use glasscode_core::linear::short_title;
use glasscode_core::model::{AgentKind, FilmRef, Session, new_id, now};
use glasscode_core::ops::Op;
use glasscode_core::video::answers::{self, told};
use glasscode_core::video::catch_up;
use glasscode_core::video::digest::{Input, Link};
use glasscode_core::video::films::Length;
use glasscode_core::video::make::Unmade;
use glasscode_core::video::start::{self, Asked, Left, Matter, Order, Pull, Reads, Ready, Talk, What, Wishes};
use glasscode_core::video::voice::{Narrator, Reader};
use glasscode_core::{activity, paths};
use gpui::{AppContext as _, Context, Window};
use serde_json::json;

use crate::commands::{agent_of, home_relative, short};
use crate::control_ui::{Caller, Responder};
use crate::ops_run::{failed, usage};
use crate::video_ops::strangers;
use crate::workspace::Workspace;

/// A film as it is asked for, its names resolved.
pub(crate) struct Ask {
    what: What,
    project: String,
    /// The session it is asked in.
    asker: Option<String>,
    request: String,
    since_ms: Option<u64>,
    /// None: the agent of the session it is about, or is asked in.
    agent: Option<AgentKind>,
    length: Length,
    tone: Narrator,
    /// None: as Settings say when the film is rendered.
    voice: Option<Reader>,
    /// The person sees the storyboard before the film is recorded.
    storyboard_first: bool,
    /// The person said no to that for this film, though their settings say yes.
    storyboard_waived: bool,
    /// Show the session, not only start it.
    open: bool,
}

impl Ask {
    /// What it starts, for the person to allow.
    pub(crate) fn words(&self, ws: &Workspace) -> String {
        let project = ws.state.project(&self.project).map(|project| project.name.clone()).unwrap_or_default();
        let about = match &self.what {
            What::Session(id) => format!("“{}”", ws.state.session(id).map(|session| ws.session_title(session)).unwrap_or_default()),
            What::PullRequest { number, .. } => format!("pull request #{number} in {project}"),
            What::Topic { .. } => format!("“{}” in {project}", short_title(&self.request, 46)),
            What::Branch { worktree, .. } => format!("the work in {}", home_relative(worktree)),
        };
        format!("start a session that makes a film about {about}")
    }

    /// The session whose agent and account make the film: the one it is about, else the one that
    /// asked. A terminal has neither.
    fn source<'a>(&self, ws: &'a Workspace) -> Option<&'a Session> {
        let id = match &self.what {
            What::Session(id) => Some(id),
            _ => self.asker.as_ref(),
        };
        ws.state.session(id?).filter(|session| session.agent != AgentKind::Shell)
    }

    /// The session a topic was asked in, when there is a conversation here to read: a terminal has
    /// none, one on the server has its file there, and that of another project is not about this one.
    fn asked_in<'a>(&self, ws: &'a Workspace) -> Option<&'a Session> {
        let session = ws.state.session(self.asker.as_ref()?)?;
        (session.agent != AgentKind::Shell && session.film.is_none() && session.project_id == self.project && !ws.runs_elsewhere(&session.id)).then_some(session)
    }

    fn maker(&self, ws: &Workspace) -> Result<(AgentKind, Option<String>), Reply> {
        let source = self.source(ws);
        let agent = self.agent.or(source.map(|session| session.agent)).unwrap_or_else(|| ws.default_agent(&self.project, false).0);
        let agent = if agent == AgentKind::Shell { AgentKind::Claude } else { agent };
        let same = source.filter(|session| session.agent == agent).and_then(|session| session.account_id.clone()).filter(|id| ws.state.account(id).is_some());
        Ok((agent, if same.is_some() { same } else { ws.find_account(agent, None)? }))
    }

    /// The sessions whose text the film session reads, with their origins now.
    fn sessions(&self, ws: &Workspace) -> Vec<(String, SessionOrigin)> {
        let about = match &self.what {
            What::Session(id) => Some(id),
            _ => None,
        };
        about.into_iter().chain(&self.asker).map(|id| (id.clone(), ws.control.authority.origin(id))).collect()
    }
}

/// What `glasscode video make` says.
pub(crate) fn ask(ws: &Workspace, caller: &Caller, op: &Op) -> Result<Ask, Reply> {
    let makes_a_film = |id: &str| ws.state.session(id).is_some_and(|session| session.film.is_some());
    // A film session that read "make a film" would start another one, and that one the next.
    if !ws.caller_is_person(caller) && caller.session.as_deref().is_some_and(makes_a_film) {
        return Err(failed("This session makes a film already: run `glasscode video guide` and follow it."));
    }
    let named = op.text("session").map(|word| ws.find_session(word, caller)).transpose()?;
    let project = match named.as_deref().and_then(|id| ws.state.session(id)) {
        Some(session) => session.project_id.clone(),
        None => ws.project_for(caller, op.text("project"))?,
    };
    let topic = op.text("topic").unwrap_or_default().trim();
    let in_session = caller.session.as_deref().and_then(|id| ws.state.session(id));
    let asked = Asked { topic, session: named.as_deref(), pr: op.number("pr"), project: &project, caller: in_session.map(|session| (session.id.as_str(), session.agent != AgentKind::Shell)) };
    let mut what = start::what(&asked, &ws.world(caller)).map_err(usage)?;
    if let What::Session(id) = &what {
        let session = ws.state.session(id).ok_or_else(|| failed("That session is gone."))?;
        if session.film.is_some() {
            return Err(failed(format!("“{}” makes a film itself. Say which session or topic this one is about.", ws.session_title(session))));
        }
        if ws.runs_elsewhere(id) {
            return Err(failed(format!("“{}” runs on the server now, and films are made on this computer. Move it here first.", ws.session_title(session))));
        }
        // A terminal has no conversation: its film is about the work in its worktree.
        if session.agent == AgentKind::Shell {
            let (project, worktree) = (project.clone(), session.worktree.clone());
            what = if topic.is_empty() { What::Branch { project, worktree } } else { What::Topic { project, worktree } };
        }
    }
    let since_ms = match (op.text("since"), &what) {
        (None, _) => None,
        (Some(word), What::Session(id)) => Some(catch_up::moment(word, || ws.visits.last_seen(id, &ws.state.last_shown)).map_err(usage)?),
        (Some(_), _) => return Err(usage("--since is for a film about a session.")),
    };
    let defaults = &ws.state.film_defaults;
    let storyboard_first = shown_first(op.args["storyboard_first"].as_bool(), defaults.storyboard_first, ws.caller_is_person(caller));
    let ask = Ask {
        what,
        project,
        asker: caller.session.clone(),
        request: start::since(topic, since_ms),
        since_ms,
        agent: match op.text("agent").map(agent_of).transpose()? {
            Some(AgentKind::Shell) => return Err(usage("--agent is claude or codex.")),
            agent => agent,
        },
        length: match op.text("length") {
            Some(word) => Length::parse(word).ok_or_else(|| usage(format!("--length is auto, quick, standard, long or walkthrough (not {word}).")))?,
            None => defaults.length,
        },
        tone: match op.text("tone") {
            Some(word) => Narrator::parse(word).ok_or_else(|| usage(format!("--tone is {} (not {word}).", Narrator::ALL.map(Narrator::key).join(", "))))?,
            None => defaults.narrator,
        },
        voice: Reader::asked(op.text("voice")).map_err(usage)?,
        storyboard_first,
        storyboard_waived: defaults.storyboard_first && !storyboard_first,
        open: op.on("open"),
    };
    // Said now, and not after the engine was fetched.
    ask.maker(ws)?;
    Ok(ask)
}

/// Whether the person sees the storyboard first: as it was `asked`, else as their settings say. An
/// agent can ask for it. It cannot switch off what the person `wants` always.
fn shown_first(asked: Option<bool>, wants: bool, person: bool) -> bool {
    asked.unwrap_or(wants) || (wants && !person)
}

/// Start it: `r` hears once the session is there.
pub(crate) fn start(ws: &mut Workspace, ask: Ask, r: Responder, window: &mut Window, cx: &mut Context<Workspace>) {
    let person = ws.caller_is_person(&r.caller);
    let order = match order(ws, &ask) {
        Ok(order) => order,
        Err(reply) => return ws.reply(r, reply),
    };
    // The origins as they are now count too: a session may be closed before its film session starts.
    let sessions = ask.sessions(ws);
    let job = r.job();
    let task = cx.background_spawn({
        let job = job.clone();
        async move { start::prepare(&order, &|number| Pull::ask(&order.checkout, number, &order.env), job.as_deref()) }
    });
    cx.spawn_in(window, async move |this, cx| {
        let ready = task.await;
        let _ = this.update_in(cx, |ws, window, cx| {
            let stopped = job.as_ref().is_some_and(|job| job.cancelled());
            let reply = match ready {
                Ok(_) if stopped => answers::not_started(Unmade::Stopped, job.as_deref()),
                Ok(ready) => begin(ws, ask, ready, sessions, &r.caller, window, cx).unwrap_or_else(|reply| reply),
                Err(why) => answers::not_started(why, job.as_deref()),
            };
            ws.reply(r, told(person, reply));
        });
    })
    .detach();
}

/// What the background needs, from what the window knows.
fn order(ws: &Workspace, ask: &Ask) -> Result<Order, Reply> {
    let project = ws.state.project(&ask.project).ok_or_else(|| failed("That project is gone."))?;
    let matter = match &ask.what {
        What::Session(id) => Matter::Session(talk(ws, ws.state.session(id).ok_or_else(|| failed("That session is gone."))?, ask.since_ms)),
        What::PullRequest { number, .. } => Matter::PullRequest(*number),
        What::Topic { worktree, .. } => Matter::Topic { worktree: worktree.clone(), asked_in: ask.asked_in(ws).map(|session| talk(ws, session, None)) },
        What::Branch { worktree, .. } => Matter::Branch(worktree.clone()),
    };
    Ok(Order { root: paths::root(), env: (*ws.env).clone(), matter, request: ask.request.clone(), checkout: project.root.clone(), project_name: project.name.clone(), strangers: strangers(ws)? })
}

/// What the film session is to read of `session`.
fn talk(ws: &Workspace, session: &Session, since_ms: Option<u64>) -> Talk {
    let config_dir = session.account_id.as_deref().and_then(|id| ws.state.account(id)).map(|account| account.effective_dir());
    let config_dir = config_dir.or_else(|| Some(paths::home().join(if session.agent == AgentKind::Codex { ".codex" } else { ".claude" })));
    Talk { input: Box::new(input(ws, session, since_ms)), session: Box::new(session.clone()), config_dir }
}

/// What the app knows of a session, for its digest.
fn input(ws: &Workspace, session: &Session, since_ms: Option<u64>) -> Input {
    let pull_request = ws.prs.map.get(&session.id).and_then(|status| {
        let pr = status.pr.as_ref()?;
        let state = if pr.is_draft { "a draft".to_string() } else { pr.state.to_lowercase() };
        Some(Link { name: status.repo.as_ref().map_or(format!("#{}", pr.number), |repo| format!("{repo}#{}", pr.number)), title: pr.title.clone(), state, url: pr.url.clone() })
    });
    Input {
        title: ws.session_title(session),
        ticket: ws.state.ticket_of.get(&session.id).and_then(|id| ws.tickets.ticket(id)).map(Link::of_ticket),
        pull_request,
        work: ws.work_ledger().and_then(|ledger| ledger.of_session(&session.id)).cloned(),
        // A film session changes nothing but its own folder.
        others: ws.state.sessions.iter().filter(|other| other.id != session.id && other.worktree == session.worktree && other.film.is_none()).map(|other| ws.session_title(other)).collect(),
        since_ms,
        ..Input::new(session)
    }
}

/// Everything is ready: the session itself. `before` are the origins of the sessions its text comes
/// from, as they were when it was asked for.
fn begin(ws: &mut Workspace, ask: Ask, ready: Ready, before: Vec<(String, SessionOrigin)>, caller: &Caller, window: &mut Window, cx: &mut Context<Workspace>) -> Result<Reply, Reply> {
    if ws.state.project(&ask.project).is_none() {
        return Err(failed("That project is gone."));
    }
    let (agent, account_id) = ask.maker(ws)?;
    let mut sessions = before;
    sessions.extend(ask.sessions(ws));
    // One may have been quarantined, or have come to this worktree, meanwhile.
    let strangers = ready.strangers || strangers(ws)?.sessions.iter().any(|stranger| stranger.worktree == ready.worktree);
    let author = ready.author.as_ref().map(|(author, association)| (author.as_str(), association.as_deref()));
    let (me, confirmed) = ws.control_trusted_logins();
    let quarantined = start::quarantine(&Reads { sessions: sessions.iter().map(|(id, origin)| (id.as_str(), *origin)).collect(), strangers, author }, &me, &confirmed);

    let defaults = &ws.state.film_defaults;
    let wishes = Wishes { length: ask.length, tone: ask.tone, voice: ask.voice, silent: ask.voice.unwrap_or(defaults.voice) == Reader::None, captions_off: defaults.captions_off, music_off: defaults.music_off };
    let folder = Path::new(".show-me-how").join(&ready.folder);
    let title = format!("{}{}", glasscode_core::video::shelf::NAMED, short_title(&ready.title, 46));
    let id = new_id();
    let session = Session {
        id: id.clone(),
        project_id: ask.project.clone(),
        worktree: ready.worktree.clone(),
        branch: ready.branch.clone(),
        title: title.clone(),
        agent,
        account_id: account_id.clone(),
        agent_session_id: Workspace::new_session_id_for(agent),
        transcript_path: None,
        lineage: vec![ws.state.lineage_tag(agent, account_id.as_deref())],
        initial_prompt: Some(start::prompt(ready.subject.kind, &ready.folder, &wishes)),
        team_task: None,
        review: None,
        film: Some(FilmRef {
            folder: ready.folder.clone(),
            subject: ready.subject.clone(),
            request: ask.request.clone(),
            session: match &ask.what {
                What::Session(id) => Some(id.clone()),
                _ => ask.asker.clone(),
            },
            length: ask.length,
            voice: ask.voice,
            storyboard_first: ask.storyboard_first,
            storyboard_waived: ask.storyboard_waived,
        }),
        model: None,
        mode: None,
        created_at: now(),
    };
    ws.state.sessions.push(session.clone());
    // Before its terminal starts: the profile it runs with is settled there.
    if let Some(by) = &quarantined {
        ws.control_mark_quarantined(&id, by);
    }
    ws.control_mark_driven(caller, std::slice::from_ref(&id));
    activity::record_session();
    if ask.open {
        ws.center = crate::center::Center::Session;
        ws.open_session(&id, window, cx);
    } else {
        ws.ensure_terminal(&id, window, cx);
        if !ws.caller_is_person(caller) {
            ws.show_toast(format!("{} started “{title}”.", caller.describe()), cx);
        }
    }
    ws.save();
    ws.refresh_worktrees(cx);
    cx.notify();

    let mut text = format!("Started “{title}” ({}): {} makes the film in {}.", short(&id), agent.name(), home_relative(&ready.worktree));
    if quarantined.is_some() {
        text.push_str(" It is quarantined: it reads a stranger's text.");
    }
    text.push_str(&format!("\nIts storyboard: {}", folder.join("storyboard.json").display()));
    if !ask.open {
        text.push_str(&format!("\n`glasscode session open {}` shows it. When its film is ready, `glasscode video list` has it.", short(&id)));
    }
    if ask.storyboard_first {
        text.push_str("\nThe person sees its storyboard before the film is recorded.");
    }
    if let Some(note) = &ready.note {
        text.push_str(&format!("\n{note}"));
    }
    let mut data = ws.session_json(&session);
    data["film"] = json!({ "name": ready.folder, "brief": ready.worktree.join(&folder).join("brief.md"), "storyboard": ready.worktree.join(&folder).join("storyboard.json") });
    data["quarantined"] = json!(quarantined.is_some());
    Ok(Reply::ok(text, data))
}

// ----- when it is done with ----------------------------------------------------------------------

/// The folders of film sessions that ended while a film was being made from them: they go when that
/// is over. True: their worktree goes too.
#[derive(Default)]
pub(crate) struct Gone(Vec<(Left, bool)>);

impl Gone {
    /// Those that nothing is made from any more.
    fn free(&mut self, busy: impl Fn(&Left) -> bool) -> Vec<(Left, bool)> {
        let (busy, free) = std::mem::take(&mut self.0).into_iter().partition(|(left, _)| busy(left));
        self.0 = busy;
        free
    }
}

impl Workspace {
    /// The film sessions there are, but those a film is being made from: what a film that is deleted
    /// leaves (`start::delete`).
    pub(crate) fn film_folders(&self) -> Vec<Left> {
        self.state.sessions.iter().filter_map(Left::of).filter(|left| !self.video.is_from(&left.session, &left.folder)).collect()
    }

    /// `closed` is no session any more, by the person or an agent. One that moved to the server is
    /// not closed: its folder stays as it is.
    pub(crate) fn film_session_closed(&mut self, closed: &Session, cx: &mut Context<Self>) {
        let Some(left) = Left::of(closed) else { return };
        let goes = self.removing.contains(&closed.worktree);
        self.video.leave(&left, goes);
        self.video.gone.0.push((left, goes));
        self.clean_films(cx);
    }

    /// Clean what film sessions left, as soon as no film is being made from it.
    pub(crate) fn clean_films(&mut self, cx: &mut Context<Self>) {
        let mut gone = std::mem::take(&mut self.video.gone);
        let free = gone.free(|left| self.video.is_from(&left.session, &left.folder));
        self.video.gone = gone;
        if free.is_empty() {
            return;
        }
        let env = self.env.clone();
        cx.background_spawn(async move {
            let root: PathBuf = paths::root();
            for (left, goes) in free {
                // A program that looks at a folder keeps git from removing it.
                if goes { left.forget(&root) } else { start::closed(&root, &env, &left) }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent that starts before its session is marked runs with the person's profile, whatever it
    /// then reads. An origin is never lowered, so quarantine comes before "an agent started it".
    #[test]
    fn a_film_session_is_quarantined_before_its_agent_starts() {
        let source = include_str!("video_make.rs");
        let begin = source.split("\nfn begin(").nth(1).unwrap().split("\n}\n").next().unwrap();
        let at = |call: &str| begin.find(call).unwrap_or_else(|| panic!("begin calls {call}"));
        let marks = [at("start::quarantine("), at("sessions.push("), at("control_mark_quarantined("), at("control_mark_driven(")];
        assert!(marks.is_sorted(), "{marks:?}");
        for start in ["open_session(", "ensure_terminal("] {
            assert!(marks[3] < at(start), "{start} comes after the marks");
        }
    }

    #[test]
    fn an_agent_cannot_switch_off_that_the_person_sees_the_storyboard_first() {
        for (asked, wants, person, shown) in [(None, false, true, false), (None, true, true, true), (None, true, false, true), (Some(true), false, false, true), (Some(false), true, true, false), (Some(false), true, false, true), (Some(false), false, false, false)] {
            assert_eq!(shown_first(asked, wants, person), shown, "{asked:?}, {wants}, {person}");
        }
    }

    #[test]
    fn a_folder_goes_once_no_film_is_made_from_it() {
        let left = |session: &str| Left { session: session.into(), worktree: "/wt".into(), folder: Path::new("/wt/.show-me-how").join(session) };
        let mut gone = Gone(vec![(left("a"), false), (left("b"), true)]);
        assert_eq!(gone.free(|left| left.session == "a"), [(left("b"), true)]);
        assert!(gone.free(|_| true).is_empty());
        assert_eq!(gone.free(|_| false), [(left("a"), false)]);
        assert!(gone.0.is_empty());
    }
}
