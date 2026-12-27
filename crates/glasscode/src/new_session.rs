//! The New session dialog: what it keeps, what its main button says and when it can act, and how a
//! session starts from it. Its look is in `new_session_ui.rs`, and what it asks git and GitHub in
//! `session_start.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{App, ClickEvent, Context, Entity, KeyDownEvent, ScrollHandle, Window, prelude::*};
use glasscode_core::agents;
use glasscode_core::git::{self, Branch, FreshBase};
use glasscode_core::github::{PrHit, repo_of_pr_url};
use glasscode_core::history::{self, PastConversation};
use glasscode_core::model::{AgentKind, Project, Session, SessionView, new_id, now};
use glasscode_core::remote::{CreateSession, StartFrom};

use crate::dialogs::Modal;
use crate::new_session_ui as look;
use crate::text_input::{InputEvent, TextInput};
use crate::workspace::Workspace;

/// Where the work of a new session starts: the tabs of "Create from".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    /// A new branch.
    #[default]
    New,
    PullRequest,
    /// A branch that exists, in a worktree of its own. On this computer only.
    Branch,
    /// A folder that is checked out already.
    Worktree,
}

/// What is picked in the dialog, without what is typed.
#[derive(Clone, Debug)]
pub struct Choice {
    pub from: From,
    /// What a new branch starts from; none: the default branch, fetched first.
    pub base: Option<String>,
    pub pull_request: Option<PrHit>,
    pub branch: Option<Branch>,
    pub worktree: Option<PathBuf>,
    /// The conversation to carry on with instead of a new one.
    pub conversation: Option<PastConversation>,
    pub agent: AgentKind,
    pub account: Option<String>,
    /// One of the names the agent's own CLI has for its models ([`aliases`]).
    pub alias: Option<&'static str>,
    pub mode: Option<&'static str>,
    pub view: SessionView,
}

impl Choice {
    /// Another agent has its own accounts, models and modes.
    pub fn set_agent(&mut self, agent: AgentKind, account: Option<String>) {
        self.agent = agent;
        self.account = account;
        self.alias = None;
        self.mode = None;
        self.conversation = None;
    }

    /// Nothing of another project is picked any more.
    fn another_project(&mut self) {
        self.base = None;
        self.pull_request = None;
        self.branch = None;
        self.worktree = None;
        self.conversation = None;
    }

    /// "Create more": what would start the same work twice is not picked any more. A worktree is:
    /// it can have several sessions, though a conversation only one.
    fn after_start(&mut self) {
        self.pull_request = None;
        self.branch = None;
        self.conversation = None;
    }

    fn picked(&self) -> bool {
        match self.from {
            From::New => true,
            From::PullRequest => self.pull_request.is_some(),
            From::Branch => self.branch.is_some(),
            From::Worktree => self.worktree.is_some(),
        }
    }

    /// The mode it starts in. A Claude conversation that is carried on keeps its own.
    pub fn mode_applies(&self) -> bool {
        self.agent.uses_accounts() && !(self.agent == AgentKind::Claude && self.conversation.is_some())
    }
}

/// What is typed in the dialog.
#[derive(Clone, Debug, Default)]
pub struct Words {
    pub branch: String,
    pub name: String,
    /// The local branch for a fork's pull request.
    pub fork_branch: String,
    pub model: String,
}

/// A start that did not work, or a question to GitHub: in words, and as git or `gh` said it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub words: String,
    pub raw: String,
}

pub struct NewSessionForm {
    /// Which form this is: a start that ends after its dialog closed leaves the next one alone.
    pub token: u64,
    /// Of this computer, or once `aimed` of the server. Empty: the server has no copy of it.
    pub project_id: String,
    /// The project on this computer, to come back to from the server.
    here: String,
    pub on_server: bool,
    /// `project_id` is one of the server's. Not yet, while the server is offline.
    pub aimed: bool,
    /// A folder without git: sessions work in the folder itself.
    pub plain: bool,
    pub choice: Choice,
    pub busy: bool,
    pub problem: Option<Problem>,
    /// What git or GitHub said is shown too.
    pub details: bool,

    pub branch: Entity<TextInput>,
    /// The name of a new branch when none is typed.
    pub generated: String,
    /// The default branch as it was fetched when the dialog opened (this computer), and of which
    /// folder.
    pub fresh: Option<FreshBase>,
    pub fresh_for: Option<PathBuf>,
    /// The branches of the project (none while git lists them), and of which folder.
    pub branches: Option<Result<Vec<Branch>, String>>,
    pub branches_for: Option<PathBuf>,

    pub pr_query: Entity<TextInput>,
    /// What the search found (none while looking), those that ask for the person's review apart.
    pub pr_hits: Option<Vec<PrHit>>,
    pub pr_asked: Vec<PrHit>,
    pub pr_problem: Option<Problem>,
    /// What `pr_hits` was searched for: the project and the words.
    pub pr_searched: Option<String>,
    /// A link to this pull request was put in: it is picked as soon as it is found.
    pub pr_wanted: Option<u64>,
    /// The link is of another repository than the project's.
    pub pr_elsewhere: Option<PrLink>,

    /// Earlier conversations of the picked worktree and agent (none while looking), and what they
    /// were read for.
    pub history: Option<Vec<PastConversation>>,
    pub history_key: Option<(AgentKind, PathBuf)>,

    pub name: Entity<TextInput>,
    pub fork_branch: Entity<TextInput>,
    pub other_model: Entity<TextInput>,
    pub project_query: Entity<TextInput>,
    pub base_query: Entity<TextInput>,
    pub branch_query: Entity<TextInput>,
    pub worktree_query: Entity<TextInput>,

    /// The row that Enter picks, in the open list or else in the list of the tab.
    pub lit: usize,
    pub list_scroll: ScrollHandle,
    pub tab_scroll: ScrollHandle,

    pub advanced: bool,
    pub commands: bool,
    /// The dialog stays for the next session, and this one starts behind it.
    pub more: bool,
    /// The last session that "Create more" started.
    pub started: Option<String>,
}

/// The names of the lists that open in the dialog (`Keeps::list`).
pub const PROJECTS: &str = "ns-projects";
pub const RUN_ON: &str = "ns-run-on";
pub const BASE: &str = "ns-base";
pub const AGENT: &str = "ns-agent";
pub const CONVERSATIONS: &str = "ns-conversations";
pub const MODES: &str = "ns-modes";
pub const GITHUB: &str = "ns-github";

/// What a control of the dialog does.
#[derive(Clone, Debug)]
pub enum Do {
    /// Opens or shuts one of the lists.
    List(&'static str),
    Tab(From),
    Project(String),
    AddProject,
    ManageProjects,
    Here,
    Server,
    ManageServers,
    Base(Option<String>),
    PullRequest(PrHit),
    SearchAgain,
    Branch(Branch),
    Worktree(PathBuf),
    /// What the tab has picked goes, and its list comes back.
    Unpick,
    Conversation(Option<PastConversation>),
    /// A conversation that is open in a tab: two terminals on one would write over each other.
    OpenSession { id: String, on_server: bool },
    Agent(AgentKind),
    Account(String),
    AddAccount,
    /// The CLI's own name for a model; none: whatever the CLI starts with.
    Model(Option<&'static str>),
    View(SessionView),
    Mode(Option<&'static str>),
    GitHub(String),
    SetUpGit,
    Advanced,
    Commands,
    Details,
    More,
}

/// The CLI's own names for its models, in words and as it takes them: each always means the newest
/// one of that kind.
pub fn aliases(agent: AgentKind) -> &'static [(&'static str, &'static str)] {
    if agent == AgentKind::Claude { &[("Opus", "opus"), ("Sonnet", "sonnet"), ("Haiku", "haiku")] } else { &[] }
}

/// The modes that an agent can start in besides its own default, in words and as a session keeps
/// them.
pub fn modes(agent: AgentKind) -> &'static [(&'static str, &'static str)] {
    match agent {
        AgentKind::Claude => &[("Plan first", "plan"), ("Accept edits", "acceptEdits"), ("Auto", "auto"), ("Never ask", "bypassPermissions")],
        AgentKind::Codex => &[("Full auto", "full-auto"), ("Read only", "read-only")],
        AgentKind::Shell => &[],
    }
}

// ----- what is typed -----------------------------------------------------------------------

/// A pull request that was typed or put in as `#123` or as a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrLink {
    /// `owner/name`, of a link.
    pub repo: Option<String>,
    pub number: u64,
}

pub fn pull_request_in(text: &str) -> Option<PrLink> {
    let text = text.trim();
    let number = |digits: &str| digits.parse().ok().filter(|n| *n > 0);
    if let Some(digits) = text.strip_prefix('#') {
        return Some(PrLink { repo: None, number: number(digits)? });
    }
    let (_, after) = text.split_once("/pull/")?;
    let digits = after.split(['/', '?', '#']).next()?;
    Some(PrLink { repo: Some(repo_of_pr_url(text)?), number: number(digits)? })
}

/// What was typed as the name of a branch, as git takes it.
pub fn branch_name(typed: &str) -> String {
    typed.trim().replace(' ', "-")
}

