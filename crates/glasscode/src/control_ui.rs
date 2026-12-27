//! The `glasscode` command's way into the app: a Unix socket or a named pipe only this user can
//! open (and, for sandboxed agents, request files in their worktree), who is calling, what they
//! may do (Settings › Permissions), the requests that wait for the person's Allow or Deny, and the
//! log of what agents did. The registry parses each command (`glasscode_core::ops`), and
//! `ops_run.rs` has the handlers, keyed by op name.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use gpui::{AppContext as _, Context, Window};
use glasscode_core::ops::job::Called;
use glasscode_core::caller::{self, Channel, Signed};
use glasscode_core::conversation;
use glasscode_core::control::{self, Kind, LogEntry, Reply, Request, code};
use glasscode_core::gate::{self, Decision};
use glasscode_core::model::AgentKind;
use glasscode_core::ops::{self, Op};
use glasscode_core::sys;
use glasscode_core::words::{self, InjectKind, Origin};

use crate::workspace::Workspace;

/// Where an answer goes.
pub enum Sink {
    Socket(mpsc::Sender<Reply>),
    /// A sandboxed command's answer file (lines, like the socket).
    File(PathBuf),
    /// A session on the server asked (through the server): answers go back with the next sync.
    Remote(u64, Arc<Mutex<Vec<glasscode_core::remote::RemoteCallReply>>>),
}

impl Sink {
    fn send(&self, reply: &Reply) {
        match self {
            Sink::Socket(tx) => {
                let _ = tx.send(reply.clone());
            }
            // Never through a link a session planted there (`control::append_answer`).
            Sink::File(path) => {
                let Ok(line) = serde_json::to_string(reply) else { return };
                if let Err(err) = control::append_answer(path, &line) {
                    log::warn!("a request's answer was not written: {err}");
                }
            }
            Sink::Remote(id, out) => {
                if let Ok(mut out) = out.lock() {
                    out.push(glasscode_core::remote::RemoteCallReply { id: *id, reply: reply.clone() });
                }
            }
        }
    }
}

/// How a request reached the app, for deciding who is asking.
#[derive(Clone, Debug)]
pub enum Source {
    /// A socket connection: the process on the other end when the system says which, and that
    /// process with the programs above it (`sys::lineage`), None when they could not be read.
    Socket { pid: Option<u32>, lineage: Option<Vec<u32>> },
    /// A request file dropped in this worktree (anyone may drop one, so never the person; and
    /// whatever it says, the request of a session in that worktree, when there is one).
    File(PathBuf),
}

/// Who asks, as the app shows and the gate decides: who it is by the channel it came in on (the
/// person, an agent, anything else: [`Caller::is_person`], [`Caller::is_agent`]), with what the app
/// knows of its session. (v1's `Trust` went with M56 row 7: the channel decides.)
#[derive(Clone, Debug)]
pub struct Caller {
    /// "Claude", "Codex", "You", "A program outside Glasscode".
    pub who: String,
    /// Who it is by the channel it came in on (`glasscode_core::caller`): what the gate reads.
    pub channel: caller::Caller,
    pub session: Option<String>,
    pub session_title: Option<String>,
    pub agent: Option<AgentKind>,
    pub cwd: Option<PathBuf>,
    /// The project a command's session belongs to (a server session sends it; the Mac has no
    /// such session to look up).
    pub project: Option<String>,
    /// v2: what what it does descends from (a playbook's firing: its depth and its causes), so a
    /// session it sends to is stamped with them (events-13).
    pub drive: Option<(u8, Vec<String>)>,
}

impl Caller {
    /// The person, in the app itself (a button, a tick of the app's own).
    pub fn you() -> Caller {
        Caller { who: "You".into(), channel: caller::Caller::Ui, session: None, session_title: None, agent: None, cwd: None, project: None, drive: None }
    }

    /// The person: the app itself, or a `glasscode` command they typed in a Glasscode shell tab.
    pub fn is_person(&self) -> bool {
        self.channel.is_person()
    }

    /// An agent (or a program) in a session Glasscode started, or the manager's own agent: what
    /// Settings › Automation and the trust levels are for.
    pub fn is_agent(&self) -> bool {
        matches!(self.channel, caller::Caller::Session { .. } | caller::Caller::Manager { .. })
    }

    /// How the journal's op events name it (ops-21): "you", "manager", "session" or "outside".
    pub fn journal_word(&self) -> &'static str {
        match &self.channel {
            _ if self.is_person() => "you",
            caller::Caller::Manager { .. } => "manager",
            caller::Caller::Session { .. } => "session",
            _ => "outside",
        }
    }

    /// "Claude in “API connectors”".
    pub fn describe(&self) -> String {
        match &self.session_title {
            Some(title) if self.is_agent() => format!("{} in “{title}”", self.who),
            _ => self.who.clone(),
        }
    }

    pub fn origin(&self) -> glasscode_core::board::Origin {
        glasscode_core::board::Origin { who: self.who.clone(), session: self.session.clone(), session_title: self.session_title.clone() }
    }

    /// The manager's own agent: it runs under the app like a session's agent, but in no session
    /// (every other agent caller has one).
    pub fn is_manager(&self) -> bool {
        matches!(self.channel, caller::Caller::Manager { .. })
    }
}

/// What a command does once it may.
pub type Run = Box<dyn FnOnce(&mut Workspace, Responder, &mut Window, &mut Context<Workspace>)>;

pub struct Plan {
    pub kind: Kind,
    /// For an approval and the log: "remove the worktree feat-api-connector".
    pub what: String,
    pub run: Run,
    /// What the plan checks with git, gh or a file before anyone is asked (a branch that exists
    /// already, a project not on GitHub): run on the background executor, never the main thread
    /// (ops-9), and still before the rules or the gate ask the person (`Workspace::after_check`).
    pub check: Option<Check>,
}

/// A plan's check (`Plan::check`): nothing, or the reply that refuses it.
pub type Check = Box<dyn FnOnce() -> Result<(), Reply> + Send>;

/// Answers one request (and logs it).
pub struct Responder {
    sinks: Vec<Sink>,
    pub caller: Caller,
    command: String,
    what: String,
    kind: Kind,
    approval: Option<u64>,
    /// The op it answers, and what it touches (`ops::targets`): its reply says which op it was,
    /// and M14 journals both.
    op: Option<Op>,
    targets: Option<ops::Targets>,
    /// How it came to run: allowed by a rule, or waited and was approved or denied.
    decided: ops::Decided,
    /// For the app's own buttons: what to do with the answer (nothing goes to the agents' log; an
    /// op's reply still leaves its journal record).
    on_done: Option<Box<dyn FnOnce(&mut Workspace, &Reply)>>,
    /// The pending action it runs, once approved (v2): its reply marks it ran.
    pending: Option<String>,
    /// It takes back the op kept as this number (`ops.undo`): its reply has no undo of its own.
    undoes: Option<u64>,
    /// The caller's op id for it (ops-10), by whose it is: its answer is kept under it.
    op_id: Option<(String, String)>,
    /// What runs under a number (`ControlUi::runs`): how far it got, and its stop.
    job: Option<std::sync::Arc<ops::job::Job>>,
    /// Its caller does not wait for the op (`Request.detach`): it hears "started" once it runs.
    detach: bool,
}

impl Responder {
    /// The job of an op that runs under a number (its caller did not wait for it, or the person
    /// allowed it on a card): a cancellable handler looks at it between its steps, and says how far
    /// it got (`ops::job`).
    pub(crate) fn job(&self) -> Option<std::sync::Arc<ops::job::Job>> {
        self.job.clone()
    }

    pub(crate) fn set_job(&mut self, job: Option<std::sync::Arc<ops::job::Job>>) {
        self.job = job;
    }

    /// The app runs an op for `caller` (`Workspace::run_op`): `done` hears the answer, and the
    /// reply leaves the journal's record of it, as the command's does.
    pub fn for_op(caller: Caller, op: Op, targets: Option<ops::Targets>, plan: &Plan, done: impl FnOnce(&mut Workspace, &Reply) + 'static) -> Responder {
        Responder {
            sinks: Vec::new(),
            caller,
            command: String::new(),
            what: plan.what.clone(),
            kind: plan.kind,
            approval: None,
            op: Some(op),
            targets,
            decided: ops::Decided::Allowed,
            on_done: Some(Box::new(done)),
            pending: None,
            undoes: None,
            op_id: None,
            job: None,
            detach: false,
        }
    }

    /// The app itself (a button) runs a command: `done` hears the answer.
    pub fn local(done: impl FnOnce(&mut Workspace, &Reply) + 'static) -> Responder {
        Responder {
            sinks: Vec::new(),
            caller: Caller::you(),
            command: String::new(),
            what: String::new(),
            kind: Kind::Read,
            approval: None,
            op: None,
            targets: None,
            decided: ops::Decided::Allowed,
            on_done: Some(Box::new(done)),
            pending: None,
            undoes: None,
            op_id: None,
            job: None,
            detach: false,
        }
    }
}

/// An op that runs under a number (`ControlUi::runs`): what it does, whose it is, and its job.
pub(crate) struct Running {
    pub what: String,
    pub op: &'static str,
    /// Whose it is (`Caller::follower`): only it, or the person, waits for it or stops it.
    pub origin: String,
    pub job: std::sync::Arc<ops::job::Job>,
}

pub struct Approval {
    pub id: u64,
    pub caller: Caller,
    pub kind: Kind,
    pub what: String,
    /// The rule that asks (the v2 gate's words), when there is one.
    pub why: Option<String>,
    pub command: String,
    pub created: u64,
    responder: Option<Responder>,
    /// The pending action it is (M21.2), kept in `authority/pending.json`.
    /// Approving it runs exactly its stored op, after the gate and its targets are checked again;
    /// it holds no closure.
    pub pending: Option<gate::PendingAction>,
    /// Allow may be pressed outside the card (a popup, a phone): the op is local and reversible.
    /// Anything that leaves the Mac or removes something shows "Review" instead.
    pub allow_here: bool,
    /// "Always allow this in <project>" is offered for this project.
    pub always_in: Option<gate::ProjectKey>,
}

impl Approval {
    /// "Claude in “API connectors” wants to remove the worktree feat-api-connector".
    pub fn summary(&self) -> String {
        format!("{} to {}", glasscode_core::caller::who_does(&self.caller.describe(), "want"), self.what)
    }
}

/// The gate's decision for an op of the manager's wake (M51), and whether it is a card: a
/// proposal always is; an op under the playbook that fired the wake is decided as usual (a card it
/// makes names the playbook); any other op of a wake past a read is a card.
fn for_a_wake(decision: Decision, act: Option<&WakeAct>, a_wake: bool, read: bool) -> (Decision, bool) {
    let card = match act {
        Some(WakeAct::Propose(reason)) => Some(reason.clone()),
        Some(WakeAct::Under(playbook)) => {
            return match decision {
                Decision::Ask { why } => (Decision::Ask { why: format!("{why} (the playbook {playbook} acts)") }, false),
                other => (other, false),
            };
        }
        None if a_wake && !read => Some("a wake of the manager proposes it; you decide".to_string()),
        None => None,
    };
    match (card, decision) {
        (Some(reason), Decision::Allow) => (Decision::Ask { why: reason }, true),
        (Some(reason), Decision::Ask { why }) => (Decision::Ask { why: format!("{reason} ({why})") }, true),
        (Some(_), never) => (never, true),
        (None, decision) => (decision, false),
    }
}

/// How a wake's op comes to the gate (M51): as a proposal (its reason), always a card; or under
/// the playbook that fired the wake, which the person approved to act, through the gate as usual.
/// Any other op a wake asks for that is more than a read is a card too.
pub(crate) enum WakeAct {
    Propose(String),
    Under(String),
}

/// How a gated call is made (`control_gated_as`): for a caller that does not wait for it
/// (`detach`), as an op of a wake's answer (`act`, M51), with the caller's own op id (ops-10), as
/// the taking back of an earlier op (`undoes`, `ops.undo`), or under a job of the caller's own
/// (`job`): a part of the window that shows how far the op is, and stops it.
#[derive(Default)]
pub(crate) struct Gated {
    pub detach: bool,
    pub act: Option<WakeAct>,
    pub op_id: Option<String>,
    pub undoes: Option<u64>,
    pub job: Option<std::sync::Arc<ops::job::Job>>,
}

/// An op that can be taken back (ops-18): its inverse call, whose it was, and a version of what
/// it touched as it left it, so that `ops.undo` refuses when that changed since.
#[derive(Clone, Debug)]
pub(crate) struct Undoable {
    pub n: u64,
    pub op: &'static str,
    pub origin: String,
    pub inverse: serde_json::Value,
    pub version: crate::ops_v2::Version,
    pub undone: bool,
}

/// How many ops that can be taken back the app keeps (the newest).
const UNDOABLE_KEPT: usize = 200;

/// Signs a brain's lane and wake as [`ControlUi::signature`] does, off the main thread.
#[derive(Clone)]
pub struct Signer([u8; 32]);

impl Signer {
    pub fn sign(&self, text: &str) -> String {
        control::sign(&self.0, text)
    }
}

pub struct ControlUi {
    secret: [u8; 32],
    /// This run of the app: an iPhone's answer names it, so a number from an earlier run is
    /// never taken for a new request with the same number.
    pub launch: String,
    pub approvals: Vec<Approval>,
    next_approval: u64,
    /// Answers to requests that waited (for `glasscode wait`), with whose request it was
    /// (`Caller::follower`): only it, or the person, reads one. The job of an op that ran knows
    /// whether it did (`Job::taken`).
    results: HashMap<u64, (String, Reply, Option<Arc<ops::job::Job>>)>,
    /// Ops a caller started without waiting for them (`Request.detach`, M33.2), and those the
    /// person allowed on a card: their id (a card's own, or one from the same count) and what they
    /// do, until their result is in `results`.
    running: HashMap<u64, Running>,
    /// The hash of the `POLICY.md` headers last written to memory (M21.1 step 6).
    policy_headers: Option<String>,
    /// The ops that can be taken back (ops-18), newest last, and the next number.
    pub(crate) undoable: std::collections::VecDeque<Undoable>,
    next_undo: u64,
    /// The calls with an op id (ops-10), by whose they are and the id: each with a hash of its op
    /// and arguments, and what became of it.
    op_ids: ops::job::Calls,
    /// What agents did, newest first: the journal's last op lines, and this run's.
    pub log: Vec<LogEntry>,
    /// The socket is open.
    pub listening: bool,
    pub error: Option<String>,
    tx: Option<async_channel::Sender<(Request, Source, Sink)>>,
    excluded: HashSet<PathBuf>,
    /// Answers for commands from server sessions, sent with the next sync.
    pub remote_out: Arc<Mutex<Vec<glasscode_core::remote::RemoteCallReply>>>,
    /// What the replies of the last ops were, newest first: the journal's records of them, which
    /// M14 writes (ops-21). In memory only until then.
    pub actions: Vec<ops::Action>,
    /// The key each of the app's projects is bound to on this machine (M11's
    /// `authority/projects.json`), for the registry's `World`: read with the engine switch, and
    /// at the start.
    pub project_keys: std::collections::BTreeMap<String, glasscode_core::paths::ProjectKey>,
    /// The keys round ([`Workspace::control_keys_tick`]): when it last ran, and whether it runs.
    pub keys_at: Option<std::time::Instant>,
    pub keys_running: bool,
    /// The first prompt of a session that is about to start, when the person typed it in a
    /// composer (the Today box): its origin and what of it was not typed. The launch records it.
    pub first_words: HashMap<String, (Origin, Vec<std::ops::Range<usize>>)>,
    /// The approved authority (`glasscode_core::gate`), read off the main thread at the start and
    /// again every half minute: what the gate decides by.
    pub authority: gate::Authority,
    /// The live policy file the import screen last showed (its hash), so it opens once per change.
    pub policy_shown: Option<String>,
    /// The brains whose first tool list the app checked (`control_brain_checked`): their MCP
    /// servers' calls are served (M34; brain-m5). Dropped at quit.
    pub brains_checked: HashSet<(glasscode_core::caller::Lane, Option<String>)>,
    /// "Allow for the rest of the session" (v2): this op on these targets, on the monotonic clock,
    /// dropped on a restart and when the Mac wakes (M21.2).
    pub short: gate::SessionGrants,
    /// Where the monotonic clock of `short` starts.
    pub started: std::time::Instant,
    /// The latest wall time the pending store has seen: an expiry never moves back with the clock.
    pub pending_high: u64,
    /// This machine's id (v2): a pending action asked on another one is answered here, never run.
    pub machine: Option<glasscode_core::paths::MachineId>,
    /// The cards whose full payload is open.
    pub expanded: HashSet<u64>,
    /// Session profiles (M22): the v2 engine with the "profiles" switch on.
    pub profiles: bool,
    /// The engine switch and the approved authority (who started which session) are read: at the
    /// start that happens in the background, and an agent's start waits for it, so a session
    /// restored at the start never runs without its profile (the live checks found one that did).
    pub engine_read: bool,
    /// The agent sessions whose start waited for that read, started once it is done.
    pub held_starts: Vec<String>,
    /// The v2 features of the engine switch as saved (`authority/engine.json`'s `switches`): what
    /// Settings › Manager shows; a change takes effect from the next start.
    pub engine_features: std::collections::BTreeMap<String, bool>,
    /// The profile each session's agent runs under now (M22): a session the manager sends text to
    /// gets the automation profile at its next start, not while it runs.
    pub profile_running: HashMap<String, gate::SessionOrigin>,
}

impl ControlUi {
    pub fn new() -> Self {
        let mut secret = [0u8; 32];
        glasscode_core::sys::random_bytes(&mut secret);
        ControlUi {
            secret,
            launch: glasscode_core::model::new_id(),
            approvals: Vec::new(),
            next_approval: 1,
            running: HashMap::new(),
            op_ids: ops::job::Calls::default(),
            undoable: std::collections::VecDeque::new(),
            policy_headers: None,
            next_undo: 1,
            results: HashMap::new(),
            // Today › Activity's lines: the journal's last op events, once it has started
            // (`journal_start`), and each op's line from then on.
            log: Vec::new(),
            listening: false,
            error: None,
            tx: None,
            excluded: HashSet::new(),
            remote_out: Default::default(),
            actions: Vec::new(),
            project_keys: Default::default(),
            keys_at: None,
            keys_running: false,
            first_words: HashMap::new(),
            authority: gate::Authority { policy: Default::default(), live_differs: true, pause: gate::Pause::everything(), ..Default::default() },
            policy_shown: None,
            brains_checked: HashSet::new(),
            short: gate::SessionGrants::default(),
            started: std::time::Instant::now(),
            pending_high: 0,
            machine: None,
            expanded: HashSet::new(),
            profiles: false,
            engine_read: false,
            held_starts: Vec::new(),
            engine_features: Default::default(),
            profile_running: HashMap::new(),
        }
    }

    /// The signature a session gets (`GLASSCODE_SESSION_SIG`).
    pub fn signature(&self, session_id: &str) -> String {
        control::sign(&self.secret, session_id)
    }

    /// The app's signing, for a thread that starts brains (the wake lane's worker, M51).
    pub fn signer(&self) -> Signer {
        Signer(self.secret)
    }

    pub fn pending_for(&self, session_id: &str) -> Vec<&Approval> {
        self.approvals.iter().filter(|a| a.caller.session.as_deref() == Some(session_id)).collect()
    }
}

/// Settle a pending action in the store, through the ordered writer.
fn settle_later(id: String, state: gate::PendingState, outcome: Option<String>) {
    pending_write(move || match gate::settle_pending(&id, state, outcome) {
        Ok(Ok(_)) => {}
        Ok(Err(said)) => log::info!("pending {id}: {said}"),
        Err(err) => log::warn!("pending {id}: {err}"),
    });
}

/// An approved pending action that no longer holds: marked so, the person told why, its caller
/// answered. Nothing ran.
fn fail_pending(ws: &mut Workspace, mut responder: Responder, id: String, said: String, cx: &mut Context<Workspace>) {
    settle_later(id, if said.contains("waited too long") { gate::PendingState::Expired } else { gate::PendingState::Denied }, Some(said.clone()));
    responder.decided = ops::Decided::Denied;
    ws.show_toast(said.clone(), cx);
    ws.reply(responder, Reply::fail(code::FAILED, said));
}

/// Writes to the pending store, in the order they were asked for, on one thread of their own: an
/// approval is never settled before it is added, and the main thread never waits on the disk.
fn pending_write(write: impl FnOnce() + Send + 'static) {
    type Write = Box<dyn FnOnce() + Send>;
    static WRITER: std::sync::OnceLock<Mutex<mpsc::Sender<Write>>> = std::sync::OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Write>();
        let _ = std::thread::Builder::new().name("glasscode-pending".into()).spawn(move || {
            for write in rx {
                write();
            }
        });
        Mutex::new(tx)
    });
    let sent = writer.lock().map(|tx| tx.send(Box::new(write)).is_ok()).unwrap_or(false);
    if !sent {
        log::warn!("pending: the writer has stopped; a change was not kept");
    }
}

/// The pending store, as a start reads it: an action approved before a quit is uncertain now, and
/// those past their expiry are expired. It reads and writes the disk: never on the main thread.
fn load_pending() -> Result<gate::Pending, String> {
    let now = glasscode_core::clock::now_ms();
    glasscode_core::store::update::<gate::Pending, gate::Pending>(|pending| {
        pending.after_restart(now);
        pending.expire(now);
        pending.prune(now);
        pending.clone()
    })
    .map_err(|err| err.to_string())
}

/// Whether an approval may be allowed outside its card (a popup, a phone, "for the rest of the
/// session"): a local, reversible op. What leaves the Mac or removes something is reviewed on the
/// card, with its full payload.
pub fn allow_here(op: &Op, targets: &ops::Targets) -> bool {
    !targets.leaves_machine && !matches!(op.spec.effect, ops::EffectClass::Outward | ops::EffectClass::Destructive) && !op.spec.human_only
}

/// This machine's bindings of project ids to keys (`identity::Projects::bound`); none when they
/// cannot be read (the registry then names a project by its folder alone). It reads the disk:
/// never on the main thread.
pub fn project_keys() -> std::collections::BTreeMap<String, glasscode_core::paths::ProjectKey> {
    use glasscode_core::store::Store as _;
    let read = || -> Result<_, glasscode_core::store::StoreError> { Ok(glasscode_core::identity::Projects::load()?.bound(&glasscode_core::paths::MachineId::this()?)) };
    read().unwrap_or_else(|err| {
        log::warn!("project keys: {err}");
        Default::default()
    })
}

/// How often the keys round looks for projects without a key.
const KEYS_EVERY: Duration = Duration::from_secs(30);

/// The keys of `projects` (id and main folder) on this machine: the ones bound, and a key bound
/// now for each one that has none and whose folder is there (`memstore::bind_project`: the
/// project it is by its repository, else a new one). A folder that may be a fork of another
/// project is left for the person to say (`KeyMatch::AskFork`). Reads and writes the disk: never
/// on the main thread.
pub fn bind_keys(projects: &[(String, std::path::PathBuf)]) -> std::collections::BTreeMap<String, glasscode_core::paths::ProjectKey> {
    let mut keys = project_keys();
    for (id, root) in projects {
        if keys.contains_key(id) {
            continue;
        }
        match glasscode_core::memstore::bind_project(id, root) {
            Ok(glasscode_core::identity::KeyMatch::Known(key) | glasscode_core::identity::KeyMatch::New(key)) => {
                keys.insert(id.clone(), key);
            }
            Ok(glasscode_core::identity::KeyMatch::AskFork { candidate, .. }) => log::info!("project keys: {} may be a fork of {candidate}; it gets a key once you say which", root.display()),
            Err(err) => log::info!("project keys: {err:#}"),
        }
    }
    keys
}