/// Whether git takes `name` for a branch (`git check-ref-format`).
fn valid_branch(name: &str) -> bool {
    let bad = |c: char| c.is_control() || " ~^:?*[\\".contains(c);
    !name.starts_with(['-', '/']) && !name.ends_with(['/', '.']) && name != "@" && !name.contains("..") && !name.contains("//") && !name.contains("@{") && !name.contains(bad) && name.split('/').all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// What the name in the field of a new branch means in this project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    New,
    /// It is here already: the session opens it as it is.
    Here,
    /// It is on `origin` only: the same.
    OnOrigin,
    /// It is checked out there, and git has it in one place only.
    Taken(PathBuf),
    /// Git takes no such name.
    Bad,
}

pub fn named(typed: &str, branches: &[Branch]) -> Named {
    let name = branch_name(typed);
    if name.is_empty() {
        return Named::New;
    }
    if !valid_branch(&name) {
        return Named::Bad;
    }
    match branches.iter().find(|b| b.name == name) {
        Some(Branch { worktree: Some(path), .. }) => Named::Taken(path.clone()),
        Some(Branch { local: true, .. }) => Named::Here,
        Some(_) => Named::OnOrigin,
        None => Named::New,
    }
}

// ----- the main button ---------------------------------------------------------------------

/// Whether the place to run on can start something now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Ready,
    Connecting,
    Offline,
}

/// What the main button says, and whether it can act: why not, when it cannot.
pub fn main_label(choice: &Choice, busy: bool, reach: Reach, project: bool, named: &Named) -> (&'static str, bool) {
    let wants = match choice.from {
        _ if busy => "Creating…",
        _ if reach == Reach::Offline => "Server offline",
        _ if reach == Reach::Connecting => "Connecting…",
        _ if !project => "Pick a project",
        From::PullRequest if !choice.picked() => "Pick a pull request",
        From::Branch if !choice.picked() => "Pick a branch",
        From::Worktree if !choice.picked() => "Pick a worktree",
        From::New if *named == Named::Bad => "Check the branch name",
        From::New if matches!(named, Named::Taken(_)) => "Branch in use",
        _ if choice.agent.uses_accounts() && choice.account.is_none() => "Add an account",
        _ => return ("Create", true),
    };
    (wants, false)
}

// ----- the projects ------------------------------------------------------------------------

/// How many projects the list has under "Recent".
const RECENT: usize = 4;

/// The projects that had a new session last, the newest first, and the others by name.
pub fn recent_first<'a>(projects: &[&'a Project], sessions: &[Session]) -> (Vec<&'a Project>, Vec<&'a Project>) {
    let last = |project: &Project| sessions.iter().filter(|s| s.project_id == project.id).map(|s| s.created_at).max();
    let mut used: Vec<(u64, &Project)> = projects.iter().filter_map(|p| Some((last(p)?, *p))).collect();
    used.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let recent: Vec<&Project> = used.into_iter().map(|(_, p)| p).take(RECENT).collect();
    let mut others: Vec<&Project> = projects.iter().copied().filter(|p| !recent.iter().any(|r| r.id == p.id)).collect();
    others.sort_by_key(|p| p.name.to_lowercase());
    (recent, others)
}

/// How well a project's name fits what was typed, the best first: Enter takes the first row, which
/// must not be a project that has the words only in its repository.
pub fn name_rank(name: &str, typed: &str) -> u8 {
    let (name, typed) = (name.to_lowercase(), typed.trim().to_lowercase());
    match name.find(&typed) {
        _ if name == typed => 0,
        Some(0) => 1,
        Some(_) => 2,
        None => 3,
    }
}

// ----- what went wrong, in words -----------------------------------------------------------

/// What was tried when something went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tried {
    PullRequest,
    Worktree,
    Session,
    /// The list of pull requests.
    Search,
}

/// What git, `gh` and Glasscode say when a start fails, and what it means. The first that fits.
const MEANS: &[(&[&str], &str)] = &[
    (&["already checked out", "already used by worktree"], "This branch is checked out in another worktree. Pick it under Worktree, or name another branch."),
    (&["a branch named"], "There is a branch with this name already. Name another one."),
    (&["not a valid branch name", "not a valid ref", "branch name is empty"], "Git does not take this name for a branch."),
    (&["there is no branch", "invalid reference", "not a valid object name", "unknown revision"], "The branch is not there any more. Pick another one."),
    (&["gh) is not installed"], "Pull requests need the GitHub CLI (gh), and it is not installed."),
    (&["gh auth login", "not logged in", "bad credentials", "http 401"], "GitHub is not signed in. Add an account in Settings under Accounts."),
    (&["rate limit"], "GitHub wants a pause. Try again in a few minutes."),
    (&["no github repository"], "This project is not on GitHub, so it has no pull requests."),
    (&["could not resolve to a repository", "http 404", "repository not found"], "This GitHub account cannot see the repository."),
    (&["permission denied", "authentication failed", "could not read username", "http 403"], "Git may not read this repository. Check the project's GitHub account."),
    (&["could not resolve host", "unable to access", "error connecting", "did not answer", "timed out", "connection refused", "network is unreachable"], "GitHub does not answer. Check the connection and try again."),
    (&["couldn't find remote ref", "has no head"], "The code of this pull request is not on GitHub any more."),
    (&["could not copy the conversation"], "The conversation could not be copied to this account."),
    (&["no space left", "not enough space"], "The disk is full."),
    (&["file name too long", "filename too long"], "The branch name is too long for a folder. Name a shorter one."),
    (&["already exists"], "The folder for this branch is there already. Name another branch."),
    (&["is a link or a junction", "is not a folder", "leads outside", "is not a plain folder", "is not below", "leaves "], "The folder for worktrees leads somewhere else, so nothing was made."),
];

/// `raw` in words that say what to do next.
pub fn problem(tried: Tried, raw: &str) -> Problem {
    let low = raw.to_lowercase();
    let known = MEANS.iter().find(|(said, _)| said.iter().any(|said| low.contains(said))).map(|(_, words)| *words);
    let words = known.unwrap_or(match tried {
        Tried::PullRequest => "The pull request could not be checked out.",
        Tried::Worktree => "The worktree could not be made.",
        Tried::Session => "The session could not start.",
        Tried::Search => "GitHub could not be asked for the pull requests.",
    });
    Problem { words: words.into(), raw: raw.trim().into() }
}

/// The same for a start on the server `name`: what its Glasscode says, then what git there says.
pub fn server_problem(tried: Tried, name: &str, raw: &str) -> Problem {
    let low = raw.to_lowercase();
    let own = if low.contains("account on the server first") {
        Some(format!("{name} has no account for this agent yet. Add one under Run on, Manage servers."))
    } else if low.contains("does not exist on the server") {
        Some(format!("This worktree is not on {name} any more. Pick another one."))
    } else if low.contains("no project") {
        Some(format!("This project is not on {name} any more. Pick another one."))
    } else if low.contains("this worktree is") || low.contains("this worktree runs") {
        Some("This worktree runs on another computer. Move it here first, or pick another one.".into())
    } else if low.contains("connection lost") || low.contains("not connected") || low.contains("connection closed") {
        Some(format!("{name} does not answer. Connect to it and try again."))
    } else {
        None
    };
    let plain = problem(tried, raw);
    Problem { words: own.unwrap_or(plain.words), raw: plain.raw }
}

// ----- what is asked for -------------------------------------------------------------------

/// Where the session's folder comes from.
#[derive(Clone, Debug)]
enum Place {
    New { branch: String, base: Option<String> },
    PullRequest { hit: PrHit, branch: Option<String> },
    Branch(String),
    Folder(PathBuf),
}

/// The session that the form asks for, read once: what is changed after that is for the next one.
#[derive(Clone, Debug)]
struct Order {
    project_id: String,
    place: Place,
    agent: AgentKind,
    account: Option<String>,
    name: Option<String>,
    model: Option<String>,
    mode: Option<String>,
    conversation: Option<PastConversation>,
    view: SessionView,
}

impl Order {
    /// None while something has to be picked.
    fn of(project_id: &str, choice: &Choice, words: &Words, generated: &str) -> Option<Order> {
        let filled = |text: &str| Some(text.trim().to_string()).filter(|t| !t.is_empty());
        let place = match choice.from {
            From::New => Place::New { branch: filled(&branch_name(&words.branch)).unwrap_or_else(|| generated.to_string()), base: choice.base.clone() },
            From::PullRequest => {
                let hit = choice.pull_request.clone()?;
                // The branch of a pull request in the repository itself is where a push goes.
                let branch = filled(&branch_name(&words.fork_branch)).filter(|_| !hit.same_repo);
                Place::PullRequest { hit, branch }
            }
            From::Branch => Place::Branch(choice.branch.as_ref()?.name.clone()),
            From::Worktree => Place::Folder(choice.worktree.clone()?),
        };
        let agent = choice.agent;
        let own = agent.uses_accounts();
        Some(Order {
            project_id: project_id.to_string(),
            conversation: choice.conversation.clone().filter(|_| matches!(place, Place::Folder(_))),
            place,
            agent,
            account: choice.account.clone().filter(|_| own),
            name: filled(&words.name),
            model: filled(&words.model).or_else(|| choice.alias.map(str::to_string)).filter(|_| own),
            mode: choice.mode.filter(|_| choice.mode_applies()).map(str::to_string),
            view: choice.view,
        })
    }

    fn tried(&self) -> Tried {
        match self.place {
            Place::PullRequest { .. } => Tried::PullRequest,
            Place::New { .. } | Place::Branch(_) => Tried::Worktree,
            Place::Folder(_) => Tried::Session,
        }
    }