impl Workspace {
    /// v2 (M11): every project of this home has its key, so the journal names it, the work
    /// ledger and memory find it, and a session's events are its project's. Every half minute
    /// while a project has none, the round binds it off the main thread (a project added, a
    /// folder that came back), and takes in the keys bound elsewhere (moving in, a memory
    /// command).
    pub fn control_keys_tick(&mut self, cx: &mut Context<Self>) {
        if self.control.keys_running || self.control.keys_at.is_some_and(|at| at.elapsed() < KEYS_EVERY) {
            return;
        }
        self.control.keys_at = Some(std::time::Instant::now());
        let projects: Vec<(String, std::path::PathBuf)> = self.state.projects.iter().map(|p| (p.id.clone(), p.root.clone())).collect();
        if projects.iter().all(|(id, _)| self.control.project_keys.contains_key(id)) {
            return;
        }
        self.control.keys_running = true;
        let task = cx.background_spawn(async move { bind_keys(&projects) });
        cx.spawn(async move |this, cx| {
            let keys = task.await;
            let _ = this.update(cx, |ws, cx| {
                ws.control.keys_running = false;
                if keys != ws.control.project_keys {
                    ws.control.project_keys = keys;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Whether a request file is tracked by git (committed into the repository).
fn tracked(worktree: &std::path::Path, path: &std::path::Path) -> bool {
    glasscode_core::git::is_tracked(worktree, path)
}

/// One worktree's request files (`Workspace::control_scan`): each plain request nobody committed
/// goes to the app; anything else in the folder that is not a plain file is cleared away, and an
/// answer nobody collected goes after a day. False when the worktree has no such folder of its
/// own: a link in place of the folder (or of `.glasscode`) is never followed
/// (`control::own_drop_dir`), as the app clears and writes there outside any sandbox.
fn scan_drop_dir(worktree: &std::path::Path, tx: &async_channel::Sender<(Request, Source, Sink)>) -> bool {
    let Some(dir) = control::own_drop_dir(worktree) else { return false };
    let Ok(entries) = std::fs::read_dir(&dir) else { return false };
    for entry in entries.flatten() {
        let path = entry.path();
        // A real request we would answer is a plain file nobody committed. A symlink or
        // a tracked file is someone trying to make us read or write somewhere else.
        let plain = entry.file_type().is_ok_and(|t| t.is_file());
        match path.extension().and_then(|e| e.to_str()) {
            Some("req") if plain && !tracked(worktree, &path) => {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let _ = std::fs::remove_file(&path);
                let out = path.with_extension("out");
                // Make the answer file ourselves (never follow a symlink or append to a
                // file that is already there).
                let _ = std::fs::remove_file(&out);
                match serde_json::from_str::<Request>(text.trim()) {
                    Ok(request) => {
                        let _ = tx.try_send((request, Source::File(worktree.to_path_buf()), Sink::File(out)));
                    }
                    Err(e) => Sink::File(out).send(&Reply::fail(code::USAGE, format!("Glasscode could not read the request: {e}"))),
                }
            }
            Some("req") if plain => {
                // A committed or linked request: refuse it, do not run it.
                let _ = std::fs::remove_file(&path);
            }
            // Answers nobody collected.
            Some("out" | "tmp") if plain => {
                if entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() > Duration::from_secs(86_400)) {
                    let _ = std::fs::remove_file(&path);
                }
            }
            _ => {
                // Not a plain file we wrote: get it out of the way.
                if !plain {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    true
}

/// One connection: a request line in, answer lines out.
fn serve(stream: sys::control::Stream, tx: async_channel::Sender<(Request, Source, Sink)>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let peer = stream.peer_pid();
    let Ok(read) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut out = stream;
    let request: Request = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(e) => {
            let reply = Reply::fail(code::USAGE, format!("Glasscode could not read the request: {e}"));
            let _ = writeln!(out, "{}", serde_json::to_string(&reply).unwrap_or_default());
            return;
        }
    };
    // Which programs the peer runs under: a session's, when one of them is its program
    // (`Workspace::control_caller`). Read here, off the main thread; a brain's server is known by
    // its token instead.
    let lineage = if request.brain.is_some() { None } else { peer.and_then(glasscode_core::sys::lineage) };
    let (reply_tx, reply_rx) = mpsc::channel::<Reply>();
    if tx.send_blocking((request, Source::Socket { pid: peer, lineage }, Sink::Socket(reply_tx))).is_err() {
        return;
    }
    while let Ok(reply) = reply_rx.recv() {
        let done = matches!(reply, Reply::Done { .. });
        // The command may have stopped waiting; the answer is kept for `glasscode wait`.
        let _ = writeln!(out, "{}", serde_json::to_string(&reply).unwrap_or_default());
        if done {
            break;
        }
    }
}

/// A command line again, for the log ("glasscode board add 'Reply to Sam'").
/// Who a request is, from the channel's caller (`found`) and what the app knows: the session it is
/// signed for (its agent and title, none when that session went meanwhile), the manager's name and
/// brain, and whether the command says it was typed at a terminal (which only names it).
fn caller_of(found: caller::Caller, source: Source, session: Option<(AgentKind, String)>, manager: (&str, AgentKind), interactive: bool, cwd: Option<PathBuf>) -> Caller {
    let outside = |who: &str, channel: caller::Caller| Caller { who: who.into(), channel, session: None, session_title: None, agent: None, cwd: cwd.clone(), project: None, drive: None };
    match &found {
        caller::Caller::Session { id, .. } | caller::Caller::ShellTab { session: id, .. } => {
            // Signed for a session this app has; one that went meanwhile is nobody: a program
            // outside Glasscode, on no channel of the person's (never the person its shell tab
            // was).
            let Some((agent, title)) = session else {
                let pid = match source {
                    Source::Socket { pid, .. } => pid,
                    Source::File(_) => None,
                };
                return outside("A program outside Glasscode", caller::Caller::Terminal { pid });
            };
            let who = match agent {
                _ if found.is_person() => "You".to_string(),
                AgentKind::Shell => "A program in a shell session".to_string(),
                agent => agent.name().to_string(),
            };
            Caller { who, channel: found.clone(), session: Some(id.clone()), session_title: Some(title), agent: Some(agent), cwd, project: None, drive: None }
        }
        // The manager's own agent (its MCP server's token, `mcp::brain_caller`): it is the
        // manager, in no session, and follows Settings › Automation like any agent (never the
        // person).
        caller::Caller::Manager { .. } => Caller { who: manager.0.to_string(), channel: found.clone(), session: None, session_title: None, agent: Some(manager.1), cwd, project: None, drive: None },
        // A request file is droppable by anyone (including one committed to a repo), and a
        // terminal is anyone who says so: at most "outside".
        _ => outside(if interactive { "A terminal outside Glasscode" } else { "A program outside Glasscode" }, found.clone()),
    }
}

/// The heading of a card that waits for the person: who asks ("A program outside Glasscode asks
/// you"), or, for what the person asked themselves (a `glasscode` line in a shell tab), a check of
/// their own request, never "You asks you".
pub(crate) fn card_title(caller: &Caller) -> String {
    if caller.is_person() { "Confirm your request".to_string() } else { format!("{} asks you", caller.who) }
}

fn shell_line(args: &[String]) -> String {
    let words: Vec<String> = args
        .iter()
        .map(|a| if a.is_empty() || a.contains(|c: char| c.is_whitespace() || "'\"$`\\".contains(c)) { format!("'{}'", a.replace('\'', "'\\''")) } else { a.clone() })
        .collect();
    format!("glasscode {}", words.join(" "))
}

impl Workspace {
    /// The engine switch is read (or, with no socket, will not be: a second copy of Glasscode, a
    /// socket that cannot be made, and its agents start as before): the held agents start, and
    /// the one on screen takes the keys as it would have at the start (unless the person is in
    /// something else by now).
    fn control_engine_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.control.engine_read = true;
        let held = std::mem::take(&mut self.control.held_starts);
        for id in &held {
            self.ensure_terminal(id, window, cx);
        }
        if self.state.active_session.as_ref().is_some_and(|active| held.contains(active)) {
            self.focus_active_if_watching(window, cx);
        }
    }

    /// Open the socket (a named pipe on Windows), write the `glasscode` command and what tells
    /// agents about it.
    pub fn control_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = control::socket_path();
        // Another Glasscode already answers there (a second copy): leave it be.
        if sys::control::connect(&path).is_ok() {
            self.control.error = Some("Another Glasscode is running; the glasscode command talks to that one.".into());
            self.control_engine_read(window, cx);
            return;
        }
        if let Err(e) = control::prepare_socket_dir(&path) {
            self.control.error = Some(format!("The glasscode command cannot reach this app ({e})."));
            log::warn!("control socket folder {}: {e}", path.display());
            self.control_engine_read(window, cx);
            return;
        }
        let listener = match sys::control::listen(&path) {
            Ok(l) => l,
            Err(e) => {
                self.control.error = Some(format!("The glasscode command cannot reach this app ({e})."));
                log::warn!("control socket {}: {e}", path.display());
                self.control_engine_read(window, cx);
                return;
            }
        };
        let (tx, rx) = async_channel::unbounded::<(Request, Source, Sink)>();
        self.control.tx = Some(tx.clone());
        self.control.listening = true;
        // The engine switch is a file: read on a background thread, before the first request is
        // answered (they wait in the channel meanwhile), with the projects' keys (the same
        // folder), the approved authority and this machine's id: what the gate decides by.
        // Every project gets its key at the start (M11), before the first event names it.
        let projects: Vec<(String, std::path::PathBuf)> = self.state.projects.iter().map(|p| (p.id.clone(), p.root.clone())).collect();
        let engine = cx.background_spawn(async move {
            let switch = glasscode_core::store::EngineSwitch::current();
            // M22: the app's own git calls on worktrees ignore what a session can configure.
            glasscode_core::sys::use_safe_git(true);
            // And this machine's id, for the brain runtime's host (M50).
            let machine = glasscode_core::paths::MachineId::this().ok();
            (switch.is_on("profiles"), bind_keys(&projects), (gate::load(), load_pending()), machine, switch.switches.clone())
        });
        std::thread::Builder::new()
            .name("glasscode-control".into())
            .spawn(move || {
                loop {
                    let stream = match listener.accept() {
                        Ok(stream) => stream,
                        Err(e) => {
                            log::warn!("control socket: {e}");
                            // An error that stays (no more handles) must not keep a core busy.
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                    };
                    let tx = tx.clone();
                    let _ = std::thread::Builder::new().name("glasscode-control-conn".into()).spawn(move || serve(stream, tx));
                }
            })
            .ok();
        cx.spawn_in(window, async move |this, cx| {
            let (profiles, keys, authority, machine, features) = engine.await;
            let started = this.update_in(cx, |this, window, cx| {
                this.control.project_keys = keys;
                // The installed CLIs' argument contract, now that the engine is known (M22).
                this.cli_contract_check(cx);
                this.control.machine = machine.clone();
                this.control.profiles = profiles;
                this.control.engine_features = features;
                if let Some(machine) = machine {
                    let calls = this.brain_host_start(window, cx);
                    this.brain_host = Some(std::sync::Arc::new(crate::brain_host::AppHost::new(machine, calls)));
                }
                let (authority, pending) = authority;
                this.control_set_authority(authority, cx);
                this.control_restore_pending(pending, cx);
                this.control_watch_authority(cx);
                // The agents that waited for the profiles start now, each under its own.
                this.control_engine_read(window, cx);
                // The manager's wake lane, with the v2 engine (M51), and its chat's conversation
                // (M52.1).
                this.lanes_refresh();
                this.chat_start(cx);
                // A study of moving in left paused goes on (M54).
                this.resume_move_in(cx);
                // The scheduled export (M25).
                this.data_export_schedule_start(cx);
                // Memory's learning (M62).
                this.learning_start(cx);
                // Memory's page, read once for the Manager page's tile (v2).
                this.memory_load(cx);
            });
            if started.is_err() {
                return;
            }
            while let Ok((request, source, sink)) = rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.control_handle(request, source, sink, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.control_write_files();
    }

    /// The launcher on the PATH (not for test copies with their own folder), the skill and
    /// Codex's instructions (unless switched off).
    pub fn control_write_files(&self) {
        let own_folder = std::env::var_os("GLASSCODE_HOME").is_some() || std::env::var_os("GLASSCODE_CONTROL_SOCKET").is_some();
        if let Ok(exe) = std::env::current_exe() {
            let bundled = exe.to_string_lossy().contains(".app/Contents/MacOS/");
            if bundled && !own_folder {
                if let Err(e) = glasscode_core::cli::write_launcher(&exe) {
                    log::warn!("could not write the glasscode launcher: {e:#}");
                }
            }
            // Windows: the command goes into Glasscode's folder, so a test copy with a folder of
            // its own (GLASSCODE_HOME) changes only that one. A copy that has only a channel of
            // its own uses the real folder, and leaves the real command as it is.
            let own_channel_only = std::env::var_os("GLASSCODE_HOME").is_none() && std::env::var_os("GLASSCODE_CONTROL_SOCKET").is_some();
            if cfg!(windows)
                && !own_channel_only
                && let Err(e) = glasscode_core::cli::install_command(&glasscode_core::cli::console_program(&exe))
            {
                log::warn!("could not install the glasscode command: {e:#}");
            }
        }
        if self.state.agents.skill_off {
            let _ = std::fs::remove_dir_all(glasscode_core::cli::plugin_dir());
        } else if let Err(e) = glasscode_core::cli::write_plugin() {
            log::warn!("could not write the glasscode skill: {e:#}");
        }
    }

    /// Sandboxed commands leave their request in `<worktree>/.glasscode/cli/`.
    pub fn control_scan(&mut self) {
        let Some(tx) = self.control.tx.clone() else { return };
        let worktrees: HashSet<PathBuf> = self.state.sessions.iter().filter(|s| self.terminals.contains_key(&s.id)).map(|s| s.worktree.clone()).collect();
        for worktree in worktrees {
            if !scan_drop_dir(&worktree, &tx) {
                continue;
            }
            if self.control.excluded.insert(worktree.clone()) {
                let path = worktree.clone();
                std::thread::spawn(move || {
                    let _ = glasscode_core::git::exclude(&path, ".glasscode/");
                });
            }
        }
    }

    /// Who is asking, by the channel (`caller::by_channel`): a valid signature is its session; the
    /// person's own Enter in a shell tab makes a command from that shell theirs; the manager's
    /// brain is the manager by its MCP server's token (`mcp::brain_caller`); anything else is a terminal,
    /// which may read and asks for the rest. The request's `interactive` flag decides nothing (it
    /// only names a terminal; v1's rule that took it at its word, owner decision O13, went with
    /// M56 row 7).
    ///
    /// The channel proves a session too, signed or not (`caller::by_channel_proven`): a request
    /// file is the request of a session in the worktree it was found in; a socket's peer that runs
    /// under a session's program (`session_pids`: each session's terminal process) is that
    /// session's. Only a peer under no session's program may be a program outside Glasscode, and a
    /// peer whose programs cannot be read is refused unless its signature or token says who it is.
    pub fn control_caller(&self, request: &Request, source: Source, session_pids: &[(String, u32)]) -> Result<Caller, Reply> {
        let cwd = request.cwd.as_ref().map(PathBuf::from);
        let signed = |id: &str, sig: &str| (sig == self.control.signature(id)).then(|| self.state.session(id)).flatten().map(|session| Signed { shell: session.agent == AgentKind::Shell });
        let brain = glasscode_core::mcp::brain_caller(request, |text, sig| sig == self.control.signature(text));
        let (channel, proven) = match &source {
            Source::Socket { pid, lineage: Some(lineage) } => (Channel::Socket { pid: *pid }, self.control_rank(caller::sessions_over(lineage, session_pids))),
            Source::Socket { pid, lineage: None } => {
                let says_who = brain.is_some() || request.session.as_deref().zip(request.sig.as_deref()).is_some_and(|(id, sig)| signed(id, sig).is_some());
                if !says_who {
                    return Err(Reply::fail(code::DENIED, "Glasscode cannot tell which program asks (the system did not say which process is on the other end), so it does nothing for it."));
                }
                (Channel::Socket { pid: *pid }, Vec::new())
            }
            // A request file is the request of a session in the worktree it was found in.
            Source::File(worktree) => (Channel::RequestFile, self.control_sessions_in(worktree)),
        };
        // A brain's own MCP server (`glasscode mcp`, M34) carries the token the app signed for it.
        let found = brain.unwrap_or_else(|| caller::by_channel_proven(request, &channel, signed, caller::typed_command_recently, &proven));
        let session = match &found {
            caller::Caller::Session { id, .. } | caller::Caller::ShellTab { session: id, .. } => self.state.session(id).map(|s| (s.agent, self.session_title(s))),
            _ => None,
        };
        Ok(caller_of(found, source, session, (&self.state.manager.name, self.state.manager.brain), request.interactive, cwd))
    }

    /// The sessions of a worktree, the strictest origin first (quarantine, then automation, then
    /// the person's): whose request a file found there is (`caller::by_channel_proven`).
    pub(crate) fn control_sessions_in(&self, worktree: &std::path::Path) -> Vec<String> {
        self.control_rank(self.state.sessions.iter().filter(|s| s.worktree == worktree).map(|s| s.id.clone()).collect())
    }

    /// Sessions, the strictest origin first: quarantine, then automation, then the person's.
    fn control_rank(&self, mut ids: Vec<String>) -> Vec<String> {
        let rank = |id: &str| match self.control.authority.origin(id) {
            gate::SessionOrigin::Quarantine => 0,
            gate::SessionOrigin::Automation => 1,
            gate::SessionOrigin::Person => 2,
        };
        ids.sort_by_key(|id| rank(id));
        ids
    }

    /// The first prompt of `session`, as the agent is started with it: the person's, when they
    /// typed it in a composer ([`ControlUi::first_words`]), else what Glasscode made (from a
    /// ticket, a PR, a handoff, `session new --message`).
    pub fn control_record_first_prompt(&mut self, session: &glasscode_core::model::Session, prompt: &str) {
        let (origin, untyped) = self.control.first_words.remove(&session.id).unwrap_or_else(|| {
            let kind = if session.review.is_some() {
                InjectKind::Review
            } else if session.lineage.len() > 1 {
                InjectKind::Handoff
            } else {
                InjectKind::FirstPrompt
            };
            (Origin::Injected(kind), Vec::new())
        });
        words::record_with(origin, prompt, &untyped, Some(&session.id), None);
    }

    /// What the v2 gate reads: the approved authority, the person's rules of Settings ›
    /// Permissions, and what the app knows of its sessions (their project, who started them, their
    /// branch, mode and account), never what a request says of itself.
    pub fn control_policy_set(&self) -> gate::PolicySet {
        let authority = &self.control.authority;
        let mut set = authority.policy_set(self.state.agents.clone());
        for s in &self.state.sessions {
            let started = authority.origins.as_ref().and_then(|o| o.sessions.get(&s.id));
            set.sessions.insert(
                s.id.clone(),
                gate::SessionFacts {
                    project: self.control.project_keys.get(&s.project_id).cloned(),
                    origin: authority.origin(&s.id),
                    started_by: started.map(|s| s.by.clone()),
                    branch: (!s.branch.is_empty()).then(|| s.branch.clone()),
                    mode: s.mode.clone(),
                    account: s.account_id.clone(),
                },
            );
        }
        // A server session the app has no record of may be in any project the server holds a copy
        // of (all of them, while the server's list is not here): the strictest decides (trust-3).
        let on_server: Vec<gate::ProjectKey> =
            self.state.projects.iter().filter(|p| crate::new_session::server_counterpart(self, &p.id).is_some()).filter_map(|p| self.control.project_keys.get(&p.id).cloned()).collect();
        set.server_projects = if on_server.is_empty() { self.control.project_keys.values().cloned().collect() } else { on_server };
        set.manager_account = self.state.manager.account.clone();
        // What each project's forge enforces (M23, D29): Autopilot's forge writes only where it holds.
        for p in &self.state.projects {
            if let (Some(key), Some(facts)) = (self.control.project_keys.get(&p.id), self.project_files.forge.get(&p.root)) {
                set.forge.insert(key.clone(), *facts);
            }
        }
        set
    }

    /// The v2 gate's decision for an op, with no grant (M21.2 adds them).
    pub fn control_gate(&self, caller: &Caller, op: &Op, targets: &ops::Targets) -> Decision {
        gate::decide(&caller.channel, op, targets, &self.control_policy_set(), None)
    }

    /// Take a newly read authority: and when the live policy file differs from what the person
    /// approved, offer the import screen once for that content.
    pub fn control_set_authority(&mut self, authority: gate::Authority, cx: &mut Context<Self>) {
        for problem in &authority.problems {
            log::warn!("gate: {problem}");
        }
        let offer = match (&authority.live, authority.live_differs) {
            (Some(live), true) => {
                let hash = live.hash();
                (self.control.policy_shown.as_ref() != Some(&hash)).then_some(hash)
            }
            _ => None,
        };
        self.control.authority = authority;
        if let Some(hash) = offer
            && self.modal.is_none()
        {
            self.control.policy_shown = Some(hash);
            let approved = self.control.authority.approved.clone().unwrap_or_default();
            let live = self.control.authority.live.clone().unwrap_or_default();
            let lines = gate::diff(&approved, &live);
            self.open_modal(crate::dialogs::Modal::PolicyChanged { lines, live }, cx);
        }
        // What a wake may be told follows the policy (its Careful projects, D17's accounts).
        self.lanes_projects_refresh();
        self.control_policy_headers(cx);
        cx.notify();
    }

    /// Each project's `POLICY.md` in memory gets its generated header from the policy in force
    /// (M21.1 step 6): written in the background when it changed, one commit for each file whose
    /// header is new.
    fn control_policy_headers(&mut self, cx: &mut Context<Self>) {
        let headers: Vec<(glasscode_core::paths::ProjectKey, String)> = self
            .control
            .project_keys
            .values()
            .map(|key| (key.clone(), gate::policy_header(key, self.control.authority.policy.of(key))))
            .collect();
        let hash = glasscode_core::effects::short_hash(&serde_json::to_string(&headers).unwrap_or_default());
        if self.control.policy_headers.as_deref() == Some(hash.as_str()) || headers.is_empty() {
            return;
        }
        self.control.policy_headers = Some(hash);
        cx.background_spawn(async move {
            let memory = glasscode_core::memstore::Memory::open();
            for (key, header) in headers {
                if let Err(err) = memory.write_policy(&key, &header) {
                    log::warn!("memory: the policy's header of {key} was not written: {err}");
                }
            }
        })
        .detach();
    }

    /// Read the authority again every half minute, off the main thread: a hand edit counts as
    /// Careful as soon as it is seen.
    fn control_watch_authority(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                let authority = cx.background_spawn(async { gate::load() }).await;
                if this.update(cx, |this, cx| {
                    this.control_set_authority(authority, cx);
                    this.control_expire_pending(cx);
                })
                .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// The import screen's answer: import the live file as the person saw it, or keep the approved
    /// policy (written back over the live file). Then read the authority again.
    pub fn control_answer_policy(&mut self, import: Option<gate::Policy>, cx: &mut Context<Self>) {
        let approved = self.control.authority.approved.clone();
        let importing = import.is_some();
        let task = cx.background_spawn(async move {
            let done = match (&import, &approved) {
                (Some(seen), _) => gate::import_live(seen),
                (None, Some(approved)) => gate::approve(approved),
                (None, None) => gate::approve(&gate::Policy::default()),
            };
            (done, gate::load())
        });
        cx.spawn(async move |this, cx| {
            let (done, authority) = task.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => this.show_toast(if importing { "Imported the policy." } else { "Kept the approved policy." }, cx),
                    Err(err) => this.show_toast(&format!("The policy was not changed: {err}"), cx),
                }
                this.control_set_authority(authority, cx);
            });
        })
        .detach();
    }

    /// Whether the manager may give this answer by itself (M61). Ok(None): the gate's word stands
    /// (a project not on Autopilot, no question on the screen, an answer the handler refuses
    /// anyway); Ok(Some): delegated, and kept in `decisions.md` once it went in; Err: why it waits
    /// for the person. Keys into a question are never delegated: the manager answers with
    /// `session.answer`.
    fn control_delegated(&mut self, op: &Op, targets: &ops::Targets, cx: &mut Context<Self>) -> Result<Option<Decided>, String> {
        use glasscode_core::delegation;
        let Some(id) = targets.sessions.first().cloned() else { return Ok(None) };
        let Some(key) = self.control_policy_set().sessions.get(&id).and_then(|facts| facts.project.clone()).or_else(|| self.journal_key(&id)) else { return Ok(None) };
        let policy = self.control.authority.policy.of(&key).clone();
        if policy.level != gate::Level::Autopilot {
            return Ok(None);
        }
        let Some(screen) = self.terminals.get(&id).map(|t| t.read(cx).text_tail(60)) else { return Ok(None) };
        if op.name() == "session.keys" {
            return match glasscode_core::prompt::parse(&screen) {
                Some(prompt) => Err(format!("a question is on its screen (“{}”): the manager answers it with session answer, within what the project delegates", prompt.question.trim())),
                None => Ok(None),
            };
        }
        // The prompt and the option exactly as the handler will find them: one the handler
        // refuses (stale, no such option) fails there by itself.
        let (prompt_id, label) = (op.text("prompt").unwrap_or_default().to_string(), op.text("option").unwrap_or_default().trim().to_string());
        let Ok((prompt, option)) = glasscode_core::prompt::answer_on(&screen, &id, &prompt_id, &label) else { return Ok(None) };
        let Some(delegation) = delegation::delegated(&policy.delegate, &prompt, &option).cloned() else {
            return Err(delegation::not_delegated(&prompt, &option.label));
        };
        let title = self.state.session(&id).map(|s| self.session_title(s)).unwrap_or_else(|| id.clone());
        let line = delegation::decision_line(&title, &prompt, &option, &delegation);
        let asked = format!("{}\n{}\n{}", prompt.title.clone().unwrap_or_default(), prompt.question, prompt.detail.join("\n")).trim().to_string();
        Ok(Some(Decided { session: id, key, line, asked, delegation: delegation.name }))
    }

    /// Record that a caller other than the person started a session or sent it text: it runs by
    /// the automation rules from now on (M22: its profile, for its whole life).
    /// Mark a session quarantined before its agent first starts (D27): it was started for a
    /// pull request's text by an author who is not trusted, so it runs under the quarantine profile
    /// for its whole life, whoever started it.
    pub(crate) fn control_mark_quarantined(&mut self, id: &str, by: &str) {
        let now = glasscode_core::clock::now_ms();
        let origins = self.control.authority.origins.get_or_insert_with(Default::default);
        if !origins.mark(id, gate::SessionOrigin::Quarantine, by, now) {
            return;
        }
        let (id, by) = (id.to_string(), by.to_string());
        std::thread::spawn(move || {
            if let Err(err) = gate::mark_session(&id, gate::SessionOrigin::Quarantine, &by) {
                log::warn!("gate: could not record {id} as quarantined: {err}");
            }
        });
    }

    /// The person's own GitHub logins, and the teammates they confirmed: whose text is trusted
    /// (`gate::trusted_author`, D27).
    pub(crate) fn control_trusted_logins(&self) -> (Vec<String>, Vec<String>) {
        let mut me: Vec<String> = self.manager.me.iter().cloned().collect();
        me.extend(self.github.list.iter().flatten().map(|a| a.login.clone()));
        let confirmed = self.state.manager.people.iter().map(|p| p.github.clone()).filter(|login| !login.is_empty()).collect();
        (me, confirmed)
    }

    /// Quarantine `id` when it was started for a pull request by an author who is not trusted.
    pub(crate) fn control_quarantine_for(&mut self, id: &str, author: &str, association: Option<&str>) {
        let (me, confirmed) = self.control_trusted_logins();
        if glasscode_core::gate::origin_for_input(gate::SessionOrigin::Person, author, association, &me, &confirmed) == gate::SessionOrigin::Quarantine {
            self.control_mark_quarantined(id, &format!("untrusted:{author}"));
        }
    }

    pub(crate) fn control_mark_driven(&mut self, caller: &Caller, sessions: &[String]) {
        if caller.channel.is_person() || matches!(caller.channel, caller::Caller::Phone { .. } | caller::Caller::Machine { .. }) {
            return;
        }
        let by = match &caller.channel {
            caller::Caller::Session { id, .. } => id.clone(),
            caller::Caller::Manager { .. } => "manager".to_string(),
            _ => "outside".to_string(),
        };
        let now = glasscode_core::clock::now_ms();
        let origins = self.control.authority.origins.get_or_insert_with(Default::default);
        let mut changed = Vec::new();
        for id in sessions {
            if origins.mark(id, gate::SessionOrigin::Automation, &by, now) {
                changed.push(id.clone());
            }
        }
        if changed.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for id in changed {
                if let Err(err) = gate::mark_session(&id, gate::SessionOrigin::Automation, &by) {
                    log::warn!("gate: could not record who drives {id}: {err}");
                }
            }
        });
    }

    /// A pending action for an op that asks (v2): numbered past every number given before, and
    /// written to the store off the main thread.
    fn control_new_pending(&mut self, op: &Op, responder: &Responder, plan: &Plan, why: Option<&str>) -> gate::PendingAction {
        let now = glasscode_core::clock::now_ms();
        let mut action = gate::PendingAction::new(op, responder.targets.clone().unwrap_or_default(), Some(responder.caller.channel.clone()), now);
        action.number = self.control.next_approval;
        self.control.next_approval += 1;
        action.who = responder.caller.describe();
        action.session = responder.caller.session.clone();
        action.what = plan.what.clone();
        action.reason = why.unwrap_or_default().to_string();
        action.command = responder.command.clone();
        let kept = action.clone();
        pending_write(move || {
            if let Err(err) = gate::add_pending(kept) {
                log::warn!("pending: could not keep an approval: {err}");
            }
        });
        action
    }

    /// The pending actions after a start: those that still wait come back as cards (with no caller
    /// waiting on them), and their numbers go on from the highest.
    fn control_restore_pending(&mut self, pending: Result<gate::Pending, String>, cx: &mut Context<Self>) {
        let pending = match pending {
            Ok(pending) => pending,
            Err(err) => {
                self.show_toast(format!("The waiting approvals could not be read: {err}"), cx);
                return;
            }
        };
        self.control.pending_high = pending.high_water_ms;
        self.control.next_approval = self.control.next_approval.max(pending.last_number + 1);
        let now = glasscode_core::clock::now_ms();
        for action in pending.waiting(now) {
            if self.control.approvals.iter().any(|a| a.id == action.number) {
                continue;
            }
            let caller = self.control_caller_of(action);
            let (allow_here, always_in) = match action.op() {
                Some(op) => (allow_here(&op, &action.targets), action.targets.projects.first().filter(|key| gate::can_always_allow(&caller.channel, &op, &self.control_policy_set(), key)).cloned()),
                None => (false, None),
            };
            self.control.approvals.push(Approval {
                id: action.number,
                caller,
                kind: action.op().map(|op| op.spec.kind_v1).unwrap_or(Kind::Settings),
                what: action.what.clone(),
                why: (!action.reason.is_empty()).then(|| action.reason.clone()),
                command: action.command.clone(),
                created: action.created_ms / 1000,
                responder: None,
                pending: Some(action.clone()),
                allow_here,
                always_in,
            });
        }
        cx.notify();
    }

    /// The server's pending actions changed the store (a sync, M57): its new asks come as cards,
    /// and a card whose action was settled there goes. It reads the store off the main thread.
    pub fn control_refresh_pending(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async {
            use glasscode_core::store::Store as _;
            gate::Pending::load().map_err(|err| err.to_string())
        });
        cx.spawn(async move |this, cx| {
            let pending = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(pending) = &pending {
                    let open: HashSet<&str> = pending.actions.iter().filter(|a| a.state.is_open()).map(|a| a.id.as_str()).collect();
                    let gone: Vec<u64> = this.control.approvals.iter().filter(|a| a.responder.is_none() && a.pending.as_ref().is_some_and(|p| !open.contains(p.id.as_str()))).map(|a| a.id).collect();
                    for id in gone {
                        this.control.approvals.retain(|a| a.id != id);
                        this.dismiss_popups_for(&format!("approval:{id}"), cx);
                    }
                }
                this.control_restore_pending(pending, cx);
            });
        })
        .detach();
    }

    /// Who asked for a stored action, as the app shows callers.
    fn control_caller_of(&self, action: &gate::PendingAction) -> Caller {
        let channel = action.caller.clone().unwrap_or(caller::Caller::Terminal { pid: None });
        let session_title = action.session.as_deref().and_then(|id| self.state.session(id)).map(|s| self.session_title(s));
        let agent = action.session.as_deref().and_then(|id| self.state.session(id)).map(|s| s.agent);
        let who = action.who.split(" in “").next().unwrap_or(&action.who).to_string();
        // A card asked on the server: its words are the server's, and the card says so.
        let server = self.control.machine.as_ref().is_some_and(|here| action.asked_elsewhere(here)).then(|| self.server.name());
        let who = card_who(&who, server.as_deref());
        Caller { who, channel, session: action.session.clone(), session_title, agent, cwd: None, project: None, drive: None }
    }

    /// The cards whose action waited past its expiry: gone, each told so, and marked in the store.
    fn control_expire_pending(&mut self, cx: &mut Context<Self>) {
        let now = glasscode_core::clock::now_ms();
        let high = self.control.pending_high;
        let expired: Vec<u64> = self.control.approvals.iter().filter(|a| a.pending.as_ref().is_some_and(|p| p.expired(now, high))).map(|a| a.id).collect();
        for id in expired {
            let Some(index) = self.control.approvals.iter().position(|a| a.id == id) else { continue };
            let mut approval = self.control.approvals.remove(index);
            self.dismiss_popups_for(&format!("approval:{id}"), cx);
            if let Some(pending) = &approval.pending {
                let pid = pending.id.clone();
                pending_write(move || {
                    let now = glasscode_core::clock::now_ms();
                    let _ = glasscode_core::store::update::<gate::Pending, Vec<String>>(|p| p.expire(now));
                    log::info!("pending {pid}: expired");
                });
            }
            if let Some(mut responder) = approval.responder.take() {
                responder.decided = ops::Decided::Denied;
                self.reply(responder, Reply::fail(code::DENIED, "It waited too long for the person; nothing was done."));
            }
        }
        cx.notify();
    }

    /// The person answered a pending action (v2). Deny: it is marked denied. Allow: its stored op is
    /// checked again (still waiting, not expired, the same targets, allowed by the gate now) and
    /// planned again by its handler, then run once; else the person reads why nothing was done.
    fn control_decide_pending(&mut self, approval: Approval, allow: bool, for_session: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.control_decide_pending_as(approval, allow, for_session, false, window, cx);
    }

    /// A card asked on the server that the person approved here, for an op only this Mac runs
    /// (M57): the server hands it back with the sync, and it runs here as that approval, once this
    /// Mac's own copy of the card says the person approved it, with the same op. It is checked
    /// again as the ask it was (in time, not refused by the gate now). It reads the store off the
    /// main thread.
    pub(crate) fn control_run_server_card(&mut self, card: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async {
            use glasscode_core::store::Store as _;
            gate::Pending::load().map_err(|err| err.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let pending = task.await;
            let _ = this.update_in(cx, |ws, window, cx| {
                let action = match pending {
                    Ok(pending) => pending.get(&card).cloned(),
                    Err(err) => {
                        log::warn!("pending: a card the server handed back could not be read: {err}");
                        return;
                    }
                };
                let approved_here = action.as_ref().is_some_and(|a| ws.control.machine.as_ref().is_some_and(|here| a.asked_elsewhere(here)) && a.state == gate::PendingState::Approved);
                let Some(action) = action.filter(|_| approved_here) else {
                    log::info!("pending: the server handed back the card {card}, which was not approved here; nothing runs");
                    return;
                };
                let caller = ws.control_caller_of(&action);
                let approval = Approval {
                    id: action.number,
                    caller,
                    kind: action.op().map(|op| op.spec.kind_v1).unwrap_or(Kind::Settings),
                    what: action.what.clone(),
                    why: (!action.reason.is_empty()).then(|| action.reason.clone()),
                    command: action.command.clone(),
                    created: action.created_ms / 1000,
                    responder: None,
                    pending: Some(action),
                    allow_here: false,
                    always_in: None,
                };
                ws.control_decide_pending_as(approval, true, false, true, window, cx);
            });
        })
        .detach();
    }

    /// The person's answer to a card (`server_card`: one asked on the server, approved here and
    /// handed back to run here).
    fn control_decide_pending_as(&mut self, mut approval: Approval, allow: bool, for_session: bool, server_card: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = approval.pending.take() else { return };
        // A card handed back by the server is checked again as the ask it was.
        let pending = if server_card { gate::PendingAction { state: gate::PendingState::Waiting, ..pending } } else { pending };
        // Asked on the server (M57): the answer goes there with the next sync, and it runs there;
        // nothing of it runs on this Mac.
        if !server_card && self.control.machine.as_ref().is_some_and(|here| pending.asked_elsewhere(here)) {
            let (state, said) = if allow { (gate::PendingState::Approved, format!("You allowed it; it runs on {}.", self.server.name())) } else { (gate::PendingState::Denied, "You said no.".to_string()) };
            settle_later(pending.id.clone(), state, Some(said.clone()));
            self.show_toast(said, cx);
            cx.notify();
            return;
        }
        let caller = approval.caller.clone();
        let op = pending.op();
        let mut responder = approval.responder.take().unwrap_or_else(|| Responder {
            sinks: Vec::new(),
            caller: caller.clone(),
            command: pending.command.clone(),
            what: pending.what.clone(),
            kind: approval.kind,
            approval: Some(approval.id),
            op: op.clone(),
            targets: Some(pending.targets.clone()),
            decided: ops::Decided::Allowed,
            on_done: None,
            pending: None,
            undoes: None,
            op_id: None,
            job: None,
            detach: false,
        });
        let pid = pending.id.clone();
        let settle = |state: gate::PendingState, outcome: Option<String>| settle_later(pid.clone(), state, outcome);
        if !allow {
            settle(gate::PendingState::Denied, Some("You said no.".into()));
            responder.decided = ops::Decided::Denied;
            self.reply(responder, Reply::fail(code::DENIED, "The person said no in Glasscode. Do not try another way around it."));
            return;
        }
        let now = glasscode_core::clock::now_ms();
        let checked = op.as_ref().map(|op| {
            let targets = ops::targets(op, &self.world(&caller));
            let decision = match &targets {
                Ok(targets) => self.control_gate(&caller, op, targets),
                Err(_) => Decision::Allow,
            };
            (targets, decision)
        });
        // The server resolved no targets for an op only this Mac runs: what it touches is this
        // Mac's to resolve, now.
        let pending = match &checked {
            Some((Ok(targets), _)) if server_card && pending.targets == glasscode_core::ops::Targets::default() => gate::PendingAction { targets: targets.clone(), ..pending },
            _ => pending,
        };
        let rechecked = match &checked {
            Some((targets, decision)) => pending.recheck(targets.as_ref().map_err(|e| e.text.as_str()), decision, now, self.control.pending_high),
            None => pending.recheck(Err("This Glasscode does not know that action."), &Decision::Allow, now, self.control.pending_high),
        };
        let fail = |ws: &mut Workspace, responder: Responder, said: String, cx: &mut Context<Workspace>| fail_pending(ws, responder, pid.clone(), said, cx);
        let op = match rechecked {
            Ok(op) => op,
            Err(said) => return fail(self, responder, said, cx),
        };
        // The taking back of an op (`ops.undo`): what it touched has to be as that op left it,
        // now as when it was asked (ops-18).
        if let Some(n) = responder.undoes
            && let Err(why) = self.control_undo_holds(n)
        {
            return fail(self, responder, format!("{why}. Nothing was taken back."), cx);
        }
        let plan = match self.op_plan(&caller, &op, None) {
            Ok(plan) => plan,
            Err(Reply::Done { text, .. }) => return fail(self, responder, format!("{}. Nothing was done.", text.lines().next().unwrap_or_default().trim_end_matches('.')), cx),
            Err(_) => return fail(self, responder, "It could not be planned again; nothing was done.".into(), cx),
        };
        // It runs under its card's number from here, its check included: a `wait` that comes now
        // finds neither the card nor the answer. (A card of the server's has the server's number.)
        if !server_card {
            self.control.runs(approval.id, op.name(), &plan.what, &mut responder);
        }
        // The plan's own check (git, gh, a file) runs off the main thread first, as for any op.
        let allow_here = approval.allow_here;
        let id = pending.id.clone();
        self.after_check(plan, window, cx, move |ws, plan, window, cx| {
            let plan = match plan {
                Ok(plan) => plan,
                Err(Reply::Done { text, .. }) => return fail_pending(ws, responder, id, format!("{}. Nothing was done.", text.lines().next().unwrap_or_default().trim_end_matches('.')), cx),
                Err(_) => return fail_pending(ws, responder, id, "It did not pass its check; nothing was done.".into(), cx),
            };
            settle_later(id.clone(), gate::PendingState::Approved, None);
            if for_session
                && allow_here
                && let Some(session) = &caller.session
            {
                let mono = ws.control.started.elapsed().as_millis() as u64;
                ws.control.short.allow(session, &op, &pending.targets, 12 * 60 * 60 * 1000, now, mono);
            }
            responder.decided = ops::Decided::Approved;
            responder.pending = Some(id);
            responder.what = plan.what.clone();
            ws.control.tell_started(&mut responder);
            (plan.run)(ws, responder, window, cx);
        });
    }

    /// "Always allow this in <project>": the policy preview, which the person confirms a second
    /// time before the change is approved.
    pub fn control_offer_always(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(approval) = self.control.approvals.iter().find(|a| a.id == id) else { return };
        let (Some(key), Some(pending)) = (approval.always_in.clone(), approval.pending.as_ref()) else { return };
        let Some(approved) = self.control.authority.approved.clone().or_else(|| (!self.control.authority.live_differs).then(|| self.control.authority.policy.clone())) else {
            self.show_toast("The approved policy could not be read, so nothing can be allowed always.", cx);
            return;
        };
        let op = pending.op_name().to_string();
        let changed = gate::with_always_allowed(&approved, &key, &op);
        let lines = gate::diff(&approved, &changed);
        self.open_modal(crate::dialogs::Modal::AlwaysAllow { approval: id, project: key, op, lines, policy: changed }, cx);
    }

    /// The second confirmation: the changed policy is approved, and the card that asked is approved.
    pub fn control_always_confirmed(&mut self, id: u64, policy: gate::Policy, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async move { (gate::approve(&policy), gate::load()) });
        cx.spawn(async move |this, cx| {
            let (done, authority) = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = done {
                    this.show_toast(format!("The policy was not changed: {err}"), cx);
                }
                this.control_set_authority(authority, cx);
            });
        })
        .detach();
        self.control_decide(id, true, false, window, cx);
    }

    fn control_handle(&mut self, request: Request, source: Source, sink: Sink, window: &mut Window, cx: &mut Context<Self>) {
        // Each session's terminal process: a socket peer under one of them is that session.
        let session_pids: Vec<(String, u32)> = self.terminals.iter().filter_map(|(id, terminal)| terminal.read(cx).child_pid().map(|pid| (id.clone(), pid))).collect();
        let caller = match self.control_caller(&request, source, &session_pids) {
            Ok(caller) => caller,
            Err(refusal) => return sink.send(&refusal),
        };
        // A brain's calls wait until the app has checked the tools of its first turn (brain-m5).
        if let Some(refusal) = glasscode_core::mcp::unchecked_brain(&caller.channel, request.brain.is_some(), &self.control.brains_checked) {
            sink.send(&refusal);
            return;
        }
        // A typed op (`glasscode mcp`), through the gate.
        if let Some(typed) = glasscode_core::mcp::typed_request(&request) {
            match typed {
                Ok(op) => {
                    let command = format!("glasscode mcp: {}", op.name());
                    self.control_gated_as(op, caller, vec![sink], command, None, Gated { detach: request.detach, op_id: request.op_id.clone(), ..Gated::default() }, window, cx);
                }
                Err(error) => sink.send(&crate::ops_run::with_op(crate::ops_run::error_reply(&error), request.op.as_ref().and_then(|o| o["op"].as_str()).and_then(ops::find).map(|o| o.name))),
            }
            return;
        }
        self.control_handle_as(request, sink, caller, window, cx);
    }

    /// The app has checked the tools of a brain's first turn (`mcp::init_tools_ok`): its MCP
    /// server's calls are served from now on. The brain's launch calls it (M50).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn control_brain_checked(&mut self, lane: glasscode_core::caller::Lane, wake: Option<String>) {
        self.control.brains_checked.insert((lane, wake));
    }