    /// For the server, which makes the worktree there.
    fn for_server(&self) -> CreateSession {
        let (worktree, new_branch, start) = match &self.place {
            Place::New { branch, .. } => (None, Some(branch.clone()), Some(StartFrom::Main)),
            Place::PullRequest { hit, .. } => (None, None, Some(StartFrom::PullRequest { number: hit.number, head: hit.head.clone(), same_repo: hit.same_repo })),
            Place::Branch(branch) => (None, Some(branch.clone()), None),
            Place::Folder(path) => (Some(path.clone()), None, None),
        };
        let title = match &self.place {
            Place::PullRequest { hit, .. } => Some(hit.title.chars().take(60).collect()),
            _ => self.conversation.as_ref().map(|c| c.title.chars().take(48).collect()),
        };
        CreateSession {
            project_id: self.project_id.clone(),
            worktree,
            new_branch,
            agent: self.agent,
            account_id: self.account.clone(),
            title: self.name.clone().or(title),
            resume: self.conversation.as_ref().map(|c| c.id.clone()),
            initial_prompt: None,
            start,
            review: None,
            review_files: Default::default(),
            model: self.model.clone(),
            mode: self.mode.clone(),
            held: None,
        }
    }

    /// For this computer, once its folder is there.
    fn session(&self, id: String, folder: PathBuf, branch: String, lineage: String) -> Session {
        let title = match (&self.name, &self.place, &self.conversation) {
            (Some(name), ..) => name.clone(),
            (None, Place::PullRequest { hit, .. }, _) => hit.title.chars().take(60).collect(),
            (None, _, Some(conversation)) => conversation.title.chars().take(48).collect(),
            _ if branch.is_empty() => format!("{} · {}", self.agent.name(), look::folder_name(&folder)),
            _ => format!("{} · {branch}", self.agent.name()),
        };
        Session {
            id,
            project_id: self.project_id.clone(),
            worktree: folder,
            branch,
            title,
            agent: self.agent,
            account_id: self.account.clone(),
            agent_session_id: self.conversation.as_ref().map(|c| c.id.clone()).or_else(|| Workspace::new_session_id_for(self.agent)),
            transcript_path: None,
            lineage: vec![lineage],
            initial_prompt: None,
            team_task: None,
            model: self.model.clone(),
            mode: self.mode.clone(),
            review: None,
            film: None,
            created_at: now(),
        }
    }
}

/// The folder of a new session, and what the person should know of how it came to be.
struct Made {
    folder: PathBuf,
    branch: String,
    note: Option<String>,
    /// Of a pull request: how its author stands to the repository.
    association: Option<String>,
}

/// Makes the folder: git and GitHub, off the UI thread.
fn make(place: &Place, root: &Path, project: &str, fetch: bool, env: &std::collections::HashMap<String, String>) -> anyhow::Result<Made> {
    let offline = |base: &str| Some(format!("Could not fetch origin (offline?); the branch starts from {base} as it is on {}.", crate::platform::this_computer()));
    let made = |folder: PathBuf, branch: String, note: Option<String>| Made { folder, branch, note, association: None };
    Ok(match place {
        Place::New { branch, base } => {
            if git::branch_exists(root, branch) || git::commit_time(root, &format!("refs/remotes/origin/{branch}")).is_some() {
                return Ok(made(git::open_branch(root, project, branch)?, branch.clone(), None));
            }
            let (base, fetched) = match base {
                // A branch that is on this computer only is as new as it gets.
                Some(base) => (base.clone(), !fetch || base.strip_prefix("origin/").is_none_or(|name| git::fetch_branch(root, name))),
                None => {
                    let fresh = git::start_base(root, fetch);
                    (fresh.base, !fetch || fresh.fetched)
                }
            };
            let folder = git::add_worktree(root, project, branch, &base)?;
            made(folder, branch.clone(), if fetched { None } else { offline(&base) })
        }
        Place::PullRequest { hit, branch } => {
            let own = format!("pr/{}", hit.number);
            let known = git::branch_exists(root, &own);
            if let Some(name) = branch.as_ref().filter(|name| git::branch_exists(root, name)) {
                anyhow::bail!("a branch named '{name}' already exists");
            }
            let checkout = git::checkout_pr_branch(root, project, hit.number, &hit.head, hit.same_repo)?;
            let mut name = checkout.branch;
            // Only a branch that was made just now takes another name: one from before may have
            // work, and a session that knows it by its name.
            if let Some(wanted) = branch.as_ref().filter(|_| !known && name == own) {
                git::rename_branch(&checkout.path, &name, wanted)?;
                name = wanted.clone();
            }
            // Its author's association decides whether the session is quarantined (D27).
            let association = repo_of_pr_url(&hit.url).and_then(|repo| glasscode_core::github_api::pr_association(&repo, hit.number, env));
            Made { association, ..made(checkout.path, name, Some(checkout.note)) }
        }
        Place::Branch(branch) => made(git::open_branch(root, project, branch)?, branch.clone(), None),
        Place::Folder(folder) => {
            let branch = if git::repo_root(folder).is_ok() { git::current_branch(folder) } else { String::new() };
            made(folder.clone(), branch, None)
        }
    })
}

// ----- the form ----------------------------------------------------------------------------

fn generated_name() -> String {
    format!("glasscode/session-{}", &new_id()[..4])
}

/// The words in the empty field of a new branch.
fn branch_hint(generated: &str) -> String {
    format!("{generated}, or type a name, #123 or a pull request link")
}

/// The fields whose words change more than themselves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Typed {
    Branch,
    PullRequest,
    Model,
    /// A search in a list.
    Search,
    Nothing,
}

impl NewSessionForm {
    pub fn new(ws: &Workspace, project_id: String, worktree: Option<PathBuf>, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        static FORMS: AtomicU64 = AtomicU64::new(1);
        let generated = generated_name();
        let mut field = |hint: String, mono: bool, typed: Typed| {
            let input = cx.new(|cx| {
                let input = TextInput::new(hint, cx).slim();
                if mono { input.mono() } else { input }
            });
            cx.subscribe_in(&input, window, move |this: &mut Workspace, _, event, window, cx| match event {
                InputEvent::Submit => this.new_session_enter(window, cx),
                // Esc closes the list or the dialog before the field feels it (`Workspace::escape`).
                InputEvent::Cancel => {}
                InputEvent::Changed => this.new_session_typed(typed, window, cx),
            })
            .detach();
            input
        };
        let branch = field(branch_hint(&generated), false, Typed::Branch);
        let pr_query = field("Number, title, branch or author".into(), false, Typed::PullRequest);
        let other_model = field("Other model".into(), false, Typed::Model);
        let name = field("From the branch or pull request".into(), false, Typed::Nothing);
        let fork_branch = field("Branch name".into(), true, Typed::Nothing);
        let project_query = field("Find a project".into(), false, Typed::Search);
        let base_query = field("Find a branch".into(), false, Typed::Search);
        let branch_query = field("Find a branch".into(), false, Typed::Search);
        let worktree_query = field("Find a worktree".into(), false, Typed::Search);

        // The project's own default agent (its .glasscode/settings.json), else Claude.
        let agent = ws.default_agent(&project_id, false).0;
        let account = ws.state.default_account(agent).map(|a| a.id.clone());
        let mut form = NewSessionForm {
            token: FORMS.fetch_add(1, Ordering::Relaxed),
            here: project_id.clone(),
            project_id,
            on_server: false,
            aimed: false,
            plain: false,
            choice: Choice {
                from: if worktree.is_some() { From::Worktree } else { From::New },
                base: None,
                pull_request: None,
                branch: None,
                worktree,
                conversation: None,
                agent,
                account,
                alias: None,
                mode: None,
                view: ws.state.appearance.session_view,
            },
            busy: false,
            problem: None,
            details: false,
            branch,
            generated,
            fresh: None,
            fresh_for: None,
            branches: None,
            branches_for: None,
            pr_query,
            pr_hits: None,
            pr_asked: Vec::new(),
            pr_problem: None,
            pr_searched: None,
            pr_wanted: None,
            pr_elsewhere: None,
            history: None,
            history_key: None,
            name,
            fork_branch,
            other_model,
            project_query,
            base_query,
            branch_query,
            worktree_query,
            lit: 0,
            list_scroll: ScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            advanced: false,
            commands: false,
            more: false,
            started: None,
        };
        form.look_for_git(ws);
        // Where the person last chose to run: the server, when it is connected and the project is
        // there too. Not with a worktree picked here (it is on this computer), and not in a folder
        // without git.
        let wants_server = form.choice.worktree.is_none() && ws.state.prefs.starts_on_server(ws.server.connected());
        if wants_server && server_counterpart(ws, &form.project_id).is_some() {
            form.aim_at_server(ws);
        }
        form
    }

    /// Whether the project's folder has git. Without it the session works in the folder.
    fn look_for_git(&mut self, ws: &Workspace) {
        let was = std::mem::replace(&mut self.plain, !self.on_server && !self.project_id.is_empty() && !ws.is_git_project(&self.project_id));
        if self.plain {
            self.choice.from = From::Worktree;
            self.choice.worktree = ws.state.project(&self.project_id).map(|p| p.root.clone());
        } else if was {
            self.choice.from = From::New;
            self.choice.worktree = None;
        }
    }

    /// Another project, of the computer that is picked.
    fn set_project(&mut self, ws: &Workspace, project_id: String) {
        if self.project_id == project_id {
            return;
        }
        if !self.on_server {
            self.here = project_id.clone();
        }
        self.project_id = project_id;
        self.choice.another_project();
        self.forget_project();
        self.look_for_git(ws);
    }

    /// The rows are others now: the first one has the light, and is in view.
    fn light_first(&mut self) {
        self.lit = 0;
        self.list_scroll.set_offset(Default::default());
        self.tab_scroll.set_offset(Default::default());
    }

    /// What was read of the project before is not this one's.
    fn forget_project(&mut self) {
        self.light_first();
        self.fresh = None;
        self.fresh_for = None;
        self.branches = None;
        self.branches_for = None;
        self.pr_hits = None;
        self.pr_asked = Vec::new();
        self.pr_problem = None;
        self.pr_searched = None;
        self.pr_elsewhere = None;
        self.problem = None;
    }

    /// It runs on the server now: the server's copy of the project, and its account. While the
    /// server is offline the form stays as it is ([`Workspace::new_session_server_came`]).
    pub fn aim_at_server(&mut self, ws: &Workspace) {
        self.on_server = true;
        self.plain = false;
        if self.choice.from == From::Branch {
            self.choice.from = From::New;
        }
        self.choice.another_project();
        self.forget_project();
        self.aimed = ws.server.connected() && ws.server.state.is_some();
        if self.aimed {
            self.project_id = server_counterpart(ws, &self.here).unwrap_or_default();
            self.choice.account = server_account(ws, self.choice.agent);
        }
    }

    /// Back to this computer, with the project it had.
    fn aim_here(&mut self, ws: &Workspace) {
        self.on_server = false;
        self.aimed = false;
        self.project_id = self.here.clone();
        self.choice.another_project();
        self.forget_project();
        self.choice.account = ws.state.default_account(self.choice.agent).map(|a| a.id.clone());
        self.look_for_git(ws);
    }

    /// A worktree on the server, from its row in the sidebar.
    pub fn on_server_in(&mut self, ws: &Workspace, project_id: String, worktree: Option<PathBuf>) {
        self.aim_at_server(ws);
        self.project_id = project_id;
        if worktree.is_some() {
            self.choice.from = From::Worktree;
            self.choice.worktree = worktree;
        }
    }

    pub fn words(&self, cx: &gpui::App) -> Words {
        let text = |input: &Entity<TextInput>| input.read(cx).text();
        Words { branch: text(&self.branch), name: text(&self.name), fork_branch: text(&self.fork_branch), model: text(&self.other_model) }
    }

    fn inputs(&self) -> [&Entity<TextInput>; 9] {
        [&self.branch, &self.pr_query, &self.name, &self.fork_branch, &self.other_model, &self.project_query, &self.base_query, &self.branch_query, &self.worktree_query]
    }

    /// Words of the person's own are in it, also where they do not show now.
    pub fn typed(&self, cx: &gpui::App) -> bool {
        self.inputs().iter().any(|input| input.read(cx).touched())
    }

    /// The branches that git listed, as far as it has.
    pub fn known_branches(&self) -> &[Branch] {
        match &self.branches {
            Some(Ok(list)) if !self.on_server => list,
            _ => &[],
        }
    }

    pub fn named(&self, cx: &gpui::App) -> Named {
        named(&self.branch.read(cx).text(), self.known_branches())
    }

    /// The field of the tab, while it shows one.
    pub fn tab_input(&self) -> Option<&Entity<TextInput>> {
        match self.choice.from {
            From::New => Some(&self.branch),
            _ if self.plain || self.choice.picked() => None,
            From::PullRequest => Some(&self.pr_query),
            From::Branch => Some(&self.branch_query),
            From::Worktree => Some(&self.worktree_query),
        }
    }

    /// The pull request picked is a fork's: its local branch is ours to name.
    pub fn names_fork(&self) -> bool {
        self.choice.from == From::PullRequest && !self.on_server && self.choice.pull_request.as_ref().is_some_and(|hit| !hit.same_repo)
    }

    /// The text fields that show, from the top: those of the open list alone while one is open.
    pub fn fields(&self, list: Option<&'static str>) -> Vec<Entity<TextInput>> {
        let own = match list {
            Some(PROJECTS) => Some(&self.project_query),
            Some(BASE) => Some(&self.base_query),
            Some(AGENT) if self.choice.agent.uses_accounts() => Some(&self.other_model),
            Some(_) => None,
            None => {
                let advanced = [Some(&self.name), self.names_fork().then_some(&self.fork_branch)].into_iter().flatten().filter(|_| self.advanced);
                return self.tab_input().into_iter().chain(advanced).cloned().collect();
            }
        };
        own.into_iter().cloned().collect()
    }
}

/// The server's copy of a project here: the one at the same place under home, else the same name
/// and folder (as the moves find it).
pub fn server_counterpart(ws: &Workspace, project_id: &str) -> Option<String> {
    let server = ws.server.state.as_ref()?;
    let here = ws.state.project(project_id)?;
    let server_home = ws.server.client.as_ref()?.hello.home.clone();
    let root = glasscode_core::sync::map_path(&here.root, &glasscode_core::paths::home(), &server_home, &here.name, None);
    let found = server.projects.iter().find(|p| p.root == root).or_else(|| server.projects.iter().find(|p| p.name == here.name && p.root.file_name() == here.root.file_name()))?;
    Some(found.id.clone())
}

/// The server's default account of an agent, else the first it has.
fn server_account(ws: &Workspace, agent: AgentKind) -> Option<String> {
    let server = ws.server.state.as_ref()?;
    server.defaults.for_agent(agent).cloned().or_else(|| server.accounts.iter().find(|a| a.agent == agent).map(|a| a.id.clone()))
}

// ----- the dialog in the window ------------------------------------------------------------