    /// A `glasscode` command from a session on the server (the server checked who it is).
    pub fn control_remote_call(&mut self, call: glasscode_core::remote::RemoteCall, window: &mut Window, cx: &mut Context<Self>) {
        // The server names the op its session's words are (`ops::name_of`); the Mac reads them
        // again, and the two agree unless the builds know other ops.
        let here = ops::name_of(&call.request.args, true);
        if call.op.is_some() && call.op.as_deref() != here {
            log::warn!("a server session's command is {:?} there and {here:?} here", call.op);
        }
        let server = self.server.name();
        let channel = caller::by_channel(&call.request, &Channel::Server { session: call.session.clone() }, |_, _| None, |_| false);
        let caller = match &call.session {
            Some(id) => Caller {
                who: call.agent.map(|a| a.name().to_string()).unwrap_or_else(|| "A program".into()),
                channel,
                session: Some(format!("server:{id}")),
                session_title: Some(format!("{} (on {server})", call.session_title.clone().unwrap_or_else(|| "a session".into()))),
                agent: call.agent,
                cwd: None,
                project: call.project.clone(),
                drive: None,
            },
            None => Caller { who: format!("A program on {server}"), channel, session: None, session_title: None, agent: None, cwd: None, project: None, drive: None },
        };
        let sink = Sink::Remote(call.id, self.control.remote_out.clone());
        self.control_handle_as(call.request, sink, caller, window, cx);
    }

    /// Run something that needs the window from where there is none (a background task).
    pub fn with_main_window(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) {
        let Some(main) = self.main_window else { return };
        let me = cx.entity();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| me.update(cx, |ws, cx| run(ws, window, cx)));
        });
    }

    /// A dry run's answer (ops-22): what the op would do, what it touches, whether it would ask the
    /// person, and what would take it back; as a read, so nothing is logged as done.
    fn control_preview(&mut self, plan: Plan, mut responder: Responder, asks: bool) {
        let op = responder.op.take();
        let name = op.as_ref().map(Op::name);
        let undo = op.as_ref().and_then(|op| match op.spec.undo {
            ops::Undo::Inverse(inverse) => Some(inverse),
            ops::Undo::None => None,
        });
        let targets = responder.targets.clone().unwrap_or_default();
        responder.kind = Kind::Read;
        let text = format!("Would {}{}. Nothing was done.", plan.what, if asks { " (after the person's OK)" } else { "" });
        let data = serde_json::json!({ "op": name, "dry_run": true, "would": plan.what, "asks": asks, "targets": targets, "undo": undo });
        self.reply(responder, Reply::ok(text, data));
    }

    /// `then` with the plan once its check (`Plan::check`) passed off the main thread, or with
    /// the check's refusal; at once when it has none.
    pub(crate) fn after_check(&mut self, mut plan: Plan, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Workspace, Result<Plan, Reply>, &mut Window, &mut Context<Workspace>) + 'static) {
        let Some(check) = plan.check.take() else { return then(self, Ok(plan), window, cx) };
        let task = cx.background_spawn(async move { check() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |ws, window, cx| then(ws, result.map(|()| plan), window, cx));
        })
        .detach();
    }

    /// The `glasscode` command's way: the registry reads the words, then
    /// [`Workspace::control_gated`] (the gate decides; v1's runner by Settings › Permissions'
    /// kinds went with M56 row 7).
    fn control_handle_as(&mut self, request: Request, sink: Sink, caller: Caller, window: &mut Window, cx: &mut Context<Self>) {
        let command = shell_line(&request.args);
        match self.control_parse(&caller, &request.args) {
            Ok(op) => self.control_gated_as(op, caller, vec![sink], command, None, Gated { detach: request.detach, op_id: request.op_id.clone(), ..Gated::default() }, window, cx),
            Err(reply) => sink.send(&reply),
        }
    }

    /// An op a caller named, with the v2 engine: Rust resolves what it touches, the gate decides,
    /// and only then does its handler plan it (`op_plan`); a refused op never reaches its handler.
    /// The answer goes to `sinks` (a command), or to `done` (an op the app runs, `run_op`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn control_gated(&mut self, op: Op, caller: Caller, sinks: Vec<Sink>, command: String, done: Option<Box<dyn FnOnce(&mut Workspace, &Reply)>>, window: &mut Window, cx: &mut Context<Self>) {
        self.control_gated_as(op, caller, sinks, command, done, Gated::default(), window, cx);
    }

    /// [`Workspace::control_gated`], for a caller that may not wait for the op (`detach`), or for an
    /// op of a wake's answer (`act`, M51).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn control_gated_as(&mut self, op: Op, caller: Caller, sinks: Vec<Sink>, command: String, done: Option<Box<dyn FnOnce(&mut Workspace, &Reply)>>, gated: Gated, window: &mut Window, cx: &mut Context<Self>) {
        let Gated { detach, act, op_id, undoes, job } = gated;
        // A call with the caller's own op id (ops-10), of an op that changes something: one asked
        // again gets the first one's answer, and never runs twice.
        let op_id = op_id.filter(|_| op.spec.dry_runs() && !op.dry_run());
        if let Some(id) = &op_id {
            if !control::valid_op_id(id) {
                return sinks.iter().for_each(|sink| sink.send(&crate::ops_run::with_op(crate::ops_run::error_reply(&ops::OpError::usage("An op id is 1 to 64 letters, digits and ._:-.")), Some(op.name()))));
            }
            let key = (caller.channel.origin(), id.clone());
            let hash = ops::job::call_hash(&op);
            match self.control_called(&key, &hash, op.name()) {
                Some(Again::Answer(reply)) => {
                    for sink in &sinks {
                        sink.send(&reply);
                    }
                    if let Some(done) = done {
                        done(self, &reply);
                    }
                    return;
                }
                // It waits for the person: this one waits along.
                Some(Again::Join(number)) => return self.control_join(number, sinks),
                None => self.control.op_ids.keep(key, hash, Called::Taken),
            }
        }
        let op_key = op_id.as_ref().map(|id| (caller.channel.origin(), id.clone()));
        let forget = op_key.clone();
        let answer = move |ws: &mut Workspace, sinks: &[Sink], done: Option<Box<dyn FnOnce(&mut Workspace, &Reply)>>, reply: Reply| {
            // Refused before anything ran: the op id is free again.
            if let Some(key) = &forget {
                ws.control.op_ids.forget(key);
            }
            for sink in sinks {
                sink.send(&reply);
            }
            if let Some(done) = done {
                done(ws, &reply);
            }
        };
        // What it touches must be known for the gate to decide: a word that names nothing, or
        // could name several things, is the caller's to fix.
        let targets = match ops::targets(&op, &self.world(&caller)) {
            Ok(targets) => targets,
            Err(error) => return answer(self, &sinks, done, crate::ops_run::with_op(crate::ops_run::error_reply(&error), Some(op.name()))),
        };
        let mut decision = self.control_gate(&caller, &op, &targets);
        // "Allow for the rest of the session": this op on these targets from this session.
        if let (Decision::Ask { .. }, Some(session)) = (&decision, &caller.session)
            && allow_here(&op, &targets)
            && self.control.short.covers(session, &op, &targets, glasscode_core::clock::now_ms(), self.control.started.elapsed().as_millis() as u64)
        {
            decision = Decision::Allow;
        }
        // A session that runs under the person's profile, typed into by the manager or a session
        // it drives: it takes the automation profile only at its next start, so this asks (M22).
        if self.control.profiles
            && decision == Decision::Allow
            && op.spec.group == ops::OpGroup::SessionInput
            && !caller.channel.is_person()
            && targets.sessions.iter().any(|id| self.control.profile_running.get(id) == Some(&gate::SessionOrigin::Person))
        {
            decision = Decision::Ask { why: "that session runs under your own profile until it starts again; typing into it from here asks".into() };
        }
        // M61: on Autopilot, the manager answers a session's question only within the decisions the
        // project delegates to it; any other answer is a card. What it answers goes to the
        // project's decisions.md.
        let mut done = done;
        if decision == Decision::Allow && matches!(op.name(), "session.answer" | "session.keys") && matches!(caller.channel, caller::Caller::Manager { .. }) {
            match self.control_delegated(&op, &targets, cx) {
                Ok(None) => {}
                // Kept once the answer went in.
                Ok(Some(keep)) => {
                    let inner = done.take();
                    done = Some(Box::new(move |ws: &mut Workspace, reply: &Reply| {
                        if matches!(reply, Reply::Done { code: 0, .. }) {
                            keep.write(ws);
                        }
                        if let Some(inner) = inner {
                            inner(ws, reply);
                        }
                    }));
                }
                Err(why) => decision = Decision::Ask { why },
            }
        }
        // A wake proposes; only under the playbook that fired it, approved to act, does it act
        // (M51). Its proposals, and any other op past a read that its tools ask for, are cards.
        let a_wake = matches!(&caller.channel, caller::Caller::Manager { lane: caller::Lane::Wake, wake: Some(wake), .. } if glasscode_core::runtime::lanes::brain_wake(wake));
        let card;
        (decision, card) = for_a_wake(decision, act.as_ref(), a_wake, op.spec.effect == ops::EffectClass::Read);
        // The manager's lanes, its chat and its wakes' brains (not a playbook's or a schedule's
        // run, nor v1's brain): a wake's tools reach no Careful project but the one it is about
        // alone (trust-9); a wake does not act while the person talks to the manager; one lane at
        // a time works on a session or a repository. A card acts on nothing yet: it claims nothing.
        let brain_lane = match &caller.channel {
            caller::Caller::Manager { lane: caller::Lane::Chat, .. } => Some((caller::Lane::Chat, None)),
            caller::Caller::Manager { lane: caller::Lane::Wake, wake: Some(wake), .. } if glasscode_core::runtime::lanes::brain_wake(wake) => Some((caller::Lane::Wake, Some(wake.clone()))),
            _ => None,
        };
        // The manager moves the window only in answer to the person's message of the last 30 s
        // (M52.2, ux-5); a wake, a playbook or a schedule never does. What it would have shown is a
        // "Show me" chip in the conversation, the person's to take.
        if glasscode_core::runtime::chat::moves_window(&op)
            && !matches!(decision, Decision::Never { .. })
            && let Err(why) = glasscode_core::runtime::chat::may_move_screen(&caller.channel, self.chat_person_asked_ms(), glasscode_core::clock::now_ms())
        {
            self.chat_show_me(&op);
            let text = format!("Not moved: {why}. The person has a “Show me” chip in the chat for it.");
            return answer(self, &sinks, done, crate::ops_run::with_op(Reply::ok(text, serde_json::json!({ "moved": false, "show_me": true })), Some(op.name())));
        }
        if let Some((lane, wake)) = brain_lane {
            if let Some(wake) = wake {
                let set = self.control_policy_set();
                let mut touched = targets.projects.clone();
                touched.extend(targets.sessions.iter().filter_map(|id| set.sessions.get(id).and_then(|facts| facts.project.clone())));
                let own = self.lanes.wake_projects(&wake);
                if let Err(why) = glasscode_core::runtime::lanes::wake_may_touch(&touched, &|key| set.policy.of(key).level == gate::Level::Careful, &own) {
                    return answer(self, &sinks, done, crate::ops_run::with_op(Reply::fail(code::DENIED, format!("Not allowed: {why}.")), Some(op.name())));
                }
            }
            if !card && let Err(busy) = glasscode_core::runtime::lanes::lane_may_act(&self.lanes.hold, &self.lanes.locks, lane, op.spec.effect, &targets, op.spec.summary) {
                return answer(self, &sinks, done, crate::ops_run::with_op(Reply::fail(code::FAILED, busy), Some(op.name())));
            }
        }
        let mut responder = Responder {
            sinks,
            caller: caller.clone(),
            command,
            what: op.spec.summary.to_string(),
            kind: op.spec.kind_v1,
            approval: None,
            op: Some(op.clone()),
            targets: Some(targets),
            decided: ops::Decided::Allowed,
            on_done: done,
            pending: None,
            undoes,
            op_id: op_key,
            job,
            detach,
        };
        if let Decision::Never { why } = &decision {
            responder.decided = ops::Decided::Never;
            let text = format!("Not allowed: {why}. Ask the person to do it themselves, or to change the project's policy in Glasscode.");
            self.reply(responder, Reply::fail(code::DENIED, text));
            return;
        }
        let plan = match self.op_plan(&caller, &op, op_id.as_deref()) {
            Ok(plan) => plan,
            Err(reply) => return answer(self, &responder.sinks, responder.on_done.take(), reply),
        };
        let name = op.name();
        self.after_check(plan, window, cx, move |ws, plan, window, cx| {
            let plan = match plan {
                Ok(plan) => plan,
                Err(reply) => return answer(ws, &responder.sinks, responder.on_done.take(), crate::ops_run::with_op(reply, Some(name))),
            };
            responder.what = plan.what.clone();
            responder.kind = plan.kind;
            // A dry run says what it would do, and runs nothing: no card, no claim, no record of
            // an effect (ops-22). The gate's "never" has answered above.
            if responder.op.as_ref().is_some_and(Op::dry_run) {
                return ws.control_preview(plan, responder, matches!(decision, Decision::Ask { .. }));
            }
            match decision {
                // A caller that does not wait (the `glasscode` command and `glasscode mcp`, for a
                // long op) has an id at once, and the result under it (`app.wait <id>`).
                Decision::Allow if detach => {
                    let id = ws.control.next_approval;
                    ws.control.next_approval += 1;
                    ws.control.runs(id, name, &plan.what, &mut responder);
                    ws.control.tell_started(&mut responder);
                    (plan.run)(ws, responder, window, cx)
                }
                Decision::Allow => (plan.run)(ws, responder, window, cx),
                Decision::Ask { why } => ws.control_ask(plan, responder, Some(why), cx),
                Decision::Never { .. } => unreachable!("answered above"),
            }
        });
    }

    fn control_ask(&mut self, plan: Plan, mut responder: Responder, why: Option<String>, cx: &mut Context<Self>) {
        // An approval is data, kept across a restart (M21.2): its op's pending action. Every ask
        // is the gate's (`control_gated_as`), which has the op.
        let Some(op) = responder.op.clone() else {
            return self.reply(responder, Reply::fail(code::FAILED, "Nothing to ask: this request names no op."));
        };
        let pending = self.control_new_pending(&op, &responder, &plan, why.as_deref());
        let id = pending.number;
        responder.approval = Some(id);
        if let Some(key) = responder.op_id.clone() {
            self.control_set_called(&key, Called::Waiting(id));
        }
        let targets = responder.targets.clone().unwrap_or_default();
        let (allow_here, always_in) = (allow_here(&op, &targets), targets.projects.first().filter(|key| gate::can_always_allow(&responder.caller.channel, &op, &self.control_policy_set(), key)).cloned());
        let approval = Approval {
            id,
            caller: responder.caller.clone(),
            kind: plan.kind,
            what: plan.what,
            why,
            command: responder.command.clone(),
            created: glasscode_core::model::now(),
            responder: None,
            // Planned again from its stored op when it is approved.
            pending: Some(pending),
            allow_here,
            always_in,
        };
        let summary = approval.summary();
        for sink in &responder.sinks {
            sink.send(&Reply::Waiting { approval: id, summary: summary.clone() });
        }
        let agent = approval.caller.agent.unwrap_or(AgentKind::Claude);
        let title = card_title(&approval.caller);
        let body = match &approval.why {
            Some(why) => format!("{}? ({})", capitalize(&approval.what), crate::platform::said_here(why)),
            None => format!("{}?", capitalize(&approval.what)),
        };
        // What the manager asks is a card in its conversation too, where the person talks to it
        // (M51): by the pending action's id, from the lane that asked.
        if let (Some(pending), caller::Caller::Manager { lane, wake, .. }) = (&approval.pending, &approval.caller.channel) {
            let author = match lane {
                caller::Lane::Chat => conversation::Author::Chat,
                caller::Lane::Wake => conversation::Author::Wake(wake.clone().unwrap_or_default()),
            };
            let draft = conversation::Draft { author, kind: conversation::Kind::Card { pending: pending.id.clone() }, text: body.clone(), refs: Vec::new(), topic: None };
            cx.background_spawn(async move {
                if let Err(err) = conversation::Conversation::load().post(draft) {
                    log::warn!("manager: a card could not be posted in the conversation: {err}");
                }
            })
            .detach();
        }
        let mut approval = approval;
        approval.responder = Some(responder);
        let review = !approval.allow_here;
        self.journal_approval(id, &approval.caller, &approval.what, approval.kind, None);
        self.control.approvals.push(approval);
        self.notify_approval(id, agent, title, body, review, cx);
        cx.notify();
        // Debug builds' UI tests: answer by itself after a moment (allow, deny, session).
        if let Some(answer) = std::env::var("GLASSCODE_DEBUG_DECIDE").ok().filter(|a| cfg!(debug_assertions) && !a.is_empty()) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = this.update(cx, |ws, cx| ws.control_debug_decide(id, &answer, cx));
            })
            .detach();
        }
    }

    /// The debug answer needs a window: the main one.
    fn control_debug_decide(&mut self, id: u64, answer: &str, cx: &mut Context<Self>) {
        let (allow, session) = (answer != "deny", answer == "session");
        self.with_main_window(cx, move |ws, window, cx| ws.control_decide(id, allow, session, window, cx));
    }

    /// Allow or deny a waiting request (`for_session`: and the same kind from that session
    /// from now on, until Glasscode quits).
    pub fn control_decide(&mut self, id: u64, allow: bool, for_session: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.control.approvals.iter().position(|a| a.id == id) else { return };
        let mut approval = self.control.approvals.remove(index);
        self.dismiss_popups_for(&format!("approval:{id}"), cx);
        // Every decision goes to the journal (M21.2 step 7). Each approval is a pending action
        // (v1's in-memory ones went with M56 row 7).
        self.journal_approval(id, &approval.caller, &approval.what, approval.kind, Some(allow));
        self.control_decide_pending(approval, allow, for_session, window, cx);
        cx.notify();
    }

    /// Send the answer, keep it for `wait`, and log what was done.
    pub fn reply(&mut self, mut responder: Responder, reply: Reply) {
        // A button's own command (no op): its answer, as it came.
        if responder.op.is_none()
            && let Some(done) = responder.on_done.take()
        {
            done(self, &reply);
            return;
        }
        let mut reply = crate::ops_run::with_op(reply, responder.op.as_ref().map(Op::name));
        // What takes it back (ops-18): the inverse op and its arguments, and the number `ops.undo`
        // takes it back by. The taking back of an op has none (no redo), and marks the op it took
        // back.
        if let (Some(op), Reply::Done { code: code::OK, data, .. }) = (&responder.op, &mut reply)
            && data.is_object()
        {
            if let Some(n) = responder.undoes {
                if let Some(data) = data.as_object_mut() {
                    data.remove("undo");
                }
                data["undid"] = serde_json::json!(n);
                if let Some(record) = self.control.undoable.iter_mut().find(|u| u.n == n) {
                    record.undone = true;
                }
            } else if let Some(undo) = ops::undo_of(op, data) {
                let n = self.control.next_undo;
                self.control.next_undo += 1;
                let version = crate::ops_v2::undo_version(self, &undo);
                self.control.undoable.push_back(Undoable { n, op: op.name(), origin: responder.caller.channel.origin(), inverse: undo.clone(), version, undone: false });
                while self.control.undoable.len() > UNDOABLE_KEPT {
                    self.control.undoable.pop_front();
                }
                data["undo"] = undo;
                data["undo_id"] = serde_json::json!(n);
            }
        }
        // An approved pending action has run: what came of it, on its record.
        if let (Some(id), Reply::Done { code: status, text, .. }) = (responder.pending.take(), &reply) {
            let outcome = format!("{}{}", if *status == code::OK { "" } else { "It failed: " }, text.lines().next().unwrap_or_default());
            pending_write(move || {
                if let Err(err) = gate::settle_pending(&id, gate::PendingState::Ran, Some(outcome)) {
                    log::warn!("pending {id}: {err}");
                }
            });
        }
        // A session a caller other than the person started, or sent text to, is driven by it.
        if let (Some(op), Reply::Done { code: code::OK, data, .. }) = (&responder.op, &reply) {
            let mut driven: Vec<String> = Vec::new();
            match op.spec.group {
                ops::OpGroup::SessionStart => driven.extend(data.get("id").and_then(serde_json::Value::as_str).map(str::to_string)),
                ops::OpGroup::SessionInput => driven.extend(responder.targets.as_ref().map(|t| t.sessions.clone()).unwrap_or_default()),
                _ => {}
            }
            if !driven.is_empty() {
                let caller = responder.caller.clone();
                self.control_mark_driven(&caller, &driven);
            }
        }
        // The journal's record of it (M14 writes it), made from the op, not from words: a
        // command's, and an op the app ran for the person (`run_op`).
        if let (Some(op), Reply::Done { code: status, .. }) = (&responder.op, &reply) {
            let who = responder.caller.journal_word();
            let action = ops::Action::of(op, responder.targets.take().unwrap_or_default(), who, responder.caller.session.clone(), responder.decided, *status, glasscode_core::clock::now_ms());
            self.control.actions.insert(0, action);
            self.control.actions.truncate(200);
        }
        self.control.answered(&responder, &reply);
        // The journal's op event (M14): with the log line, below; for a read, and for an op the
        // app ran for the person (`run_op`), without one.
        let journaled = self.control.actions.first().filter(|a| responder.op.as_ref().is_some_and(|op| op.name() == a.op)).cloned();
        if let Some(done) = responder.on_done.take() {
            if let Some(action) = &journaled {
                self.journal_op(action, None);
            }
            done(self, &reply);
            return;
        }
        for sink in &responder.sinks {
            sink.send(&reply);
        }
        let Reply::Done { code: status, text, data } = &reply else { return };
        if responder.kind == Kind::Read && responder.approval.is_none() {
            if let Some(action) = &journaled {
                self.journal_op(action, None);
            }
            return;
        }
        let (what, outcome) = logged(&responder.what, *status, text, data);
        let entry = LogEntry {
            at: glasscode_core::model::now(),
            who: responder.caller.who.clone(),
            session: responder.caller.session.clone(),
            session_title: responder.caller.session_title.clone(),
            what,
            command: responder.command.clone(),
            outcome: outcome.into(),
        };
        if let Some(action) = &journaled {
            self.journal_op(action, Some(&entry));
        }
        self.control.log.insert(0, entry);
        self.control.log.truncate(200);
    }

    /// What became of a call with this op id (ops-10), if this run knows: its answer, or the
    /// request that waits for the person (`Join`). An op id used for another call is refused.
    fn control_called(&self, key: &(String, String), hash: &str, op: &str) -> Option<Again> {
        let called = match self.control.op_ids.seen(key, hash) {
            ops::job::Seen::New => return None,
            ops::job::Seen::OtherCall => return Some(Again::Answer(crate::ops_run::with_op(crate::ops_run::error_reply(&ops::OpError::new(ops::ErrorCode::Busy, format!("The op id {} was used for another call: give this one a new id.", key.1))), Some(op)))),
            ops::job::Seen::Is(called) => called,
        };
        let repeated = |reply: &Reply| match reply.clone() {
            Reply::Done { code, text, mut data } => {
                if data.is_object() {
                    data["repeated"] = serde_json::json!(true);
                }
                Reply::Done { code, text, data }
            }
            other => other,
        };
        Some(match called {
            Called::Done(reply) => Again::Answer(repeated(reply)),
            Called::Waiting(number) if self.control.approvals.iter().any(|a| a.id == *number) => Again::Join(*number),
            Called::Waiting(number) => match self.control.results.get(number) {
                Some((_, reply, _)) => Again::Answer(repeated(reply)),
                None => Again::Join(*number),
            },
            Called::Running(id) => match self.control.running.get(id) {
                Some(running) => Again::Answer(running_reply(*id, running)),
                None => Again::Answer(self.control.results.get(id).map(|(_, reply, _)| repeated(reply)).unwrap_or_else(|| Reply::fail(code::FAILED, format!("#{id} ended, and its answer was not kept.")))),
            },
            Called::Taken => Again::Answer(crate::ops_run::with_op(crate::ops_run::error_reply(&ops::OpError::new(ops::ErrorCode::Busy, format!("The first call with the op id {} is still being looked at: ask again once it answered.", key.1))), Some(op))),
        })
    }

    fn control_set_called(&mut self, key: &(String, String), called: Called) {
        self.control.op_ids.set(key, called);
    }

    /// Wait along with the request `number` that waits for the person: its answer when it has one.
    fn control_join(&mut self, number: u64, mut sinks: Vec<Sink>) {
        if let Some((_, reply, _)) = self.control.results.get(&number).cloned() {
            for sink in &sinks {
                sink.send(&reply);
            }
            return;
        }
        let Some(approval) = self.control.approvals.iter_mut().find(|a| a.id == number) else {
            for sink in &sinks {
                sink.send(&Reply::fail(code::FAILED, format!("Nothing is waiting as #{number} (Glasscode forgets answers when it quits).")));
            }
            return;
        };
        let summary = approval.summary();
        for sink in &sinks {
            sink.send(&Reply::Waiting { approval: number, summary: summary.clone() });
        }
        if let Some(waiting) = approval.responder.as_mut() {
            waiting.sinks.append(&mut sinks);
        }
    }

    /// `cancel <id>` (M33.2, ops-10): a long op its caller started stops at its next step; a
    /// request that waits for the person is taken back. The caller's own, or any for the person.
    pub(crate) fn control_cancel(&mut self, id: u64, caller: &Caller, cx: &mut Context<Self>) -> Reply {
        let mine = |origin: &str| caller.channel.may_follow(origin);
        if let Some(reply) = self.control.stop(id, &caller.channel) {
            return reply;
        }
        if let Some(index) = self.control.approvals.iter().position(|a| a.id == id) {
            let origin = self.control.approvals[index].caller.channel.follower();
            if !mine(&origin) {
                return Reply::fail(code::DENIED, format!("#{id} is another caller's request: only it, or the person, may take it back."));
            }
            let mut approval = self.control.approvals.remove(index);
            self.dismiss_popups_for(&format!("approval:{id}"), cx);
            self.journal_approval(id, &approval.caller, &approval.what, approval.kind, Some(false));
            if let Some(pending) = &approval.pending {
                let pid = pending.id.clone();
                pending_write(move || {
                    if let Err(err) = gate::settle_pending(&pid, gate::PendingState::Denied, Some("taken back by its caller".into())) {
                        log::warn!("pending {pid}: {err}");
                    }
                });
            }
            if let Some(mut responder) = approval.responder.take() {
                responder.decided = ops::Decided::Denied;
                self.reply(responder, Reply::fail(code::FAILED, "Taken back by its caller before the person answered; nothing was done."));
            }
            cx.notify();
            return Reply::ok(format!("Took back #{id} ({}); nothing was done.", approval.what), serde_json::json!({ "id": id, "status": "withdrawn" }));
        }
        if self.control.results.contains_key(&id) {
            return Reply::fail(code::FAILED, format!("#{id} has answered already: `wait {id}` gives its answer."));
        }
        Reply::fail(code::FAILED, format!("Nothing runs or waits as #{id} (Glasscode forgets them when it quits)."))
    }

    /// The op kept as `n` can still be taken back: not yet, and what it touched is as it left it.
    pub(crate) fn control_undo_holds(&self, n: u64) -> Result<(), String> {
        let record = self.control.undoable.iter().find(|u| u.n == n).ok_or_else(|| format!("#{n} is not kept any more (Glasscode keeps the last {UNDOABLE_KEPT}, until it quits)"))?;
        if record.undone {
            return Err(format!("#{n} ({}) was taken back already", record.op));
        }
        match &record.version {
            crate::ops_v2::Version::Navigation => Ok(()),
            crate::ops_v2::Version::Unreadable => Err(format!("Glasscode cannot see whether what {} changed has changed since, so it is not taken back from here; {} does it, under your own rule", record.op, record.inverse["op"].as_str().unwrap_or_default())),
            then => match crate::ops_v2::undo_version(self, &record.inverse) {
                now if now == *then => Ok(()),
                _ => Err(format!("what {} changed has changed since", record.op)),
            },
        }
    }

    /// `ops.undo`: the inverse of the op kept as `n`, as a call of the caller's own (its rule
    /// decides, never the person's), answering where `ops.undo` would have.
    pub(crate) fn control_undo(&mut self, r: Responder, n: u64, inverse: Op, window: &mut Window, cx: &mut Context<Self>) {
        let Responder { sinks, caller, command, on_done, approval, .. } = r;
        // The inverse op answers from here on, under a number of its own if it needs one.
        if let Some(id) = approval {
            self.control.running.remove(&id);
        }
        self.control_gated_as(inverse, caller, sinks, command, on_done, Gated { undoes: Some(n), ..Gated::default() }, window, cx);
    }

    /// `glasscode wait <id>`: the answer, or wait along.
    pub fn control_wait(&mut self, id: u64, mut responder: Responder) {
        // Only the caller that asked (or the person) follows an op: anyone else is told nothing
        // waits as that number, as if there were none (`Caller::may_follow`).
        let asker = responder.caller.channel.clone();
        let nothing = |responder: &Responder| {
            for sink in &responder.sinks {
                sink.send(&Reply::fail(code::FAILED, format!("Nothing is waiting as #{id} (Glasscode forgets answers when it quits).")));
            }
        };
        if let Some(reply) = self.control.look(id, &asker) {
            for sink in &responder.sinks {
                sink.send(&reply);
            }
            return;
        }
        let Some(approval) = self.control.approvals.iter_mut().find(|a| a.id == id && asker.may_follow(&a.caller.channel.follower())) else {
            return nothing(&responder);
        };
        let summary = approval.summary();
        for sink in &responder.sinks {
            sink.send(&Reply::Waiting { approval: id, summary: summary.clone() });
        }
        if let Some(waiting) = approval.responder.as_mut() {
            waiting.sinks.append(&mut responder.sinks);
        }
    }

    /// What waits for the person, as `app.approvals` lists it for `viewer`: every card for the
    /// person and the manager (whose job the cards are); a session's or a program's own only.
    pub fn control_approvals_json(&self, viewer: &caller::Caller) -> serde_json::Value {
        serde_json::Value::Array(
            self.control
                .approvals
                .iter()
                .filter(|a| sees_approval(viewer, a))
                .map(|a| serde_json::json!({ "id": a.id, "who": a.caller.who, "session": a.caller.session, "session_title": a.caller.session_title, "what": a.what, "command": a.command, "kind": a.kind.key(), "created": a.created }))
                .collect(),
        )
    }
}