impl Workspace {
    pub(crate) fn new_session(&self) -> Option<&NewSessionForm> {
        match &self.modal {
            Some(Modal::NewSession(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn with_new_session(&mut self, change: impl FnOnce(&mut NewSessionForm)) {
        if let Some(Modal::NewSession(form)) = self.modal.as_mut() {
            change(form);
        }
    }

    /// As [`Workspace::with_new_session`], for what needs the rest of the window's state too.
    fn change_new_session(&mut self, change: impl FnOnce(&Workspace, &mut NewSessionForm)) {
        if let Some(Modal::NewSession(mut form)) = self.modal.take() {
            change(self, &mut form);
            self.modal = Some(Modal::NewSession(form));
        }
    }

    /// Show `form`, with the keyboard in its first field.
    pub(crate) fn show_new_session(&mut self, form: NewSessionForm, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(Modal::NewSession(form), cx);
        self.new_session_home(window, cx);
        self.new_session_look(cx);
    }

    /// Ask git, GitHub and the agent's folder for what the form shows now and has not asked for.
    pub(crate) fn new_session_look(&mut self, cx: &mut Context<Self>) {
        self.new_session_fetch_base(cx);
        self.new_session_list_branches(cx);
        self.load_resume_list(cx);
        if self.new_session().is_some_and(|form| form.choice.from == From::PullRequest) {
            self.pr_search_now(cx);
        }
        cx.notify();
    }

    /// The keyboard goes to the field of the tab, or to the dialog when it has none.
    fn new_session_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.new_session().and_then(|form| form.tab_input()).cloned() {
            Some(input) => crate::text_input::focus(&input, window, cx),
            None => window.focus(&self.dialog.focus, cx),
        }
    }

    /// Whether the place that is picked can start something now.
    pub(crate) fn new_session_reach(&self, form: &NewSessionForm) -> Reach {
        match self.server.status {
            _ if !form.on_server || (form.aimed && self.server.connected()) => Reach::Ready,
            crate::server_ui::ServerStatus::Connecting | crate::server_ui::ServerStatus::Connected => Reach::Connecting,
            _ => Reach::Offline,
        }
    }

    /// The server sent its projects: a form that waited for them has them now.
    pub(crate) fn new_session_server_came(&mut self, cx: &mut Context<Self>) {
        if self.new_session().is_some_and(|form| form.on_server && !form.aimed && !form.busy) && self.server.connected() {
            self.change_new_session(|ws, form| form.aim_at_server(ws));
            self.new_session_look(cx);
        }
    }

    /// The Server dialog, and back to this form when it closes ([`Workspace::close_modal`]).
    fn new_session_to_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewSession(form)) = self.modal.take() else { return };
        self.open_server_dialog(window, cx);
        self.new_session_waits = Some(form);
    }

    /// The Server dialog closed, and the form it was opened from comes back.
    pub(crate) fn new_session_returns(&mut self, mut form: NewSessionForm, window: &mut Window, cx: &mut Context<Self>) {
        if form.on_server && self.server.connected() {
            let choice = form.choice.clone();
            form.aim_at_server(self);
            form.choice = Choice { account: form.choice.account.take(), from: form.choice.from, ..choice };
            form.choice.another_project();
        }
        self.show_new_session(form, window, cx);
    }

    /// A project that was added: the open form takes it, with all else in it; else a form opens.
    pub(crate) fn new_session_for(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_session().is_none_or(|form| form.busy) {
            self.open_new_session(Some(project_id), None, window, cx);
            return;
        }
        self.change_new_session(|ws, form| {
            if form.on_server {
                form.aim_here(ws);
            }
            form.set_project(ws, project_id);
        });
        self.new_session_home(window, cx);
        self.new_session_look(cx);
    }

    /// Git was set up in the folder of `project_id`.
    pub(crate) fn new_session_has_git(&mut self, project_id: &str, cx: &mut Context<Self>) {
        if self.new_session().is_some_and(|form| form.plain && form.project_id == project_id) {
            self.change_new_session(|ws, form| {
                form.forget_project();
                form.look_for_git(ws);
            });
            self.new_session_look(cx);
        }
    }

    fn new_session_typed(&mut self, typed: Typed, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_session() else { return };
        match typed {
            Typed::Branch => {
                if form.choice.from == From::New && pull_request_in(&form.branch.read(cx).text()).is_some() {
                    self.new_session_link_soon(form.branch.clone(), window, cx);
                }
                self.with_new_session(|form| form.problem = None);
            }
            Typed::PullRequest => {
                let link = pull_request_in(&form.pr_query.read(cx).text());
                if link.as_ref().is_some_and(|link| link.repo.is_some()) {
                    self.new_session_link_soon(form.pr_query.clone(), window, cx);
                    return;
                }
                let number = link.map(|link| link.number);
                self.with_new_session(|form| {
                    form.light_first();
                    form.pr_elsewhere = form.pr_elsewhere.take().filter(|elsewhere| Some(elsewhere.number) == number);
                    form.pr_wanted = form.pr_wanted.filter(|wanted| Some(*wanted) == number);
                });
                self.pr_search_soon(cx);
            }
            Typed::Model => {
                if !form.other_model.read(cx).text().trim().is_empty() {
                    self.with_new_session(|form| form.choice.alias = None);
                }
            }
            Typed::Search => self.with_new_session(|form| {
                form.light_first();
            }),
            Typed::Nothing => {}
        }
        cx.notify();
    }

    /// [`Self::new_session_link`] once the typing in `field` settles: the first digits of a number
    /// are a number too.
    fn new_session_link_soon(&mut self, field: Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = field.read(cx).text();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(form) = this.new_session() else { return };
                let here = if form.choice.from == From::New { &form.branch } else { &form.pr_query };
                if *here == field && field.read(cx).text() == typed && let Some(link) = pull_request_in(&typed) {
                    this.new_session_link(link, window, cx);
                }
            });
        })
        .detach();
    }

    /// The pull request that the field for a new branch names, for the keys that do not wait.
    fn new_session_names_link(&self, cx: &App) -> Option<PrLink> {
        let form = self.new_session().filter(|form| form.choice.from == From::New && !form.plain)?;
        pull_request_in(&form.branch.read(cx).text())
    }

    /// The session is for `hit`. The field for the name of a fork's branch shows the one it has if
    /// nothing is typed there.
    pub(crate) fn new_session_pick(&mut self, hit: PrHit, cx: &mut Context<Self>) {
        let Some(form) = self.new_session() else { return };
        let own = format!("pr/{}", hit.number);
        form.fork_branch.clone().update(cx, |input, cx| input.set_placeholder(&own, cx));
        self.with_new_session(|form| form.choice.pull_request = Some(hit));
    }

    /// `#123` or a link was typed: that pull request, searched in its tab.
    fn new_session_link(&mut self, link: PrLink, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_session() else { return };
        let own = if form.on_server {
            self.server.state.as_ref().and_then(|s| s.repos.get(&form.project_id).cloned())
        } else {
            self.state.project(&form.project_id).and_then(|p| self.tickets_repo_of(&p.root))
        };
        let elsewhere = matches!((&link.repo, &own), (Some(repo), Some(own)) if !repo.eq_ignore_ascii_case(own));
        let (branch, query) = (form.branch.clone(), form.pr_query.clone());
        self.with_new_session(|form| {
            form.choice.from = From::PullRequest;
            form.choice.pull_request = None;
            form.light_first();
            form.pr_wanted = link.repo.is_some().then_some(link.number);
            form.pr_elsewhere = elsewhere.then(|| link.clone());
        });
        branch.update(cx, |input, cx| input.set_text("", cx));
        query.update(cx, |input, cx| input.set_text(format!("#{}", link.number), cx));
        crate::text_input::focus(&query, window, cx);
        if !elsewhere {
            self.pr_search_now(cx);
        }
        cx.notify();
    }

    /// Enter in a field: picks the lit row of the list under it. Without one the keyboard goes to
    /// the dialog, where the next Enter presses its button.
    fn new_session_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_session().filter(|form| !form.busy) else { return };
        let model = self.dialog.list() == Some(AGENT) && form.other_model.read(cx).focus_handle_clone().is_focused(window);
        if model {
            self.dialog.set_list(None);
            cx.notify();
            return;
        }
        if let Some(link) = self.new_session_names_link(cx).filter(|_| self.dialog.list().is_none()) {
            self.new_session_link(link, window, cx);
            return;
        }
        let lit = form.lit;
        match look::rows_in_reach(self, form, window, cx) {
            Some(rows) => {
                if let Some(row) = rows.into_iter().nth(lit).filter(|row| row.can) {
                    self.new_session_do(row.does, None, window, cx);
                    // The panel stays for a click, as there is more to pick in it.
                    if self.dialog.list() == Some(AGENT) {
                        self.dialog.set_list(None);
                    }
                }
            }
            None => window.focus(&self.dialog.focus, cx),
        }
        cx.notify();
    }

    /// The keys of the lists. Whether the key was for one.
    pub(crate) fn new_session_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.new_session().filter(|form| !form.busy) else { return false };
        let list = self.dialog.list();
        let on_box = self.dialog.focus.is_focused(window);
        match event.keystroke.key.as_str() {
            key @ ("up" | "down") => {
                let Some(rows) = look::rows_in_reach(self, form, window, cx) else { return false };
                let can: Vec<bool> = rows.iter().map(|row| row.can).collect();
                let lit = next_row(&can, form.lit, key == "up");
                let child = look::child_of(&rows, lit);
                let scroll = if list.is_some() { form.list_scroll.clone() } else { form.tab_scroll.clone() };
                self.with_new_session(|form| form.lit = lit);
                if let Some(child) = child {
                    scroll.scroll_to_item(child);
                }
            }
            "enter" if on_box && list.is_some() => self.new_session_enter(window, cx),
            key @ ("left" | "right") if on_box && list == Some(AGENT) => {
                let at = look::AGENTS.iter().position(|agent| *agent == form.choice.agent).unwrap_or(0);
                let next = if key == "left" { at.saturating_sub(1) } else { (at + 1).min(look::AGENTS.len() - 1) };
                self.new_session_do(Do::Agent(look::AGENTS[next]), None, window, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// What a control of the dialog does; `click` of a list's own field.
    pub(crate) fn new_session_do(&mut self, what: Do, click: Option<&ClickEvent>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_session() else { return };
        // While a session starts, only what the dialog shows can change.
        if form.busy && !matches!(what, Do::Advanced | Do::Commands | Do::Details | Do::More) {
            return;
        }
        let agent = form.choice.agent;
        let mut shut = true;
        match what {
            Do::List(name) => {
                shut = false;
                self.new_session_list(name, click, window, cx);
            }
            Do::Tab(from) => {
                self.with_new_session(|form| {
                    form.choice.from = from;
                    form.choice.conversation = None;
                    form.problem = None;
                    form.light_first();
                });
                self.new_session_home(window, cx);
                self.new_session_look(cx);
            }
            Do::Project(id) => {
                self.change_new_session(|ws, form| form.set_project(ws, id));
                self.new_session_home(window, cx);
                self.new_session_look(cx);
            }
            Do::AddProject => self.prompt_add_project(window, cx),
            Do::ManageProjects => {
                self.leave_modal();
                self.open_settings(crate::settings_ui::Section::Projects, window, cx);
            }
            Do::Here | Do::Server => {
                let on_server = matches!(what, Do::Server);
                // The person chose: the next new session starts there too.
                if self.state.prefs.choose_run_on(on_server) {
                    self.save();
                }
                if form_is(self.new_session(), |form| form.on_server != on_server) {
                    self.change_new_session(|ws, form| if on_server { form.aim_at_server(ws) } else { form.aim_here(ws) });
                    self.new_session_home(window, cx);
                    self.new_session_look(cx);
                }
            }
            Do::ManageServers => self.new_session_to_server(window, cx),
            Do::Base(base) => {
                self.with_new_session(|form| form.choice.base = base);
                self.new_session_home(window, cx);
            }
            Do::PullRequest(hit) => {
                self.new_session_pick(hit, cx);
                window.focus(&self.dialog.focus, cx);
            }
            Do::SearchAgain => {
                self.with_new_session(|form| form.pr_searched = None);
                self.pr_search_now(cx);
            }
            Do::Branch(branch) => {
                self.with_new_session(|form| match &branch.worktree {
                    // Git has a branch checked out in one place only: the session goes there.
                    Some(path) => {
                        form.choice.from = From::Worktree;
                        form.choice.worktree = Some(path.clone());
                    }
                    None => form.choice.branch = Some(branch),
                });
                window.focus(&self.dialog.focus, cx);
                self.load_resume_list(cx);
            }
            Do::Worktree(path) => {
                self.with_new_session(|form| {
                    form.choice.from = From::Worktree;
                    form.choice.worktree = Some(path);
                    form.problem = None;
                });
                window.focus(&self.dialog.focus, cx);
                self.load_resume_list(cx);
            }
            Do::Unpick => {
                self.with_new_session(|form| {
                    match form.choice.from {
                        From::New => {}
                        From::PullRequest => form.choice.pull_request = None,
                        From::Branch => form.choice.branch = None,
                        From::Worktree => form.choice.worktree = None,
                    }
                    form.choice.conversation = None;
                    form.light_first();
                });
                self.new_session_home(window, cx);
                self.new_session_look(cx);
            }
            Do::Conversation(conversation) => self.with_new_session(|form| {
                if let Some(conversation) = &conversation {
                    form.choice.account = Some(conversation.account_id.clone());
                }
                form.choice.conversation = conversation;
            }),
            Do::OpenSession { id, on_server } => {
                self.leave_modal();
                if on_server { self.open_server_session(&id, window, cx) } else { self.open_session(&id, window, cx) }
            }
            Do::Agent(agent) => {
                shut = false;
                let on_server = form_is(self.new_session(), |form| form.on_server);
                let account = if on_server { server_account(self, agent) } else { self.state.default_account(agent).map(|a| a.id.clone()) };
                if form_is(self.new_session(), |form| form.choice.agent != agent) {
                    self.with_new_session(|form| {
                        form.choice.set_agent(agent, account);
                        form.light_first();
                    });
                    self.clear_new_session_model(cx);
                    window.focus(&self.dialog.focus, cx);
                    self.load_resume_list(cx);
                }
            }
            Do::Account(id) => {
                shut = false;
                self.with_new_session(|form| form.choice.account = Some(id));
            }
            Do::AddAccount if form.on_server => self.new_session_to_server(window, cx),
            Do::AddAccount => {
                self.leave_modal();
                self.open_accounts(window, cx);
                if let Some(form) = self.settings.form.as_mut() {
                    form.adding = Some(agent);
                    crate::text_input::focus(&form.label, window, cx);
                }
            }
            Do::Model(alias) => {
                shut = false;
                self.clear_new_session_model(cx);
                self.with_new_session(|form| form.choice.alias = alias);
            }
            Do::View(view) => {
                shut = false;
                self.with_new_session(|form| form.choice.view = view);
            }
            Do::Mode(mode) => self.with_new_session(|form| form.choice.mode = mode),
            Do::GitHub(login) => {
                let project = form.project_id.clone();
                self.set_project_github(&project, Some(login), cx);
            }
            Do::SetUpGit => {
                let project = form.project_id.clone();
                self.set_up_git(&project, cx);
            }
            Do::Advanced => self.with_new_session(|form| form.advanced = !form.advanced),
            Do::Commands => self.with_new_session(|form| form.commands = !form.commands),
            Do::Details => self.with_new_session(|form| form.details = !form.details),
            Do::More => self.with_new_session(|form| form.more = !form.more),
        }
        if shut {
            self.dialog.set_list(None);
        }
        cx.notify();
    }

    fn clear_new_session_model(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.new_session().map(|form| form.other_model.clone()) {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    /// Opens or shuts the list `name`: its search has the keyboard, or the dialog when it has none,
    /// and the field that had it gets it back when the list goes.
    fn new_session_list(&mut self, name: &'static str, click: Option<&ClickEvent>, window: &mut Window, cx: &mut Context<Self>) {
        match click {
            Some(click) => self.toggle_list(name, click),
            None => {
                self.dialog.set_list(Some(name));
            }
        }
        if self.dialog.list() != Some(name) {
            return;
        }
        let Some(form) = self.new_session() else { return };
        self.dialog.comes_back(form.tab_input().map(|input| input.read(cx).focus_handle_clone()));
        let search = match name {
            PROJECTS => Some(form.project_query.clone()),
            BASE => Some(form.base_query.clone()),
            _ => None,
        };
        match &search {
            Some(input) => {
                input.update(cx, |input, cx| input.set_text("", cx));
                crate::text_input::focus(input, window, cx);
            }
            None => window.focus(&self.dialog.focus, cx),
        }
        let Some(form) = self.new_session() else { return };
        let rows = look::list_rows(self, form, name, cx);
        // What is picked now is lit first.
        let lit = if search.is_some() { 0 } else { rows.iter().position(|row| row.chosen).unwrap_or(0) };
        self.with_new_session(|form| {
            form.lit = lit;
            form.list_scroll.set_offset(Default::default());
        });
    }

    /// Look up earlier conversations for the picked worktree and agent (when they changed).
    pub fn load_resume_list(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.new_session() else { return };
        let on_server = form.on_server;
        let folder = form.choice.worktree.clone().filter(|_| form.choice.from == From::Worktree);
        let key = folder.filter(|_| form.choice.agent.uses_accounts()).map(|folder| (form.choice.agent, folder));
        if key == form.history_key {
            return;
        }
        self.with_new_session(|form| {
            form.history_key = key.clone();
            form.history = None;
            form.choice.conversation = None;
        });
        let Some((agent, folder)) = key else { return };
        let wanted = Some((agent, folder.clone()));
        let accounts = self.state.accounts.clone();
        let client = if on_server { self.server.client.clone() } else { None };
        let task = cx.background_spawn(async move {
            match client {
                // The server's own conversations, read by glasscoded there.
                Some(client) => client.call::<Vec<PastConversation>>("history.list", serde_json::json!({ "agent": agent, "folder": folder })).unwrap_or_default(),
                None if on_server => Vec::new(),
                None => history::conversations(agent, &accounts, &folder),
            }
        });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                this.with_new_session(|form| {
                    if form.history_key == wanted {
                        form.history = Some(list);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    // ----- the start ----------------------------------------------------------------------

    pub fn create_session_from_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_session().filter(|form| !form.busy) else { return };
        if !main_label(&form.choice, false, self.new_session_reach(form), !form.project_id.is_empty(), &form.named(cx)).1 {
            return;
        }
        // Never a new branch with the name "#123".
        if let Some(link) = self.new_session_names_link(cx) {
            self.new_session_link(link, window, cx);
            return;
        }
        let Some(order) = Order::of(&form.project_id, &form.choice, &form.words(cx), &form.generated) else { return };
        let (token, on_server) = (form.token, form.on_server);
        self.dialog.set_list(None);
        self.with_new_session(|form| {
            form.busy = true;
            form.problem = None;
            form.details = false;
            form.started = None;
        });
        cx.notify();
        if on_server {
            self.create_server_session(order.for_server(), Some(token), window, cx);
            return;
        }
        let Some(project) = self.state.project(&order.project_id).cloned() else {
            self.new_session_failed(Some(token), Problem { words: "This project is not in Glasscode any more. Pick another one.".into(), raw: String::new() }, cx);
            return;
        };
        let env = self.env.clone();
        // A conversation carried on with another account: it is copied there first, as a switch does.
        let copy = order.conversation.as_ref().filter(|c| Some(&c.account_id) != order.account.as_ref()).and_then(|c| {
            let from = self.state.account(&c.account_id).cloned()?;
            let to = self.state.account(order.account.as_deref()?).cloned()?;
            Some((from, to, c.id.clone()))
        });
        let fetch = !self.state.prefs.fresh_main_off;
        let (place, agent) = (order.place.clone(), order.agent);
        let task = cx.background_spawn(async move {
            if let Some((from, to, id)) = &copy {
                agents::copy_conversation(agent, from, to, id).map_err(|e| anyhow::anyhow!("could not copy the conversation to {}: {e}", to.label))?;
            }
            make(&place, &project.root, &project.name, fetch, &env)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(made) => this.new_session_made(token, &order, made, window, cx),
                Err(err) => this.new_session_failed(Some(token), problem(order.tried(), &format!("{err:#}")), cx),
            });
        })
        .detach();
    }

    /// The folder is there: the session starts in it, on the screen or behind what is there.
    fn new_session_made(&mut self, token: u64, order: &Order, made: Made, window: &mut Window, cx: &mut Context<Self>) {
        let id = if order.name.is_some() { self.claim_custom_title(new_id()) } else { new_id() };
        let lineage = self.state.lineage_tag(order.agent, order.account.as_deref());
        let session = order.session(id.clone(), made.folder, made.branch.clone(), lineage);
        if let Place::PullRequest { hit, .. } = &order.place {
            // Its work is that pull request's (M32).
            if let Some(repo) = repo_of_pr_url(&hit.url) {
                self.state.pr_of.insert(id.clone(), glasscode_core::model::pr_ref(&repo, hit.number));
            }
            // A stranger's pull request is worked on quarantined (D27): before its agent starts.
            self.control_quarantine_for(&id, &hit.author, made.association.as_deref());
        }
        self.session_opens_as(&session, order.view);
        let project = self.state.project(&order.project_id).map(|p| p.name.clone()).unwrap_or_default();
        let what = if made.branch.is_empty() { session.title.clone() } else { made.branch };
        if self.new_session_done(token, format!("{project} / {what}"), window, cx) {
            self.add_and_open_session(session, window, cx);
        } else {
            self.state.sessions.push(session);
            glasscode_core::activity::record_session();
            self.ensure_terminal(&id, window, cx);
            self.save();
        }
        self.refresh_worktrees(cx);
        if let Some(note) = made.note {
            self.show_toast(note, cx);
        }
        cx.notify();
    }

    /// The form `token` has started its session (`what`). Whether the session comes on the screen:
    /// not with "Create more", where the form is ready for the next one, and not when the form is
    /// closed, as something else may be open by now.
    pub(crate) fn new_session_done(&mut self, token: u64, what: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.new_session().filter(|form| form.token == token) else {
            self.show_toast(format!("Started {what}."), cx);
            return false;
        };
        if !form.more {
            self.leave_modal();
            return true;
        }
        let (branch, name, fork) = (form.branch.clone(), form.name.clone(), form.fork_branch.clone());
        let generated = generated_name();
        self.with_new_session(|form| {
            form.busy = false;
            form.choice.after_start();
            form.generated = generated.clone();
            form.started = Some(what);
            form.branches_for = None;
            form.history_key = None;
            form.light_first();
        });
        branch.update(cx, |input, cx| {
            input.set_placeholder(&branch_hint(&generated), cx);
            input.set_text("", cx);
        });
        name.update(cx, |input, cx| input.set_text("", cx));
        fork.update(cx, |input, cx| input.set_text("", cx));
        self.new_session_home(window, cx);
        self.new_session_look(cx);
        false
    }

    /// The start of the form `token` failed: it says so, and can try again. Told in the window when
    /// the form is closed by now, or there was none.
    pub(crate) fn new_session_failed(&mut self, token: Option<u64>, problem: Problem, cx: &mut Context<Self>) {
        if token.is_some() && self.new_session().map(|form| form.token) == token {
            self.with_new_session(|form| {
                form.busy = false;
                form.problem = Some(problem);
            });
        } else {
            self.show_toast(format!("No session was started. {}", problem.words), cx);
        }
        cx.notify();
    }
}

fn form_is(form: Option<&NewSessionForm>, what: impl Fn(&NewSessionForm) -> bool) -> bool {
    form.is_some_and(what)
}

/// The row that Up or Down goes to from `at`, past those that cannot be picked. It stops at the ends.
fn next_row(can: &[bool], at: usize, up: bool) -> usize {
    let next = if up { (0..at.min(can.len())).rev().find(|i| can[*i]) } else { (at + 1..can.len()).find(|i| can[*i]) };
    next.unwrap_or(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(number: u64, same_repo: bool) -> PrHit {
        PrHit { number, title: "Fix the rounding".into(), url: format!("https://github.com/acme/shop/pull/{number}"), author: "outside-helper".into(), head: "fix/yen".into(), base: "main".into(), same_repo, ..Default::default() }
    }

    fn choice(from: From) -> Choice {
        Choice { from, base: None, pull_request: None, branch: None, worktree: None, conversation: None, agent: AgentKind::Claude, account: Some("personal".into()), alias: None, mode: None, view: SessionView::Terminal }
    }

    fn branch(name: &str, local: bool, worktree: Option<&str>) -> Branch {
        Branch { name: name.into(), local, remote: !local, newest_commit: 1, worktree: worktree.map(PathBuf::from) }
    }

    fn conversation() -> PastConversation {
        PastConversation { agent: AgentKind::Claude, account_id: "work".into(), id: "c-1".into(), path: PathBuf::new(), title: "Why is it slow?".into(), last_prompt: None, updated: std::time::SystemTime::UNIX_EPOCH }
    }

    fn says(choice: &Choice) -> (&'static str, bool) {
        main_label(choice, false, Reach::Ready, true, &Named::New)
    }

    #[test]
    fn the_main_button_says_what_is_missing() {
        assert_eq!(says(&choice(From::New)), ("Create", true));
        // Each tab waits for its pick.
        assert_eq!(says(&choice(From::PullRequest)), ("Pick a pull request", false));
        assert_eq!(says(&choice(From::Branch)), ("Pick a branch", false));
        assert_eq!(says(&choice(From::Worktree)), ("Pick a worktree", false));
        assert_eq!(says(&Choice { pull_request: Some(hit(4, true)), ..choice(From::PullRequest) }), ("Create", true));
        assert_eq!(says(&Choice { branch: Some(branch("a", true, None)), ..choice(From::Branch) }), ("Create", true));
        assert_eq!(says(&Choice { worktree: Some("/w".into()), ..choice(From::Worktree) }), ("Create", true));
        // An agent needs an account, and a shell does not.
        let nobody = Choice { account: None, ..choice(From::New) };
        assert_eq!(says(&nobody), ("Add an account", false));
        assert_eq!(says(&Choice { agent: AgentKind::Shell, ..nobody }), ("Create", true));
    }

    #[test]
    fn the_main_button_waits_for_the_server_the_project_and_a_start() {
        let form = choice(From::New);
        let at = |busy, reach, project, named: &Named| main_label(&form, busy, reach, project, named);
        assert_eq!(at(true, Reach::Offline, false, &Named::Bad), ("Creating…", false), "a start under way comes first");
        assert_eq!(at(false, Reach::Offline, false, &Named::New), ("Server offline", false));
        assert_eq!(at(false, Reach::Connecting, false, &Named::New), ("Connecting…", false));
        assert_eq!(at(false, Reach::Ready, false, &Named::New), ("Pick a project", false));
        assert_eq!(at(false, Reach::Ready, true, &Named::Bad), ("Check the branch name", false));
        assert_eq!(at(false, Reach::Ready, true, &Named::Taken("/w".into())), ("Branch in use", false));
        assert_eq!(at(false, Reach::Ready, true, &Named::Here), ("Create", true));
        // The name typed for a new branch does not hold up the other tabs.
        assert_eq!(main_label(&Choice { worktree: Some("/w".into()), ..choice(From::Worktree) }, false, Reach::Ready, true, &Named::Bad), ("Create", true));
    }

    #[test]
    fn a_number_or_a_link_names_a_pull_request() {
        let link = |repo: Option<&str>, number| Some(PrLink { repo: repo.map(str::to_string), number });
        assert_eq!(pull_request_in("#123"), link(None, 123));
        assert_eq!(pull_request_in(" #7 "), link(None, 7));
        assert_eq!(pull_request_in("https://github.com/acme/shop/pull/45"), link(Some("acme/shop"), 45));
        assert_eq!(pull_request_in("https://github.com/acme/shop/pull/45/files#diff-1"), link(Some("acme/shop"), 45));
        assert_eq!(pull_request_in("https://github.com/acme/shop/pull/45?w=1"), link(Some("acme/shop"), 45));
        // Not a number, or not a pull request.
        for text in ["", "#", "#0", "#12a", "123", "fix/123", "feat/pull/3", "https://github.com/acme/shop/issues/45", "https://github.com/acme/shop/pull/new"] {
            assert_eq!(pull_request_in(text), None, "{text}");
        }
    }

    #[test]
    fn a_typed_branch_that_exists_is_told() {
        let list = [branch("feat/here", true, None), branch("feat/there", false, None), branch("feat/open", true, Some("/w/open"))];
        assert_eq!(named("", &list), Named::New);
        assert_eq!(named("feat/new one", &list), Named::New);
        assert_eq!(named(" feat/here ", &list), Named::Here);
        assert_eq!(named("feat/there", &list), Named::OnOrigin);
        assert_eq!(named("feat/open", &list), Named::Taken("/w/open".into()));
        for bad in ["-x", "a..b", "a~1", "a:b", "a?", "a/", "/a", "a.lock", ".a", "a//b", "a@{b", "a\\b", "@"] {
            assert_eq!(named(bad, &list), Named::Bad, "{bad}");
        }
    }

    #[test]
    fn the_projects_used_last_come_first() {
        let project = |id: &str| Project { id: id.into(), name: id.into(), root: PathBuf::from(id), expanded: true, github_account: None };
        let all: Vec<Project> = ["zebra", "app", "shop", "notes", "Docs", "api", "tides"].iter().map(|id| project(id)).collect();
        let order = Order::of("shop", &choice(From::New), &Words::default(), "x").expect("a new branch needs no pick");
        let session = |project: &str, at: u64| Session { project_id: project.into(), created_at: at, ..order.session("s".into(), "/w".into(), "b".into(), String::new()) };
        let sessions = [session("shop", 5), session("app", 9), session("shop", 12), session("gone", 99), session("tides", 1), session("api", 2), session("notes", 3)];
        let all: Vec<&Project> = all.iter().collect();
        let (recent, others) = recent_first(&all, &sessions);
        let names = |list: Vec<&Project>| list.into_iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        // By the newest session of each, four at most; the others by name.
        assert_eq!(names(recent), ["shop", "app", "notes", "api"]);
        assert_eq!(names(others), ["Docs", "tides", "zebra"]);
        assert_eq!(["app", "app-shell", "web-app", "api"].map(|name| name_rank(name, " App ")), [0, 1, 2, 3]);
        let (recent, others) = recent_first(&all, &[]);
        assert_eq!((recent.len(), others.len()), (0, 7));
    }

    #[test]
    fn what_git_and_github_say_is_told_in_plain_words() {
        let words = |tried, raw: &str| problem(tried, raw).words;
        let known = [
            (Tried::Worktree, "fatal: 'feat/x' is already checked out at 'C:/w/x'", "checked out in another worktree"),
            (Tried::Worktree, "fatal: 'feat/x' is already used by worktree at '/w/x'", "checked out in another worktree"),
            (Tried::Worktree, "fatal: a branch named 'x' already exists", "a branch with this name"),
            (Tried::Worktree, "fatal: 'a..b' is not a valid branch name", "does not take this name"),
            (Tried::Worktree, "there is no branch feat/x any more", "not there any more"),
            (Tried::Worktree, "fatal: invalid reference: origin/nope", "not there any more"),
            (Tried::Worktree, "C:/w/x already exists", "folder for this branch is there"),
            (Tried::Worktree, "/w is a link or a junction, so nothing is made in it", "leads somewhere else"),
            (Tried::Worktree, "error: file.rs: Filename too long", "too long"),
            (Tried::PullRequest, "could not fetch PR #9: fatal: couldn't find remote ref refs/pull/9/head", "not on GitHub any more"),
            (Tried::PullRequest, "PR #9 has no head", "not on GitHub any more"),
            (Tried::PullRequest, "could not fetch PR #9: fatal: unable to access 'https://github.com/a/b/': Could not resolve host: github.com", "does not answer"),
            (Tried::PullRequest, "GitHub did not answer within 120s", "does not answer"),
            (Tried::PullRequest, "could not fetch x: git@github.com: Permission denied (publickey).", "may not read"),
            (Tried::Session, "could not copy the conversation to Work: no saved conversation", "could not be copied"),
            (Tried::Search, "GitHub CLI (gh) is not installed", "not installed"),
            (Tried::Search, "To get started with GitHub CLI, please run:  gh auth login", "not signed in"),
            (Tried::Search, "error connecting to api.github.com\ncheck your internet connection", "does not answer"),
            (Tried::Search, "This project has no GitHub repository (origin is not on GitHub).", "not on GitHub"),
            (Tried::Search, "API rate limit exceeded for user", "pause"),
        ];
        for (tried, raw, part) in known {
            let said = words(tried, raw);
            assert!(said.contains(part), "{raw}: {said}");
        }
        // What is not known is told by what was tried, never raw; the raw text is behind "Details".
        for tried in [Tried::PullRequest, Tried::Worktree, Tried::Session, Tried::Search] {
            let problem = problem(tried, " fatal: 0x1f \n");
            assert!(!problem.words.contains("fatal"), "{}", problem.words);
            assert_eq!(problem.raw, "fatal: 0x1f");
        }
        for (_, said) in MEANS {
            assert!(said.ends_with('.') && !said.contains('—'), "{said}");
        }
    }

    #[test]
    fn what_the_server_says_is_told_in_plain_words() {
        let words = |raw: &str| server_problem(Tried::Worktree, "devbox", raw).words;
        assert!(words("add a claude account on the server first").contains("no account for this agent"));
        assert!(words("/srv/x does not exist on the server").contains("not on devbox any more"));
        assert!(words("no project p-1").contains("project is not on devbox"));
        assert!(words("this worktree is on the Mac; use Server mode to move it").contains("another computer"));
        assert!(words("not connected").contains("devbox does not answer"));
        assert!(words("fatal: a branch named 'x' already exists").contains("a branch with this name"), "git's own words mean the same there");
        assert_eq!(words("session vanished"), "The worktree could not be made.");
    }

    #[test]
    fn the_session_gets_the_model_the_mode_and_the_name() {
        let picked = Choice { alias: Some("opus"), mode: Some("plan"), ..choice(From::New) };
        let words = Words { name: " Prices ".into(), branch: "feat/two words".into(), ..Default::default() };
        let order = Order::of("shop", &picked, &words, "glasscode/session-1").expect("all is there");
        let here = order.session("s-1".into(), "/w".into(), "feat/two-words".into(), "Claude · Personal".into());
        assert_eq!((here.model.as_deref(), here.mode.as_deref(), here.title.as_str()), (Some("opus"), Some("plan"), "Prices"));
        let there = order.for_server();
        assert_eq!((there.model.as_deref(), there.mode.as_deref(), there.title.as_deref()), (Some("opus"), Some("plan"), Some("Prices")));
        assert_eq!((there.new_branch.as_deref(), there.start), (Some("feat/two-words"), Some(StartFrom::Main)));
        // A model that is typed is meant over the one picked before.
        let typed = Order::of("shop", &picked, &Words { model: "claude-opus-5-6".into(), ..Default::default() }, "glasscode/session-1").unwrap();
        assert_eq!(typed.for_server().model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(typed.for_server().new_branch.as_deref(), Some("glasscode/session-1"), "no name: the one that shows in the field");
        // A shell has none of it.
        let shell = Order::of("shop", &Choice { agent: AgentKind::Shell, ..picked }, &words, "x").unwrap().for_server();
        assert_eq!((shell.model, shell.mode, shell.account_id), (None, None, None));
    }

    #[test]
    fn a_conversation_goes_on_only_in_its_worktree_and_keeps_its_mode() {
        let picked = Choice { worktree: Some("/w".into()), conversation: Some(conversation()), mode: Some("plan"), ..choice(From::Worktree) };
        assert!(!picked.mode_applies());
        let order = Order::of("shop", &picked, &Words::default(), "x").unwrap();
        let session = order.session("s".into(), "/w".into(), "main".into(), String::new());
        assert_eq!((session.agent_session_id.as_deref(), session.mode, session.title.as_str()), (Some("c-1"), None, "Why is it slow?"));
        assert_eq!(order.for_server().resume.as_deref(), Some("c-1"));
        let elsewhere = Order::of("shop", &Choice { from: From::New, ..picked }, &Words::default(), "x").unwrap();
        assert_eq!(elsewhere.for_server().resume, None);
    }

    #[test]
    fn only_a_fork_has_a_branch_name_of_its_own() {
        let words = Words { fork_branch: "try/yen".into(), ..Default::default() };
        let branch = |same_repo| match Order::of("shop", &Choice { pull_request: Some(hit(38, same_repo)), ..choice(From::PullRequest) }, &words, "x").unwrap().place {
            Place::PullRequest { branch, .. } => branch,
            other => panic!("{other:?}"),
        };
        assert_eq!(branch(false).as_deref(), Some("try/yen"));
        assert_eq!(branch(true), None, "a push goes to the pull request's own branch");
        assert!(Order::of("shop", &choice(From::PullRequest), &words, "x").is_none(), "nothing is picked");
    }

    /// As `glasscode session new --mode` takes them.
    #[test]
    fn each_mode_is_one_that_its_agent_takes() {
        for (_, mode) in modes(AgentKind::Claude) {
            assert_eq!(agents::claude_mode(mode), Some(*mode));
        }
        for (_, mode) in modes(AgentKind::Codex) {
            assert!(!agents::codex_mode_args(Some(mode)).is_empty(), "{mode}");
        }
        assert!(modes(AgentKind::Shell).is_empty());
    }

    #[test]
    fn another_agent_starts_with_its_own_defaults() {
        let mut form = Choice { alias: Some("opus"), mode: Some("plan"), conversation: Some(conversation()), ..choice(From::New) };
        form.set_agent(AgentKind::Codex, Some("codex-work".into()));
        assert_eq!((form.account.as_deref(), form.alias, form.mode, form.conversation.is_none()), (Some("codex-work"), None, None, true));
    }

    #[test]
    fn create_more_keeps_the_worktree_and_what_is_set() {
        let mut form = Choice { pull_request: Some(hit(4, true)), branch: Some(branch("a", true, None)), worktree: Some("/w".into()), conversation: Some(conversation()), alias: Some("opus"), mode: Some("plan"), base: Some("origin/next".into()), ..choice(From::Worktree) };
        form.after_start();
        assert!(form.pull_request.is_none() && form.branch.is_none() && form.conversation.is_none());
        assert_eq!((form.worktree, form.alias, form.mode, form.base.as_deref()), (Some("/w".into()), Some("opus"), Some("plan"), Some("origin/next")));
    }

    #[test]
    fn up_and_down_pass_what_cannot_be_picked() {
        let can = [true, false, true, true];
        assert_eq!(next_row(&can, 0, false), 2);
        assert_eq!(next_row(&can, 2, true), 0);
        assert_eq!(next_row(&can, 3, false), 3, "it stops at the end");
        assert_eq!(next_row(&can, 0, true), 0);
        assert_eq!(next_row(&[], 5, true), 5);
        assert_eq!(next_row(&can, 9, true), 3, "the list got shorter");
    }

    /// The part of this file from `start` to the next function of the window.
    fn part(start: &str) -> &'static str {
        let text = include_str!("new_session.rs");
        let from = text.find(start).expect("it is here");
        let rest = &text[from..];
        &rest[..rest[start.len()..].find("\n    fn ").or(rest[start.len()..].find("\n    pub")).map_or(rest.len(), |end| end + start.len())]
    }

    #[test]
    fn a_session_from_a_pull_request_is_quarantined_before_its_agent_starts() {
        let made = part("    fn new_session_made(");
        let at = |what: &str| made.find(what).unwrap_or_else(|| panic!("no {what}"));
        let quarantine = at("self.control_quarantine_for(&id, &hit.author, made.association.as_deref())");
        // On the screen, and behind it with "Create more".
        assert!(quarantine < at("self.add_and_open_session(") && quarantine < at("self.ensure_terminal("));
        // How its author stands to the repository is asked with the checkout, not left out.
        assert!(include_str!("new_session.rs").contains("pr_association(&repo, hit.number, env)"));
    }

    #[test]
    fn a_start_that_ends_late_leaves_other_dialogs_alone() {
        // Both ways a start ends look for its own form first, by its token.
        for (name, before) in [("    pub(crate) fn new_session_done(", "self.leave_modal()"), ("    pub(crate) fn new_session_failed(", "self.with_new_session(")] {
            let text = part(name);
            assert!(text.find("form.token").expect("the token") < text.find(before).expect("what it does"), "{name}");
        }
    }
}