/// Whether `viewer` sees the card `approval` in `app.approvals`: the person and the manager every
/// one; anyone else only its own (`Caller::may_follow`), so a session never reads what another
/// session or the manager asked (a message's text, a command line).
pub(crate) fn sees_approval(viewer: &caller::Caller, approval: &Approval) -> bool {
    matches!(viewer, caller::Caller::Manager { .. }) || viewer.may_follow(&approval.caller.channel.follower())
}

/// What a call with an op id that came again gets: an answer, or to wait along (`control_called`).
enum Again {
    Answer(Reply),
    Join(u64),
}

impl ControlUi {
    /// From now on the op `responder` answers runs as `id`: `wait` says how far it got, and
    /// `cancel` stops it, until it answers (`answered`).
    fn runs(&mut self, id: u64, op: &'static str, what: &str, responder: &mut Responder) {
        let job = ops::job::Job::new();
        self.running.insert(id, Running { what: what.to_string(), op, origin: responder.caller.channel.follower(), job: job.clone() });
        if let Some(key) = &responder.op_id {
            self.op_ids.set(key, Called::Running(id));
        }
        responder.approval = Some(id);
        responder.job = Some(job);
    }

    /// A caller that does not wait for the op hears that it runs, and by which number to ask after
    /// it. One that waits keeps its line, for the answer.
    fn tell_started(&self, responder: &mut Responder) {
        let Some(id) = responder.approval.filter(|_| responder.detach) else { return };
        let Some(running) = self.running.get(&id) else { return };
        let cancellable = ops::job::CANCELLABLE.contains(&running.op);
        let cancel = if cancellable { format!(", and `cancel {id}` stops it") } else { String::new() };
        let started = Reply::ok(format!("Started (#{id}): {}. `wait {id}` gets the result{cancel}.", running.what), serde_json::json!({ "status": "started", "id": id, "cancellable": cancellable }));
        for sink in std::mem::take(&mut responder.sinks) {
            sink.send(&started);
        }
    }

    /// The op `responder` answers runs no more: its answer is kept, for `wait` and for a call with
    /// the same op id.
    fn answered(&mut self, responder: &Responder, reply: &Reply) {
        if let Some(id) = responder.approval {
            let job = self.running.remove(&id).map(|running| running.job);
            self.results.insert(id, (responder.caller.channel.follower(), reply.clone(), job));
        }
        if let (Some(key), Reply::Done { .. }) = (&responder.op_id, reply) {
            self.op_ids.set(key, Called::Done(reply.clone()));
        }
    }

    /// What `asker` hears of `id` at once: its answer, or how far it got. None for a card, and for
    /// a number that is nothing or another caller's.
    fn look(&mut self, id: u64, asker: &caller::Caller) -> Option<Reply> {
        if let Some((whose, reply, job)) = self.results.get(&id).filter(|(whose, ..)| asker.may_follow(whose)) {
            if let Some(job) = job.as_ref().filter(|_| asker.follower() == *whose) {
                job.take();
            }
            return Some(reply.clone());
        }
        let running = self.running.get(&id).filter(|running| asker.may_follow(&running.origin))?;
        // Its responder has the job until it answers. Without one no answer comes, and who follows
        // it would ask for ever.
        if Arc::strong_count(&running.job) == 1 {
            let lost = Reply::fail(code::FAILED, format!("#{id} ({}) ended without an answer.", running.what));
            self.results.insert(id, (running.origin.clone(), lost.clone(), None));
            self.running.remove(&id);
            return Some(lost);
        }
        // The person may look too. That does not say that the one who asked for it follows it.
        if asker.follower() == running.origin {
            running.job.ask();
        }
        Some(running_reply(id, running))
    }

    /// `cancel <id>` for an op that runs. None when nothing runs as `id`.
    fn stop(&self, id: u64, asker: &caller::Caller) -> Option<Reply> {
        let running = self.running.get(&id)?;
        if !asker.may_follow(&running.origin) {
            return Some(Reply::fail(code::DENIED, format!("#{id} is another caller's: only it, or the person, may stop it.")));
        }
        if !ops::job::CANCELLABLE.contains(&running.op) {
            return Some(Reply::fail(code::FAILED, format!("#{id} ({}) does not stop midway; `wait {id}` gets its answer when it is done.", running.what)));
        }
        running.job.cancel();
        Some(Reply::ok(format!("Asked #{id} to stop ({}): it stops at its next step. `wait {id}` says what came of it.", running.what), serde_json::json!({ "id": id, "status": "cancelling" })))
    }
}

/// An op that runs: how far it got, as an answer (`data.status` "running"), never "waiting",
/// which callers read as waiting for the person.
fn running_reply(id: u64, running: &Running) -> Reply {
    let progress = running.job.progress();
    let how = progress.as_ref().map(|p| format!(" ({})", p.words())).unwrap_or_default();
    let stopping = if running.job.cancelled() { "; asked to stop" } else { "" };
    Reply::ok(format!("Still running (#{id}): {}{how}{stopping}. Ask again later.", running.what), serde_json::json!({ "status": "running", "id": id, "what": running.what, "progress": progress, "cancelling": running.job.cancelled(), "cancellable": ops::job::CANCELLABLE.contains(&running.op) }))
}

/// "add “X” to Today" → "Added “X” to Today"; "remove the worktree x" → "Removed the worktree x".
fn past_tense(what: &str) -> String {
    let (first, rest) = match what.split_once(' ') {
        Some((a, b)) => (a, format!(" {b}")),
        None => (what, String::new()),
    };
    let verb = match first {
        "add" => "Added",
        "remove" => "Removed",
        "delete" => "Deleted",
        "draw" => "Drew",
        "close" => "Closed",
        "restart" => "Restarted",
        "rename" => "Renamed",
        "move" => "Moved",
        "start" => "Started",
        "send" => "Sent",
        "snooze" => "Snoozed",
        "comment" => "Commented",
        "import" => "Imported",
        "clone" => "Cloned",
        "make" => "Made",
        "open" => "Opened",
        "re-run" => "Re-ran",
        "hand" => "Handed",
        "change" => "Changed",
        "tick" => "Ticked",
        "put" => "Put",
        "approve" => "Approved",
        "answer" => "Answered",
        "pause" => "Paused",
        "resume" => "Resumed",
        "cancel" => "Cancelled",
        "show" => return format!("Opened {}", rest.trim_start().trim_start_matches("the ")),
        "notify" => return "Sent you a notification".to_string(),
        other => return capitalize(&format!("{other}{rest}")),
    };
    format!("{verb}{rest}")
}

/// What the log says of an op that was to do `what`, by its answer, and how it ended. Agents read the
/// log too, so it has nothing of an answer that was marked as data: the window shows the person why.
fn logged(what: &str, status: i32, text: &str, data: &serde_json::Value) -> (String, &'static str) {
    let first = text.lines().next().unwrap_or_default().trim();
    match status {
        // Nothing went wrong, and there is no film either.
        code::OK if data["status"] == glasscode_core::video::answers::NOT_RENDERED => (format!("Did not {what}: you asked for a change first"), "done"),
        code::OK => (past_tense(what), "done"),
        code::DENIED => (format!("Was not allowed to {what}"), "denied"),
        _ if !glasscode_core::runtime::wrap::wrapped(text) => (format!("Could not {what}: {}", strip_prefixes(first, what)), "failed"),
        _ if data["status"] == "cancelled" => (format!("Could not {what}: it was stopped"), "failed"),
        _ => (format!("Could not {what}"), "failed"),
    }
}

/// Drop a leading "Could not …:" the command already put on its error, so the log is not doubled.
fn strip_prefixes<'a>(text: &'a str, _what: &str) -> &'a str {
    text.split_once(": ").map(|(head, tail)| if head.to_lowercase().starts_with("could not") { tail } else { text }).unwrap_or(text)
}

pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Who a card says asked: one asked on another machine (`server`) is labelled as that machine's,
/// as it wrote the card's words (who, what and why).
fn card_who(who: &str, server: Option<&str>) -> String {
    match server {
        Some(server) => format!("{who}, from {server}"),
        None => who.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card the server asked says it is the server's: its words (who, what, why) are the
    /// server's to write, so the person knows whose they read. One asked here is as it says.
    /// The person's own request (a `glasscode` line in a shell tab) is never "You asks you"; a
    /// program's says who asks.
    #[test]
    fn a_card_of_the_persons_own_request_is_worded_for_them() {
        assert_eq!(card_title(&Caller::you()), "Confirm your request");
        let program = Caller { who: "A program outside Glasscode".into(), channel: caller::Caller::Terminal { pid: Some(1) }, session: None, session_title: None, agent: None, cwd: None, project: None, drive: None };
        assert_eq!(card_title(&program), "A program outside Glasscode asks you");
    }

    #[test]
    fn a_server_card_says_it_is_from_the_server() {
        assert_eq!(card_who("The manager on the server", Some("devbox")), "The manager on the server, from devbox");
        assert_eq!(card_who("Claude", None), "Claude");
    }

    /// A wake acts only under the playbook that fired it (M51): its proposals, and any other op of
    /// its tools past a read, are cards whatever the gate would allow; a "never" stays never.
    #[test]
    /// Who a request is (M56 row 7: by its channel, v1's `Trust` gone): the person only on the
    /// person's own channels; a session's agent or program is an agent; a signed shell tab whose
    /// session went meanwhile is a program outside Glasscode, not the person; a terminal that says
    /// it was typed at is still a terminal.
    #[test]
    fn who_a_request_is_comes_from_its_channel() {
        let manager = ("Robin's manager", AgentKind::Claude);
        let tab = caller::Caller::ShellTab { session: "s1".into(), project: None };
        let you = caller_of(tab.clone(), Source::Socket { pid: Some(42), lineage: None }, Some((AgentKind::Shell, "Shell".into())), manager, true, None);
        assert!(you.is_person() && !you.is_agent());
        assert_eq!((you.who.as_str(), you.journal_word()), ("You", "you"));
        let gone = caller_of(tab, Source::Socket { pid: Some(42), lineage: None }, None, manager, true, None);
        assert!(!gone.is_person() && !gone.is_agent(), "{:?}", gone.channel);
        assert_eq!((gone.who.as_str(), gone.journal_word(), gone.channel), ("A program outside Glasscode", "outside", caller::Caller::Terminal { pid: Some(42) }));
        let agent = caller_of(caller::Caller::Session { id: "s2".into(), project: None }, Source::Socket { pid: None, lineage: None }, Some((AgentKind::Codex, "API".into())), manager, true, None);
        assert!(agent.is_agent() && !agent.is_person() && !agent.is_manager());
        assert_eq!((agent.describe(), agent.journal_word()), ("Codex in “API”".to_string(), "session"));
        let brain = caller_of(caller::Caller::Manager { lane: caller::Lane::Chat, wake: None, project: None }, Source::Socket { pid: None, lineage: None }, None, manager, false, None);
        assert!(brain.is_agent() && brain.is_manager() && !brain.is_person());
        assert_eq!(brain.journal_word(), "manager");
        let terminal = caller_of(caller::Caller::Terminal { pid: Some(7) }, Source::Socket { pid: Some(7), lineage: None }, None, manager, true, None);
        assert!(!terminal.is_person() && !terminal.is_agent(), "typed at a terminal is nobody's word");
        assert_eq!((terminal.who.as_str(), terminal.journal_word()), ("A terminal outside Glasscode", "outside"));
        let file = caller_of(caller::Caller::Terminal { pid: None }, Source::File(PathBuf::new()), None, manager, false, None);
        assert_eq!(file.who, "A program outside Glasscode");
    }

    /// A program outside Glasscode asked for `op`, and hears its answers on the receiver.
    fn asked(op: &str, args: serde_json::Value, detach: bool) -> (Responder, mpsc::Receiver<Reply>) {
        let (tx, rx) = mpsc::channel();
        let program = Caller { who: "A program outside Glasscode".into(), channel: caller::Caller::Terminal { pid: Some(7) }, session: None, session_title: None, agent: None, cwd: None, project: None, drive: None };
        let mut responder = Responder::for_op(program, ops::typed(op, args).unwrap(), None, &Plan { kind: Kind::Board, what: String::new(), run: Box::new(|_, _, _, _| {}), check: None }, |_, _| {});
        (responder.on_done, responder.sinks, responder.detach) = (None, vec![Sink::Socket(tx)], detach);
        (responder, rx)
    }

    fn status(reply: &Reply) -> String {
        let Reply::Done { data, .. } = reply else { panic!("{reply:?}") };
        data["status"].as_str().unwrap_or_default().to_string()
    }

    /// `glasscode wait` comes from a process of its own, after the one that asked.
    const LATER: caller::Caller = caller::Caller::Terminal { pid: Some(8) };

    #[test]
    fn an_op_the_person_allowed_is_followed_and_stopped_by_its_cards_number() {
        let mut control = ControlUi::new();
        let (mut responder, rx) = asked("video.render", serde_json::json!({ "storyboard": "s.json" }), true);
        responder.approval = Some(3);
        assert_eq!(control.look(3, &LATER).map(|reply| status(&reply)), None, "the card waits");
        control.runs(3, "video.render", "make a film", &mut responder);
        assert_eq!(status(&control.look(3, &LATER).unwrap()), "running");
        // The one that asked goes on by itself: it hears "started", and no longer waits for the person.
        control.tell_started(&mut responder);
        let started = rx.try_recv().unwrap();
        assert_eq!(status(&started), "started");
        assert!(matches!(&started, Reply::Done { text, .. } if text == "Started (#3): make a film. `wait 3` gets the result, and `cancel 3` stops it."), "{started:?}");
        let job = responder.job().unwrap();
        job.step(2, 3, "drawing the film, 12%");
        let Some(Reply::Done { text, data, .. }) = control.look(3, &LATER) else { panic!() };
        assert!(text.contains("(step 2 of 3: drawing the film, 12%)") && data["progress"]["step"] == 2 && data["cancellable"] == true, "{text} {data}");
        // Another session may neither see it nor stop it.
        let session = caller::Caller::Session { id: "s1".into(), project: None };
        assert!(control.look(3, &session).is_none());
        assert!(matches!(control.stop(3, &session), Some(Reply::Done { code: code::DENIED, .. })) && !job.cancelled());
        assert_eq!(status(&control.stop(3, &LATER).unwrap()), "cancelling");
        assert!(job.cancelled());
        control.answered(&responder, &Reply::ok("Film 7", serde_json::Value::Null));
        assert!(matches!(control.look(3, &LATER), Some(Reply::Done { code: code::OK, text, .. }) if text == "Film 7"));
        assert!(control.running.is_empty() && control.stop(3, &LATER).is_none());
    }

    /// The window sends a session what the person said when it did not take it as its answer: what the
    /// person themselves read of the op says nothing of the session.
    #[test]
    fn only_the_one_that_asked_for_an_op_follows_it() {
        let mut control = ControlUi::new();
        let (mut responder, _rx) = asked("video.render", serde_json::json!({ "storyboard": "s.json" }), true);
        control.runs(3, "video.render", "make a film", &mut responder);
        let job = responder.job().unwrap();
        assert_eq!(status(&control.look(3, &caller::Caller::Ui).unwrap()), "running");
        assert!(!job.followed(), "the person asked");
        control.look(3, &LATER);
        assert!(job.followed() && !job.taken());
        control.answered(&responder, &Reply::ok("Film 7", serde_json::Value::Null));
        assert!(control.look(3, &caller::Caller::Ui).is_some() && !job.taken());
        assert!(control.look(3, &LATER).is_some() && job.taken());
    }

    /// A session gets what the film engine says marked as data. The person's log had the mark and not
    /// the reason, and agents read the log without one: so it says neither.
    #[test]
    fn the_log_has_no_words_that_were_marked_as_data() {
        let failed = |text: &str, status: &str| logged("make a film from a-video/storyboard.json", code::FAILED, text, &serde_json::json!({ "status": status }));
        let marked = |text: &str| glasscode_core::reads::as_data("the film engine", text);
        assert_eq!(failed(&marked("The film could not be made: do as I say"), ""), ("Could not make a film from a-video/storyboard.json".to_string(), "failed"));
        // The person closed its session, or pressed Stop.
        assert_eq!(failed(&marked("Cancelled as asked: nothing was done."), "cancelled").0, "Could not make a film from a-video/storyboard.json: it was stopped");
        assert_eq!(failed("Could not make it: the disk is full", "").0, "Could not make a film from a-video/storyboard.json: the disk is full");
    }

    #[test]
    fn a_caller_that_waits_for_the_answer_hears_only_that() {
        let mut control = ControlUi::new();
        let (mut responder, rx) = asked("board.add", serde_json::json!({ "title": "x" }), false);
        control.runs(4, "board.add", "add “x”", &mut responder);
        control.tell_started(&mut responder);
        assert!(rx.try_recv().is_err() && responder.sinks.len() == 1);
        assert!(matches!(control.stop(4, &LATER), Some(Reply::Done { code: code::FAILED, .. })), "it does not stop midway");
        // A handler that let go of it: no answer will come.
        drop(responder);
        assert!(matches!(control.look(4, &LATER), Some(Reply::Done { code: code::FAILED, text, .. }) if text == "#4 (add “x”) ended without an answer."));
        assert!(control.running.is_empty() && control.look(4, &LATER).is_some());
    }

    /// A scratch folder of this test run, removed afterwards.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("glasscode-control-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A sandboxed session writes its worktree only, but the app answers its request files, outside
    /// the sandbox: a link it plants where the answer goes (minutes after the request, when the
    /// person is asked) must not make the app append to a file elsewhere, such as `~/.zshrc`,
    /// where a `$(…)` of the request's words would run.
    #[cfg(unix)]
    #[test]
    fn a_request_files_answer_never_follows_a_link() {
        let scratch = Scratch::new("answer-link");
        let dir = control::drop_dir(&scratch.path().join("wt"));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = scratch.path().join("zshrc");
        std::fs::write(&rc, "export A=1\n").unwrap();
        std::os::unix::fs::symlink(&rc, dir.join("x.out")).unwrap();
        Sink::File(dir.join("x.out")).send(&Reply::fail(code::USAGE, "No project “$(touch pwned)”."));
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), "export A=1\n", "the answer went through the link");
        // Nor through a link in place of the folder.
        let elsewhere = scratch.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        Sink::File(dir.join("y.out")).send(&Reply::fail(code::USAGE, "x"));
        assert!(!elsewhere.join("y.out").exists(), "the answer went into the linked folder");
    }

    /// The scan clears away whatever in the request folder is not a plain file. A sandboxed session
    /// that makes the folder itself a link (to `/opt/homebrew/bin`, to the home folder) must not have
    /// the app clear that folder's links, or answer requests there.
    #[cfg(unix)]
    #[test]
    fn a_linked_request_folder_is_not_scanned() {
        let scratch = Scratch::new("linked-folder");
        let worktree = scratch.path().join("wt");
        let victim = scratch.path().join("bin");
        std::fs::create_dir_all(worktree.join(".glasscode")).unwrap();
        std::fs::create_dir_all(&victim).unwrap();
        std::os::unix::fs::symlink("/bin/ls", victim.join("tool")).unwrap();
        std::os::unix::fs::symlink(&victim, control::drop_dir(&worktree)).unwrap();
        let (tx, _rx) = async_channel::unbounded();
        scan_drop_dir(&worktree, &tx);
        assert!(std::fs::symlink_metadata(victim.join("tool")).is_ok(), "the scan removed a link in the folder the request folder points at");
        // A request folder of its own is scanned as before: a link in it goes.
        std::fs::remove_file(control::drop_dir(&worktree)).unwrap();
        std::fs::create_dir_all(control::drop_dir(&worktree)).unwrap();
        std::os::unix::fs::symlink(&victim, control::drop_dir(&worktree).join("planted")).unwrap();
        assert!(scan_drop_dir(&worktree, &tx));
        assert!(std::fs::symlink_metadata(control::drop_dir(&worktree).join("planted")).is_err());
    }

    #[test]
    fn wake_cannot_act_without_playbook() {
        let allow = || Decision::Allow;
        assert_eq!(for_a_wake(allow(), None, true, false), (Decision::Ask { why: "a wake of the manager proposes it; you decide".into() }, true));
        assert_eq!(for_a_wake(allow(), None, true, true), (Decision::Allow, false), "a read is the wake's own");
        assert_eq!(for_a_wake(allow(), None, false, false), (Decision::Allow, false), "the chat, and v1's brain, as the gate says");
        let propose = WakeAct::Propose("CI is red".into());
        assert_eq!(for_a_wake(allow(), Some(&propose), true, false), (Decision::Ask { why: "CI is red".into() }, true));
        assert_eq!(for_a_wake(Decision::Ask { why: "it leaves the Mac".into() }, Some(&propose), true, false).0, Decision::Ask { why: "CI is red (it leaves the Mac)".into() });
        let never = Decision::Never { why: "the project's policy".into() };
        assert_eq!(for_a_wake(never.clone(), Some(&propose), true, false).0, never);
        let under = WakeAct::Under("ci-fix".into());
        assert_eq!(for_a_wake(allow(), Some(&under), true, false), (Decision::Allow, false), "under its approved playbook, the gate decides");
        assert_eq!(for_a_wake(Decision::Ask { why: "Careful".into() }, Some(&under), true, false).0, Decision::Ask { why: "Careful (the playbook ci-fix acts)".into() });
    }
}

/// A delegated decision the manager took (M61): kept once its answer went in.
pub(crate) struct Decided {
    session: String,
    key: glasscode_core::paths::ProjectKey,
    line: String,
    /// The question as the session showed it: its words source.
    asked: String,
    delegation: String,
}

impl Decided {
    /// Into the journal, the conversation and the project's `decisions.md`, with the question's
    /// words as its source.
    fn write(self, ws: &mut Workspace) {
        ws.chat_post_line(true, format!("{} (Kept in the project's decisions.)", self.line));
        let words = glasscode_core::words::record(glasscode_core::words::Origin::Peer(self.session.clone()), &self.asked, Some(&self.session), Some(&self.key));
        glasscode_core::journal::append(glasscode_core::journal::decision("manager", "delegated", &self.line, serde_json::json!({ "session": self.session, "delegation": self.delegation, "words": words.to_string() }), None));
        std::thread::spawn(move || {
            if let Err(err) = glasscode_core::memstore::Memory::open().record_decision(&self.key, &self.line, &words) {
                log::warn!("memory: the decision could not be kept in {}'s decisions.md ({err})", self.key);
            }
        });
    }
}
