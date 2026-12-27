//! Dialogs: new session, handoff and accounts.

use std::path::PathBuf;

use gpui::{AnyElement, App, ClickEvent, Context, Entity, FontWeight, SharedString, Window, div, prelude::*};
use glasscode_core::agents;
use glasscode_core::git;
use glasscode_core::github::repo_of_pr_url;
use glasscode_core::handoff::{self, HandoffOptions};
use glasscode_core::history::{self, PastConversation};
use glasscode_core::model::{Account, AgentKind, Session, new_id, now};

use crate::dialog_frame::{self, Answers, Field, Frame, MainAction, Width, section};
use crate::icons;
use crate::terminal::{SpawnSpec, TerminalView};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::ui;
use crate::workspace::Workspace;

pub enum Modal {
    NewSession(NewSessionForm),
    Handoff(HandoffForm),
    RemoveWorktrees(crate::worktree_dialog::RemoveForm),
    Server(crate::server_ui::ServerForm),
    /// Server mode / Laptop mode; its state is `Workspace::switch` so it keeps going when hidden.
    Switch,
    /// The Glasscode Browser; its state is `Workspace::browser`.
    Browser,
    /// A session's new name.
    Rename(RenameForm),
    /// A session from a Linear ticket, or a review of a pull request that asks for one.
    StartTicket(crate::tickets_ui::StartForm),
    /// "Remove this project from Glasscode?" (its id and name, and how many sessions close).
    ConfirmRemoveProject { project_id: String, name: String, sessions: usize },
    /// "Delete this film?" (its id and title). `there`: its file is. `storyboard`: it is the only
    /// film of a session that is still open, so what it was made from goes with it.
    ConfirmDeleteFilm { id: String, title: String, there: bool, storyboard: bool },
    /// Add a CLI on top of the built-in Claude Code and Codex.
    AddCli(AddCliForm),
    /// The policy file was changed outside Glasscode (M21.1): what changed, in plain words, and
    /// the live policy the person may import as it is.
    PolicyChanged { lines: Vec<String>, live: glasscode_core::gate::Policy },
    /// Moving in (M35); its state is `Workspace::movein`.
    MoveIn,
    /// What uninstall would remove (M25), to confirm.
    ConfirmUninstall { lines: Vec<String>, blocked: bool },
    /// "Always allow this in <project>" (M21.2): the policy change in plain words, which the person
    /// confirms a second time; then the card that asked is approved too.
    AlwaysAllow { approval: u64, project: glasscode_core::gate::ProjectKey, op: String, lines: Vec<String>, policy: glasscode_core::gate::Policy },
    /// A change of trust in Settings, previewed: written only once the person confirms it (M53).
    TrustChange(Box<glasscode_core::trust::Pending>),
}

pub struct RenameForm {
    pub session_id: String,
    pub input: Entity<TextInput>,
}

/// The "add a CLI" form: an npm package (quick), or a fully custom install.
pub struct AddCliForm {
    /// false = install from npm; true = custom install + version commands.
    pub custom: bool,
    pub npm_package: Entity<TextInput>,
    pub npm_bin: Entity<TextInput>,
    pub name: Entity<TextInput>,
    pub install: Entity<TextInput>,
    pub version: Entity<TextInput>,
}

pub struct NewSessionForm {
    pub project_id: String,
    pub new_worktree: bool,
    pub existing: Option<PathBuf>,
    /// Show every worktree to pick from; when the dialog was opened from a worktree row, only
    /// that one shows (with "Change").
    pub choose_worktree: bool,
    pub branch: Entity<TextInput>,
    pub name: Entity<TextInput>,
    pub agent: AgentKind,
    pub account_id: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
    /// Earlier conversations of the chosen worktree and agent (`None` while looking).
    pub history: Option<Vec<PastConversation>>,
    /// What `history` was loaded for; a change starts a new search.
    pub history_key: Option<(AgentKind, PathBuf)>,
    pub history_all: bool,
    /// The conversation to resume instead of starting a new one.
    pub resume: Option<PastConversation>,
    /// Run on the developer's server instead of this Mac.
    pub on_server: bool,
    /// Reserved for a review-session toggle; not used yet.
    pub review_mode: bool,
    /// Build: start from a pull request's branch instead of the latest main.
    pub from_pr: bool,
    /// The PR search box (number, title, branch or author).
    pub pr_query: Entity<TextInput>,
    /// What the search found (`None` while looking).
    pub pr_hits: Option<Vec<glasscode_core::github::PrHit>>,
    pub pr_error: Option<String>,
    /// The hits are the PRs asking for your review.
    pub pr_asked: bool,
    /// What `pr_hits` was searched for (project and words).
    pub pr_searched: Option<String>,
    pub pr_picked: Option<glasscode_core::github::PrHit>,
    /// The default branch, fetched when the dialog opened (this Mac).
    pub fresh: Option<git::FreshBase>,
    pub fresh_for: Option<PathBuf>,
}

pub struct HandoffForm {
    pub session_id: String,
    /// The agent the session has now.
    pub from_agent: AgentKind,
    pub to_agent: AgentKind,
    pub to_account: Option<String>,
    pub include_terminal: bool,
    pub include_diff: bool,
    pub include_transcript: bool,
    pub new_tab: bool,
    pub note: Entity<TextInput>,
}

pub struct AccountsForm {
    pub adding: Option<AgentKind>,
    pub label: Entity<TextInput>,
    pub plan: Entity<TextInput>,
    /// A GitHub account's commit email, while it is being edited.
    pub github_email: Entity<TextInput>,
    pub terminal: Option<(String, Entity<TerminalView>)>,
    /// Opened from Tickets: Linear comes first.
    pub linear_first: bool,
    /// An account that is signing in now, in the browser (`glasscode_core::signin`).
    pub signin: Option<SignIn>,
    /// What each account's CLI says of its login, by account id; none while it is asked.
    pub logins: std::collections::HashMap<String, glasscode_core::signin::Status>,
    /// The CLIs were asked once since Settings opened.
    pub logins_asked: bool,
    /// The field for a code that the browser page shows.
    pub code: Entity<TextInput>,
}

/// A sign-in under way, or the one that just failed.
pub struct SignIn {
    pub account_id: String,
    pub attempt: glasscode_core::signin::Attempt,
    /// Where the browser was sent, to open or copy again.
    pub url: Option<String>,
    /// The CLI takes a code from the browser page.
    pub wants_code: bool,
    /// Why it did not work; the CLI has ended then.
    pub failed: Option<String>,
}

fn review_title(pr: &glasscode_core::github::PrHit) -> String {
    format!("#{} {}", pr.number, pr.title.chars().take(56).collect::<String>())
}

fn default_branch_name() -> String {
    format!("glasscode/session-{}", &new_id()[..4])
}

impl Modal {
    pub fn new_session(
        ws: &Workspace,
        project_id: String,
        worktree: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Modal {
        let branch = cx.new(|cx| TextInput::new("Branch name", cx).mono().with_text(default_branch_name()));
        let name = cx.new(|cx| TextInput::new("Fix flaky login test", cx));
        let pr_query = cx.new(|cx| TextInput::new("Find a pull request: number, title, branch or author", cx));
        cx.subscribe_in(&pr_query, window, |this: &mut Workspace, _, event, window, cx| match event {
            InputEvent::Submit => {
                let first = match this.modal.as_ref() {
                    Some(Modal::NewSession(f)) if f.pr_picked.is_none() => f.pr_hits.as_ref().and_then(|h| h.first().cloned()),
                    _ => None,
                };
                match first {
                    Some(hit) => this.pick_pr(Some(hit), cx),
                    None => this.modal_go(window, cx),
                }
            }
            // Esc closes the dialog before the field feels it (`Workspace::escape`).
            InputEvent::Cancel => {}
            InputEvent::Changed => {
                with_new_session_form(this, |f| f.pr_picked = None);
                this.pr_search_soon(cx);
            }
        })
        .detach();
        for input in [&branch, &name] {
            cx.subscribe_in(input, window, |this: &mut Workspace, _, event, window, cx| match event {
                InputEvent::Submit => this.modal_go(window, cx),
                InputEvent::Cancel | InputEvent::Changed => {}
            })
            .detach();
        }
        crate::text_input::focus(&name, window, cx);
        // The project's own default agent (its .glasscode/settings.json), else Claude.
        let agent = ws.default_agent(&project_id, false).0;
        let account_id = ws.state.default_account(agent).map(|a| a.id.clone());
        // A folder without git: the session works in it.
        let plain = !ws.is_git_project(&project_id);
        let worktree = if plain { ws.state.project(&project_id).map(|p| p.root.clone()) } else { worktree };
        // Where the person last chose to run: the server, when it is connected and the project
        // is there too. Only without a worktree picked here (that one is on this Mac).
        let server_target = (worktree.is_none() && ws.state.prefs.starts_on_server(ws.server.connected())).then(|| server_counterpart(ws, &project_id)).flatten();
        let mut modal = Modal::NewSession(NewSessionForm {
            project_id,
            new_worktree: worktree.is_none(),
            choose_worktree: worktree.is_none() && !plain,
            existing: worktree,
            branch,
            name,
            agent,
            account_id,
            busy: false,
            error: None,
            history: None,
            history_key: None,
            history_all: false,
            resume: None,
            on_server: false,
            review_mode: false,
            from_pr: false,
            pr_query,
            pr_hits: None,
            pr_error: None,
            pr_asked: false,
            pr_searched: None,
            pr_picked: None,
            fresh: None,
            fresh_for: None,
        });
        if let (Some((project, account)), Modal::NewSession(form)) = (server_target, &mut modal) {
            aim_at_server(form, project, account);
        }
        modal
    }

    pub fn handoff(
        ws: &Workspace,
        session: &Session,
        to_agent: Option<AgentKind>,
        to_account: Option<String>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Modal {
        let to_agent = to_agent.unwrap_or(session.agent.other());
        let to_account = to_account.or_else(|| pick_account(ws, session, to_agent));
        let note = cx.new(|cx| TextInput::new("Anything the next agent should know", cx));
        cx.subscribe_in(&note, window, |this: &mut Workspace, _, event, window, cx| match event {
            InputEvent::Submit => this.modal_go(window, cx),
            InputEvent::Cancel | InputEvent::Changed => {}
        })
        .detach();
        crate::text_input::focus(&note, window, cx);
        let _ = ws;
        Modal::Handoff(HandoffForm {
            session_id: session.id.clone(),
            from_agent: session.agent,
            to_agent,
            to_account,
            include_terminal: true,
            include_diff: true,
            include_transcript: true,
            new_tab: false,
            note,
        })
    }

    pub fn rename(session_id: &str, current: &str, window: &mut Window, cx: &mut Context<Workspace>) -> Modal {
        let input = cx.new(|cx| TextInput::new("What this session is about", cx));
        input.update(cx, |i, cx| i.set_text(current.to_string(), cx));
        cx.subscribe_in(&input, window, |this: &mut Workspace, _, event, window, cx| match event {
            InputEvent::Submit => this.modal_go(window, cx),
            InputEvent::Cancel | InputEvent::Changed => {}
        })
        .detach();
        crate::text_input::focus(&input, window, cx);
        Modal::Rename(RenameForm { session_id: session_id.to_string(), input })
    }

    pub fn add_cli(window: &mut Window, cx: &mut Context<Workspace>) -> Modal {
        let npm_package = cx.new(|cx| TextInput::new("prettier or @scope/name", cx));
        let npm_bin = cx.new(|cx| TextInput::new("Same as the package", cx));
        let name = cx.new(|cx| TextInput::new("ripgrep", cx));
        let install = cx.new(|cx| TextInput::new(crate::platform::install_example(), cx));
        let version = cx.new(|cx| TextInput::new("rg --version", cx));
        for input in [&npm_package, &npm_bin, &name, &install, &version] {
            cx.subscribe_in(input, window, |this: &mut Workspace, _, event, window, cx| match event {
                InputEvent::Submit => this.modal_go(window, cx),
                InputEvent::Cancel | InputEvent::Changed => {}
            })
            .detach();
        }
        crate::text_input::focus(&npm_package, window, cx);
        Modal::AddCli(AddCliForm { custom: false, npm_package, npm_bin, name, install, version })
    }
}

impl AccountsForm {
    /// Settings' Accounts: the inputs for adding an account and a GitHub commit email.
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let label = cx.new(|cx| TextInput::new("Name, e.g. Work or Client X", cx));
        let plan = cx.new(|cx| TextInput::new("Plan, e.g. Max or Pro (optional)", cx));
        for input in [&label, &plan] {
            cx.subscribe_in(input, window, |this: &mut Workspace, _, event, window, cx| match event {
                InputEvent::Submit => this.add_account_from_form(window, cx),
                InputEvent::Cancel => {
                    if let Some(form) = this.settings.form.as_mut() {
                        form.adding = None;
                    }
                    cx.notify();
                }
                InputEvent::Changed => {}
            })
            .detach();
        }
        let github_email = cx.new(|cx| TextInput::new("Commit email, e.g. you@company.com (empty: your git email)", cx));
        cx.subscribe_in(&github_email, window, |this: &mut Workspace, input, event, _, cx| match event {
            InputEvent::Submit => {
                if let Some(login) = this.github.editing.clone() {
                    let text = input.read(cx).text();
                    this.save_github_email(&login, text, cx);
                }
            }
            InputEvent::Cancel => {
                this.github.editing = None;
                cx.notify();
            }
            InputEvent::Changed => {}
        })
        .detach();
        let code = cx.new(|cx| TextInput::new("Code from the browser page", cx));
        cx.subscribe_in(&code, window, |this: &mut Workspace, _, event, _, cx| {
            if matches!(event, InputEvent::Submit) {
                this.signin_send_code(cx);
            }
        })
        .detach();
        AccountsForm { adding: None, label, plan, github_email, terminal: None, linear_first: false, signin: None, logins: Default::default(), logins_asked: false, code }
    }
}

/// What a dialog shows in its frame, besides its main button.
struct Parts {
    title: SharedString,
    subtitle: SharedString,
    width: Width,
    body: AnyElement,
    notice: Option<AnyElement>,
    aside: Option<AnyElement>,
    quiet: Vec<AnyElement>,
}

impl Modal {
    /// The text fields it shows now, from its top.
    fn fields(&self, ws: &Workspace) -> Vec<Field> {
        let line = |input: &Entity<TextInput>| Field::Line(input.clone());
        match self {
            Modal::NewSession(f) => {
                let branch = (f.new_worktree && !f.from_pr && !f.review_mode).then(|| line(&f.branch));
                let search = (f.from_pr || f.review_mode).then(|| line(&f.pr_query));
                let name = (!f.review_mode).then(|| line(&f.name));
                branch.into_iter().chain(search).chain(name).collect()
            }
            Modal::Handoff(f) if f.to_agent != f.from_agent => vec![line(&f.note)],
            Modal::Rename(f) => vec![line(&f.input)],
            Modal::StartTicket(f) if f.reviewing => Vec::new(),
            Modal::StartTicket(f) => {
                let branch = f.existing.is_none().then(|| line(&f.branch));
                branch.into_iter().chain([Field::Area(f.prompt.clone())]).collect()
            }
            Modal::AddCli(f) if f.custom => vec![line(&f.name), line(&f.install), line(&f.version)],
            Modal::AddCli(f) => vec![line(&f.npm_package), line(&f.npm_bin)],
            Modal::Server(f) => {
                let relay = ws.server.config.as_ref().is_some_and(|config| config.relay.is_some());
                let account = f.new_account.filter(|_| ws.server.connected()).map(|_| line(&f.account_label));
                (!relay).then(|| line(&f.target)).into_iter().chain(account).collect()
            }
            Modal::MoveIn => ws.movein.as_ref().and_then(|f| f.answer.as_ref()).map(line).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// It does something now that must not be left half done: Esc and a press beside it do nothing.
    pub(crate) fn busy(&self) -> bool {
        match self {
            Modal::NewSession(form) => form.busy,
            Modal::StartTicket(form) => form.busy,
            Modal::RemoveWorktrees(form) => form.busy,
            _ => false,
        }
    }

    /// The sign-in terminal of the Server dialog has the keyboard.
    pub(crate) fn terminal_has_keys(&self, window: &Window, cx: &App) -> bool {
        matches!(self, Modal::Server(form) if form.login.as_ref().is_some_and(|(_, terminal)| terminal.read(cx).focus_handle_clone().is_focused(window)))
    }

    /// Whether a press beside it closes it: not while words of the person's own are in it, or what
    /// they ticked, and not when it is a question that came by itself.
    pub(crate) fn closes_beside(&self, ws: &Workspace, cx: &App) -> bool {
        !self.keeps_answers() && !self.fields(ws).iter().any(|field| field.touched(cx))
    }

    /// What the person did in it, besides typing, is lost with it; or it came by itself.
    fn keeps_answers(&self) -> bool {
        match self {
            Modal::PolicyChanged { .. } | Modal::MoveIn => true,
            Modal::RemoveWorktrees(form) => !form.single && form.items.iter().any(|item| item.selected),
            Modal::Server(form) => form.login.is_some(),
            _ => false,
        }
    }

    /// The one filled button at its foot. None: it has none, or draws its own (moving in).
    pub(crate) fn main_action(&self, ws: &Workspace, cx: &App) -> Option<MainAction> {
        let written = |input: &Entity<TextInput>| !input.read(cx).text().trim().is_empty();
        Some(match self {
            Modal::NewSession(form) => new_session_action(form),
            Modal::Handoff(form) => handoff_action(ws, form),
            Modal::RemoveWorktrees(form) => crate::worktree_dialog::remove_action(form),
            Modal::Switch => crate::switch_ui::switch_action(ws, ws.switch.as_ref()?),
            Modal::Rename(_) => MainAction::new("Rename"),
            Modal::StartTicket(form) => crate::tickets_ui::start_action(form),
            Modal::AddCli(form) => {
                let can = if form.custom { [&form.name, &form.install, &form.version].into_iter().all(written) } else { written(&form.npm_package) };
                MainAction::new("Add CLI").when(can)
            }
            _ => return self.question(),
        })
    }

    /// The main button of a dialog that only asks.
    fn question(&self) -> Option<MainAction> {
        Some(match self {
            // The folder stays, and so nothing is lost. Sessions that close deserve a click.
            Modal::ConfirmRemoveProject { sessions: 0, .. } => MainAction::new("Remove project"),
            Modal::ConfirmRemoveProject { .. } => MainAction::new("Remove project").by_click(),
            Modal::ConfirmDeleteFilm { there: false, storyboard: false, .. } => MainAction::new("Remove from the list"),
            Modal::ConfirmDeleteFilm { .. } => MainAction::danger("Delete film"),
            Modal::PolicyChanged { .. } => MainAction::new("Import this change").by_click(),
            Modal::ConfirmUninstall { blocked, .. } => MainAction::danger("Uninstall").when(!blocked),
            Modal::AlwaysAllow { .. } => MainAction::new("Always allow").by_click(),
            Modal::TrustChange(pending) => MainAction::new(trust_words(&pending.change)).by_click(),
            _ => return None,
        })
    }

    /// The id of the main button.
    fn main_id(&self) -> &'static str {
        match self {
            Modal::NewSession(_) => "ns-start",
            Modal::Handoff(_) => "ho-go",
            Modal::RemoveWorktrees(_) => "rm-go",
            Modal::Switch => "switch-go",
            Modal::Rename(_) => "rename-go",
            Modal::StartTicket(_) => "start-go",
            Modal::ConfirmRemoveProject { .. } => "remove-project-go",
            Modal::ConfirmDeleteFilm { .. } => "delete-film-go",
            Modal::AddCli(_) => "add-cli-go",
            Modal::PolicyChanged { .. } => "policy-import",
            Modal::ConfirmUninstall { .. } => "uninstall-go",
            Modal::AlwaysAllow { .. } => "always-confirm",
            Modal::TrustChange(_) => "trust-confirm",
            Modal::Server(_) | Modal::Browser | Modal::MoveIn => "dialog-go",
        }
    }

    pub fn render(&self, ws: &Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
        let main = self.main_action(ws, cx).map(|main| main.button(self.main_id(), cx.listener(|this, _: &ClickEvent, window, cx| this.modal_go(window, cx))).into_any_element());
        let Parts { title, subtitle, width, body, notice, aside, quiet } = self.parts(ws, window, cx);
        let frame = Frame { id: "modal", title, subtitle, width, body: Some(body), notice, aside, buttons: quiet.into_iter().chain(main).collect(), layer: 5 };
        let weak = cx.weak_entity();
        let press = |act: fn(&mut Workspace, &mut Window, &mut Context<Workspace>)| -> crate::dialog_frame::Press {
            let weak = weak.clone();
            std::rc::Rc::new(move |window, cx| {
                let _ = weak.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let answers = Answers {
            close: press(|this, window, cx| this.close_modal(window, cx)),
            beside: press(Workspace::press_beside_dialog),
            enter: press(|this, window, cx| {
                let enters = this.modal.as_ref().and_then(|modal| modal.main_action(this, cx)).is_some_and(|main| main.takes_enter());
                if enters {
                    this.modal_go(window, cx);
                }
            }),
        };
        frame.render(&ws.dialog, self.fields(ws), answers, window, cx)
    }

    fn parts(&self, ws: &Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> Parts {
        let quiet = |id: &'static str, label: &'static str, cx: &mut Context<Workspace>| ui::button(id, label).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_modal(window, cx))).into_any_element();
        let problem = |error: &Option<String>| error.clone().map(|error| ui::notice(ui::Tone::Bad, error, None, Vec::new()).into_any_element());
        let parts = |title: SharedString, subtitle: SharedString, width: Width, body: AnyElement, quiet: Vec<AnyElement>| Parts { title, subtitle, width, body, notice: None, aside: None, quiet };
        // The lines of a question, each a paragraph.
        let lines = |lines: &[String]| {
            let line = |line: &String| div().text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::text()).child(ws.with_project_names(line));
            div().flex().flex_col().gap_2().children(lines.iter().map(line)).into_any_element()
        };
        let about = |name: &str, more: Option<String>| {
            let name = div().text_size(theme::sz(13.)).font_weight(FontWeight::MEDIUM).text_color(theme::text_strong()).child(name.to_string());
            let more = more.map(|more| div().text_size(theme::sz(13.)).text_color(theme::muted()).child(more));
            div().flex().flex_col().gap_1().child(name).children(more).into_any_element()
        };
        match self {
            Modal::StartTicket(form) => Parts {
                notice: problem(&form.error),
                ..parts(crate::tickets_ui::start_title(form).into(), crate::tickets_ui::start_subtitle(ws, form).into(), Width::Form, crate::tickets_ui::render_start(ws, form, cx), vec![quiet("start-cancel", "Cancel", cx)])
            },
            Modal::NewSession(form) => Parts {
                notice: problem(&form.error),
                ..parts("New session".into(), "".into(), Width::Large, render_new_session(ws, form, cx), vec![quiet("ns-cancel", "Cancel", cx)])
            },
            Modal::Handoff(form) => parts(
                "Continue with another agent or account".into(),
                "Glasscode packs up this session's context and starts the next one with it.".into(),
                Width::Form,
                render_handoff(ws, form, cx),
                vec![quiet("ho-cancel", "Cancel", cx)],
            ),
            Modal::RemoveWorktrees(form) => Parts {
                aside: crate::worktree_dialog::remove_aside(form, cx),
                ..parts(
                    if form.single { "Remove worktree" } else { "Clean up worktrees" }.into(),
                    if form.single { "Its folder is deleted. Glasscode checks first what would be lost." } else { "Pick the worktrees you no longer need. Their folders are deleted." }.into(),
                    if form.single { Width::Form } else { Width::Wide },
                    crate::worktree_dialog::render_remove(form, cx),
                    vec![quiet("rm-cancel", "Cancel", cx)],
                )
            },
            Modal::Switch => match ws.switch.as_ref() {
                Some(form) => {
                    let to_server = form.direction == crate::switch_ui::Direction::ToServer;
                    let here = crate::platform::this_computer();
                    Parts {
                        aside: form.running.then(|| dialog_frame::hint("You can close this. Moving goes on in the background.").into_any_element()),
                        ..parts(
                            if to_server { "Server mode" } else { "Laptop mode" }.into(),
                            if to_server { format!("Move every session to the server, so it keeps running while {here} is closed.") } else { format!("Bring every session back from the server to {here}.") }.into(),
                            Width::Wide,
                            crate::switch_ui::render_switch(ws, form, cx),
                            if form.done() { Vec::new() } else { vec![quiet("switch-cancel", if form.running { "Hide" } else { "Cancel" }, cx)] },
                        )
                    }
                }
                None => parts("Server mode".into(), "".into(), Width::Confirm, div().into_any_element(), Vec::new()),
            },
            Modal::Rename(form) => parts(
                "Rename session".into(),
                "Glasscode keeps the name you give. Leave it empty and it names the session itself.".into(),
                Width::Confirm,
                form.input.clone().into_any_element(),
                vec![quiet("rename-cancel", "Cancel", cx)],
            ),
            Modal::Browser => parts(
                "Browser".into(),
                format!("The browser that the agents on {} use, signed in once by you.", crate::platform::this_computer()).into(),
                Width::Wide,
                crate::browser_ui::render_browser_dialog(ws, window, cx),
                vec![quiet("browser-done", "Done", cx)],
            ),
            Modal::ConfirmRemoveProject { name, sessions, .. } => parts(
                "Remove project from Glasscode?".into(),
                "Its folder and worktrees stay on disk. Only Glasscode forgets it.".into(),
                Width::Confirm,
                about(name, (*sessions > 0).then(|| format!("{} open here will close.", if *sessions == 1 { "1 session".to_string() } else { format!("{sessions} sessions") }))),
                vec![quiet("remove-project-cancel", "Cancel", cx)],
            ),
            Modal::ConfirmDeleteFilm { title, there, storyboard, .. } => parts(
                if *there || *storyboard { "Delete this film?" } else { "Remove this film from the list?" }.into(),
                if *there { "Its file goes from this computer. A copy you saved elsewhere stays." } else { "Its file is gone already. This takes it off the list." }.into(),
                Width::Confirm,
                about(title, storyboard.then(|| "It is the only film of a session that is still open. The storyboard it was made from goes too, so that session cannot change the film any more.".to_string())),
                vec![quiet("delete-film-cancel", "Cancel", cx)],
            ),
            Modal::PolicyChanged { lines: changed, .. } => {
                let unknown = ["The file differs from what you approved, or could not be read.".to_string()];
                let keep = ui::button("policy-keep", "Keep what I approved").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_modal(window, cx);
                    this.control_answer_policy(None, cx);
                }));
                parts(
                    "The policy was changed outside Glasscode".into(),
                    "Until you import the change, every project counts as Careful at most, and what you approved before still holds.".into(),
                    Width::Form,
                    lines(if changed.is_empty() { &unknown } else { changed }),
                    vec![keep.into_any_element()],
                )
            }
            Modal::AlwaysAllow { project, op, lines: changed, .. } => {
                let what = div().text_size(theme::sz(13.)).text_color(theme::text_soft()).child(ws.with_project_names(&format!("{op} in {project}, from now on, without asking:")));
                parts(
                    "Always allow this?".into(),
                    format!("This changes the project's policy. Glasscode still asks before something leaves {} or removes work.", crate::platform::this_computer()).into(),
                    Width::Form,
                    div().flex().flex_col().gap_2().child(what).child(lines(changed)).into_any_element(),
                    vec![quiet("always-cancel", "Cancel", cx)],
                )
            }
            Modal::TrustChange(pending) => parts(ws.with_project_names(&pending.title).into(), "".into(), Width::Form, {
                let told = trust_lines(&pending.change, &pending.lines).into_iter().map(|(line, what)| {
                    let line = div().text_color(theme::text()).child(ws.with_project_names(&line));
                    let what = what.into_iter().map(|what| div().pl(theme::sz(14.)).text_color(theme::text_soft()).child(what));
                    div().flex().flex_col().gap_1().child(line).children(what)
                });
                div().flex().flex_col().gap_2().text_size(theme::sz(13.)).line_height(theme::sz(19.)).children(told).into_any_element()
            }, vec![quiet("trust-cancel", "Cancel", cx)]),
            Modal::MoveIn => match ws.movein.as_ref() {
                Some(form) => {
                    let (title, subtitle) = crate::movein_ui::heading(form);
                    parts(title.into(), subtitle.into(), Width::Wide, crate::movein_ui::render(form, cx), crate::movein_ui::buttons(form, cx))
                }
                None => parts("Move in".into(), "".into(), Width::Confirm, div().into_any_element(), Vec::new()),
            },
            Modal::ConfirmUninstall { lines: removed, blocked } => parts(
                "Uninstall Glasscode?".into(),
                if *blocked { "A worktree has work that is nowhere else: push or remove it first." } else { "This removes the Glasscode folder: memory, settings, accounts' logins. Export first to keep your memory." }.into(),
                Width::Wide,
                lines(removed),
                vec![quiet("uninstall-cancel", "Cancel", cx)],
            ),
            Modal::AddCli(form) => parts(
                "Add a CLI".into(),
                "Claude Code and Codex are always here. Add any other CLI from npm, or with your own install command.".into(),
                Width::Form,
                render_add_cli(form, cx),
                vec![quiet("add-cli-cancel", "Cancel", cx)],
            ),
            Modal::Server(form) => parts(
                "Server".into(),
                format!("Your always-on Linux machine. Sessions there keep running when {} is closed or asleep.", crate::platform::this_computer()).into(),
                Width::Wide,
                crate::server_ui::render_server_dialog(ws, form, cx),
                vec![quiet("server-done", "Done", cx)],
            ),
        }
    }
}

/// The lines of a change of trust, each with what it is about under it: what moves in the same way
/// is told once, and the change's own project is in the title already.
fn trust_lines(change: &glasscode_core::trust::Change, lines: &[String]) -> Vec<(String, Vec<String>)> {
    let level = match change {
        glasscode_core::trust::Change::Level { project, .. } => Some(project.as_str()),
        _ => None,
    };
    let capital = |words: &str| {
        let mut letters = words.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
    };
    let mut told: Vec<(String, Vec<String>)> = Vec::new();
    for line in lines {
        // "It starts a session: asks until now, without asking from now on."
        let moved = line.strip_prefix("It ").and_then(|line| line.strip_suffix(" from now on.")).and_then(|line| line.split_once(": "));
        if let Some((what, moved)) = moved {
            let head = format!("{} from now on:", capital(moved));
            match told.iter_mut().find(|(line, _)| *line == head) {
                Some((_, all)) => all.push(capital(what)),
                None => told.push((head, vec![capital(what)])),
            }
            continue;
        }
        // "acme-3f9a1c: added, Standard" and "acme-3f9a1c: Trust level: Careful to Standard"
        match level.and_then(|key| line.strip_prefix(key)?.strip_prefix(": ")) {
            Some(own) if own.starts_with("added, ") => {}
            Some(own) => told.push((own.to_string(), Vec::new())),
            None => told.push((line.clone(), Vec::new())),
        }
    }
    told
}

/// What the main button of a change of trust says: the change itself.
fn trust_words(change: &glasscode_core::trust::Change) -> String {
    use glasscode_core::trust::Change;
    match change {
        Change::Level { level, .. } => return format!("Set to {}", level.label()),
        Change::AddCondition { .. } => "Add condition",
        Change::RemoveCondition { .. } => "Remove condition",
        Change::Intake { off: true, .. } => "Stop picking work",
        Change::Intake { .. } => "Change how it picks work",
        Change::AddDelegation { .. } => "Let the manager answer",
        Change::RemoveDelegation { .. } => "Take it back",
        Change::AddBrowserSite { .. } => "Allow this site",
        Change::RemoveBrowserSite { .. } => "Remove this site",
        Change::Playbook { on: true, .. } | Change::Schedule { on: true, .. } => "Switch on",
        Change::Playbook { .. } | Change::Schedule { .. } => "Switch off",
        Change::ApprovePlaybook { .. } | Change::ApproveSchedule { .. } => "Approve",
    }
    .to_string()
}

impl Workspace {
    /// `text` of the policy with each project's name where it has the project's key.
    fn with_project_names(&self, text: &str) -> String {
        let named = self.control.project_keys.iter().filter_map(|(id, key)| Some((key.to_string(), self.state.project(id)?.name.clone())));
        named.fold(text.to_string(), |text, (key, name)| text.replace(&key, &name))
    }

    /// The main button of the open dialog.
    fn modal_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.as_ref().filter(|modal| modal.main_action(self, cx).is_some_and(|main| main.can)) else { return };
        match modal {
            Modal::NewSession(_) => self.create_session_from_form(window, cx),
            Modal::Handoff(_) => self.perform_handoff(window, cx),
            Modal::RemoveWorktrees(_) => self.remove_selected_worktrees(window, cx),
            Modal::Switch => self.switch_go(window, cx),
            Modal::Rename(_) => self.rename_from_form(window, cx),
            Modal::StartTicket(_) => self.start_from_ticket(window, cx),
            Modal::AddCli(_) => self.add_cli_from_form(window, cx),
            Modal::ConfirmRemoveProject { project_id, .. } => {
                let id = project_id.clone();
                self.close_modal(window, cx);
                self.remove_project(&id, cx);
                self.show_toast("Removed the project from Glasscode. Its folder stays on disk.", cx);
            }
            Modal::ConfirmDeleteFilm { id, .. } => {
                let id = id.clone();
                self.close_modal(window, cx);
                self.film_delete(&id, window, cx);
            }
            Modal::PolicyChanged { live, .. } => {
                let live = live.clone();
                self.close_modal(window, cx);
                self.control_answer_policy(Some(live), cx);
            }
            Modal::ConfirmUninstall { .. } => {
                self.close_modal(window, cx);
                self.data_uninstall_now(cx);
            }
            Modal::AlwaysAllow { approval, policy, .. } => {
                let (id, policy) = (*approval, policy.clone());
                self.close_modal(window, cx);
                self.control_always_confirmed(id, policy, window, cx);
            }
            Modal::TrustChange(pending) => {
                let pending = (**pending).clone();
                self.close_modal(window, cx);
                self.trust_confirm(pending, cx);
            }
            Modal::Server(_) | Modal::Browser | Modal::MoveIn => {}
        }
    }
}

fn pick_account(ws: &Workspace, session: &Session, agent: AgentKind) -> Option<String> {
    let default = ws.state.default_account(agent).map(|a| a.id.clone());
    if agent == session.agent && default == session.account_id {
        ws.state
            .accounts_for(agent)
            .find(|a| Some(&a.id) != session.account_id.as_ref())
            .map(|a| a.id.clone())
            .or(default)
    } else {
        default
    }
}

/// A worktree as the New session dialog names it: its branch, or with no branch known (a folder
/// without git, or one git has not listed yet) its folder's name.
fn worktree_label(path: &std::path::Path, branch: &str) -> String {
    if branch.is_empty() {
        format!("⎇ {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()))
    } else {
        format!("⎇ {branch}")
    }
}

/// The list of accounts of the dialogs that pick one (`Keeps::list`).
const ACCOUNTS: &str = "dialog-accounts";

fn account_dropdown(
    ws: &Workspace,
    agent: AgentKind,
    selected: Option<&String>,
    current: Option<&String>,
    on_pick: impl Fn(&mut Workspace, String) + Clone + 'static,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let label = selected.and_then(|id| ws.state.account(id)).map(|a| a.display()).unwrap_or_else(|| format!("No {} account yet", agent.name()));
    let list = (ws.dialog.list() == Some(ACCOUNTS)).then(|| {
        let accounts = ws.state.accounts_for(agent).map(|account| {
            let id = account.id.clone();
            let notes = [
                account.plan.clone().filter(|plan| !plan.is_empty()),
                (ws.state.defaults.for_agent(agent) == Some(&account.id)).then(|| "default".to_string()),
                (current == Some(&account.id)).then(|| "in use here".to_string()),
            ];
            let notes = notes.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let pick = on_pick.clone();
            ui::menu_row(SharedString::from(format!("opt-{}", account.id)), account.label.clone(), (!notes.is_empty()).then(|| notes.into()), selected == Some(&account.id), true).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                pick(this, id.clone());
                this.dialog.set_list(None);
                cx.notify();
            }))
        });
        let accounts: Vec<_> = accounts.collect();
        ui::menu_box("dropdown-list")
            .w_full()
            .on_mouse_down_out(cx.listener(Workspace::press_beside_list))
            .when(!accounts.is_empty(), |d| d.children(accounts).child(ui::menu_line()))
            .child(ui::menu_row("opt-add", format!("Add another {} account…", agent.name()), None, false, true).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                // In Settings, and so the dialog closes.
                this.open_accounts(window, cx);
                if let Some(form) = this.settings.form.as_mut() {
                    form.adding = Some(agent);
                    crate::text_input::focus(&form.label, window, cx);
                }
            })))
            .into_any_element()
    });
    let field = div()
        .id(SharedString::from(format!("dropdown-{}", agent.name())))
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2p5()
        .h(theme::sz(34.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(if list.is_some() { theme::accent() } else { theme::border_strong() })
        .bg(theme::input())
        .cursor_pointer()
        .when(list.is_none(), |d| d.hover(|s| s.border_color(theme::faint())))
        .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
            this.toggle_list(ACCOUNTS, click);
            cx.notify();
        }))
        .child(ui::dot(theme::agent_color(agent)))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icons::icon(icons::CHEVRON_DOWN, theme::sz(12.), theme::sz(12.), theme::muted()));
    ui::list_below(field, list).into_any_element()
}

fn with_new_session_form(ws: &mut Workspace, f: impl FnOnce(&mut NewSessionForm)) {
    if let Some(Modal::NewSession(form)) = ws.modal.as_mut() {
        f(form);
    }
}

/// The dialog's project or machine changed: look again for the base and the PRs.
fn after_target_change(this: &mut Workspace, cx: &mut Context<Workspace>) {
    let searching = matches!(this.modal.as_ref(), Some(Modal::NewSession(f)) if f.review_mode || f.from_pr);
    with_new_session_form(this, |f| {
        f.pr_searched = None;
        f.pr_hits = None;
        f.pr_picked = None;
        f.fresh = None;
        f.fresh_for = None;
    });
    this.new_session_fetch_base(cx);
    if searching {
        this.pr_search_now(cx);
    }
    this.load_resume_list(cx);
}

fn with_handoff_form(ws: &mut Workspace, f: impl FnOnce(&mut HandoffForm)) {
    if let Some(Modal::Handoff(form)) = ws.modal.as_mut() {
        f(form);
    }
}

fn render_new_session(ws: &Workspace, form: &NewSessionForm, cx: &mut Context<Workspace>) -> AnyElement {
    // Projects, worktrees and accounts come from this Mac or from the server.
    let server = if form.on_server { ws.server.state.as_ref() } else { None };
    let project_list: Vec<glasscode_core::model::Project> = match server {
        Some(state) => state.projects.clone(),
        None => ws.state.projects.clone(),
    };
    let worktree_list: Vec<(PathBuf, String)> = match server {
        Some(state) => {
            let repo = project_list.iter().find(|p| p.id == form.project_id).and_then(|p| p.root.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            state.worktrees.get(&form.project_id).map(|l| l.iter().map(|w| (w.path.clone(), w.label(&repo))).collect()).unwrap_or_default()
        }
        None => ws.project_worktrees(&form.project_id),
    };
    let run_on = ws.server.config.as_ref().map(|_| {
        let name = ws.server.name();
        let connected = ws.server.connected();
        section("Run on").child(
            div()
                .flex()
                .gap_2()
                .child(
                    ui::choice_card("ns-run-mac", !form.on_server, crate::platform::this_computer_label(), format!("Stops while the {} sleeps", crate::platform::computer()))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            // The person chose: the next new session starts here too.
                            if this.state.prefs.choose_run_on(false) {
                                this.save();
                            }
                            let project = this.active_session().map(|s| s.project_id.clone()).or_else(|| this.state.projects.first().map(|p| p.id.clone()));
                            let account = this.state.default_account(AgentKind::Claude).map(|a| a.id.clone());
                            with_new_session_form(this, |f| {
                                f.on_server = false;
                                f.agent = AgentKind::Claude;
                                f.account_id = account;
                                f.existing = None;
                                if let Some(project) = project {
                                    f.project_id = project;
                                }
                            });
                            after_target_change(this, cx);
                            cx.notify();
                        })),
                )
                .child(
                    ui::choice_card(
                        "ns-run-server",
                        form.on_server,
                        name.clone(),
                        if connected { format!("Keeps running when {} is closed", crate::platform::this_computer()) } else { "Not connected".to_string() },
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        if !this.server.connected() {
                            this.open_server_dialog(window, cx);
                            return;
                        }
                        // The server's counterpart of the project picked here, else its first.
                        let picked = match this.modal.as_ref() {
                            Some(Modal::NewSession(f)) => f.project_id.clone(),
                            _ => String::new(),
                        };
                        let target = server_counterpart(this, &picked).or_else(|| {
                            let server = this.server.state.as_ref()?;
                            Some((server.projects.first()?.id.clone(), server.defaults.claude.clone()))
                        });
                        let Some((project, account)) = target else {
                            this.open_server_dialog(window, cx);
                            return;
                        };
                        // The person chose: the next new session starts on the server too.
                        if this.state.prefs.choose_run_on(true) {
                            this.save();
                        }
                        with_new_session_form(this, |f| aim_at_server(f, project, account));
                        after_target_change(this, cx);
                        cx.notify();
                    })),
                ),
        )
    });

    let projects: Vec<AnyElement> = project_list
        .iter()
        .map(|project| {
            let id = project.id.clone();
            ui::chip(
                SharedString::from(format!("ns-project-{}", project.id)),
                project.id == form.project_id,
                project.name.clone(),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let id = id.clone();
                let plain_root = (!this.is_git_project(&id)).then(|| this.state.project(&id).map(|p| p.root.clone())).flatten();
                with_new_session_form(this, |f| {
                    f.project_id = id;
                    f.existing = plain_root.clone();
                    if plain_root.is_some() {
                        f.new_worktree = false;
                        f.from_pr = false;
                        f.choose_worktree = false;
                    }
                });
                after_target_change(this, cx);
                cx.notify();
            }))
            .into_any_element()
        })
        .collect();

    let worktrees: Vec<AnyElement> = worktree_list
        .iter()
        .cloned()
        .map(|(path, branch)| {
            let selected = form.existing.as_ref() == Some(&path);
            ui::chip(SharedString::from(format!("ns-wt-{}", path.display())), selected, worktree_label(&path, &branch))
                .font_family(theme::MONO_FONT)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let path = path.clone();
                    with_new_session_form(this, |f| f.existing = Some(path));
                    this.load_resume_list(cx);
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect();

    // Which GitHub account new work in this project pushes and uses `gh` as. Shown for a local
    // GitHub project when there is more than one account, so it can be set the first time here.
    let github_accounts: Vec<AnyElement> = if form.on_server || !ws.is_git_project(&form.project_id) {
        Vec::new()
    } else if let Some(list) = ws.github.list.as_ref().filter(|l| l.len() > 1) {
        let chosen = ws.github_account_for(&form.project_id);
        let default = ws.state.github.default.clone();
        list.iter()
            .map(|account| {
                let login = account.login.clone();
                let selected = chosen.as_deref() == Some(login.as_str());
                let label = if default.as_deref() == Some(login.as_str()) { format!("{login}  · default") } else { login.clone() };
                let project_id = form.project_id.clone();
                ui::chip(SharedString::from(format!("ns-gh-{login}")), selected, label)
                    .when(!account.ok, |c| c.opacity(0.6))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_project_github(&project_id, Some(login.clone()), cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    } else {
        Vec::new()
    };

    let agents: Vec<AnyElement> = [
        (AgentKind::Claude, "Claude Code on one of your Claude plans"),
        (AgentKind::Codex, "Codex CLI on one of your ChatGPT plans"),
        (AgentKind::Shell, "Plain terminal, no agent"),
    ]
    .into_iter()
    .filter(|(agent, _)| !(form.review_mode && *agent == AgentKind::Shell))
    .map(|(agent, detail)| {
        ui::choice_card(
            SharedString::from(format!("ns-agent-{}", agent.name())),
            form.agent == agent,
            agent.name(),
            detail,
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            let on_server = matches!(this.modal.as_ref(), Some(Modal::NewSession(f)) if f.on_server);
            let account = if on_server {
                this.server.state.as_ref().and_then(|s| s.defaults.for_agent(agent).cloned())
            } else {
                this.state.default_account(agent).map(|a| a.id.clone())
            };
            with_new_session_form(this, |f| {
                f.agent = agent;
                f.account_id = account;
            });
            this.load_resume_list(cx);
            cx.notify();
        }))
        .into_any_element()
    })
    .collect();

    let preview = {
        let project = project_list.iter().find(|p| p.id == form.project_id);
        let mut lines = Vec::new();
        if form.on_server {
            lines.push(format!("ssh {}   # glasscoded runs it in tmux, so it keeps running", ws.server.config.as_ref().map(|c| c.ssh_target.clone()).unwrap_or_default()));
        }
        let folder = project.map(|p| git::slug(&p.name)).unwrap_or_default();
        let default = form.fresh.as_ref().map(|f| f.branch.clone()).unwrap_or_else(|| "main".into());
        if form.review_mode {
            match &form.pr_picked {
                Some(pr) => {
                    lines.push(format!("git fetch origin pull/{n}/head   # the PR's latest commit, forks too", n = pr.number));
                    lines.push(format!("git worktree add ~/.glasscode/worktrees/{folder}/review-{n} review/{n}", n = pr.number));
                }
                None => lines.push("# pick the pull request to review".into()),
            }
        } else if form.from_pr {
            match &form.pr_picked {
                Some(pr) if pr.same_repo => {
                    lines.push(format!("git fetch origin {}", pr.head));
                    lines.push(format!("git worktree add ~/.glasscode/worktrees/{folder}/{} {}", git::slug(&pr.head), pr.head));
                }
                Some(pr) => {
                    lines.push(format!("git fetch origin pull/{n}/head   # a fork's PR", n = pr.number));
                    lines.push(format!("git worktree add ~/.glasscode/worktrees/{folder}/pr-{n} -b pr/{n}", n = pr.number));
                }
                None => lines.push("# pick the pull request to carry on with".into()),
            }
        } else if form.new_worktree {
            let branch = form.branch.read(cx).text();
            let base = if ws.state.prefs.fresh_main_off && !form.on_server {
                form.fresh.as_ref().map(|f| f.base.clone()).unwrap_or_else(|| default.clone())
            } else {
                lines.push(format!("git fetch origin {default}"));
                format!("origin/{default}")
            };
            // The folder the project's settings file names, as `add_worktree` makes it.
            let template = project.and_then(|p| ws.project_file(&p.id)).and_then(|l| l.settings.worktree_folder.as_deref());
            let rel = glasscode_core::project_settings::worktree_dir(std::path::Path::new(""), project.map(|p| p.name.as_str()).unwrap_or_default(), &branch, template);
            lines.push(format!("git worktree add ~/.glasscode/worktrees/{} -b {} {base}", rel.to_string_lossy().replace('\\', "/"), branch));
        } else if let Some(path) = &form.existing {
            lines.push(format!("cd {}", path.display()));
        }
        let account = form.account_id.as_deref().and_then(|id| ws.state.account(id));
        match form.agent {
            // The server starts its own shell there.
            AgentKind::Shell if form.on_server => lines.push("zsh -l".into()),
            AgentKind::Shell => lines.push(shell_line()),
            agent => {
                let var = if agent == AgentKind::Claude { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" };
                let program = if agent == AgentKind::Claude { "claude" } else { "codex" };
                let command = match (&form.resume, agent) {
                    (Some(c), AgentKind::Claude) => format!("{program} --resume {}", c.id),
                    (Some(c), _) => format!("{program} resume {}", c.id),
                    (None, _) => program.to_string(),
                };
                match account.and_then(Account::config_dir) {
                    Some(dir) => lines.push(format!("{var}={} {command}", dir.display())),
                    None => lines.push(command),
                }
            }
        }
        lines
    };

    let compact_worktree = (!form.new_worktree && !form.choose_worktree)
        .then(|| form.existing.clone())
        .flatten()
        .map(|path| {
            let label = worktree_list
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(p, branch)| worktree_label(p, branch))
                .unwrap_or_else(|| format!("⎇ {}", path.display()));
            section("Worktree").child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ui::chip("ns-wt-current", true, label).font_family(theme::MONO_FONT))
                    .child(
                        div()
                            .id("ns-wt-change")
                            .text_size(theme::sz(12.5))
                            .text_color(theme::link())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                with_new_session_form(this, |f| f.choose_worktree = true);
                                cx.notify();
                            }))
                            .child("Change…"),
                    ),
            )
        });

    let default_name = form.fresh.as_ref().map(|f| f.branch.clone()).unwrap_or_else(|| "main".into());
    let server_name = form.on_server.then(|| ws.server.name());
    let start_from = section("Start from")
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    ui::choice_card(
                        "ns-new-wt",
                        form.new_worktree && !form.from_pr,
                        if ws.state.prefs.fresh_main_off { default_name.clone() } else { format!("Latest {default_name}") },
                        if ws.state.prefs.fresh_main_off { format!("A new branch from it, as it is on {}", crate::platform::this_computer()) } else { "A new branch from it, fetched first".to_string() },
                    ).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        with_new_session_form(this, |f| {
                            f.new_worktree = true;
                            f.from_pr = false;
                        });
                        this.load_resume_list(cx);
                        cx.notify();
                    })),
                )
                .child(
                    ui::choice_card("ns-from-pr", form.from_pr, "A pull request", "Carry on with a PR on its latest code").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        with_new_session_form(this, |f| {
                            f.from_pr = true;
                            f.new_worktree = true;
                        });
                        if let Some(Modal::NewSession(f)) = this.modal.as_ref() {
                            crate::text_input::focus(&f.pr_query, window, cx);
                        }
                        this.pr_search_now(cx);
                        cx.notify();
                    })),
                )
                .child(
                    ui::choice_card("ns-existing-wt", !form.new_worktree && !form.from_pr, "Existing worktree", "Reuse a folder already checked out").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        with_new_session_form(this, |f| {
                            f.new_worktree = false;
                            f.from_pr = false;
                        });
                        this.load_resume_list(cx);
                        cx.notify();
                    })),
                ),
        )
        .when(form.new_worktree && !form.from_pr, |d| {
            d.child(crate::session_start::base_note(form, server_name.clone(), !ws.state.prefs.fresh_main_off)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(dialog_frame::label("Branch name"))
                    .child(form.branch.clone()),
            )
        })
        .when(form.from_pr, |d| {
            d.child(crate::session_start::render_pr_picker(form, cx)).when_some(form.pr_picked.as_ref(), |d, pr| {
                d.child(div().text_size(theme::sz(12.)).text_color(theme::muted()).child(if pr.same_repo {
                    format!("Works on {} at its latest commit; pushing updates the PR. Uncommitted changes in a worktree already on it are kept.", pr.head)
                } else {
                    format!("A fork's PR: checked out as pr/{} at its latest commit (pushing goes to your own branch).", pr.number)
                }))
            })
        })
        .when(!form.new_worktree && !form.from_pr, |d| d.child(div().flex().flex_wrap().gap_1p5().children(worktrees)));
    let review = section("Pull request to review")
        .child(crate::session_start::render_pr_picker(form, cx))
        .when_some(form.pr_picked.as_ref(), |d, pr| {
            d.child(div().text_size(theme::sz(12.)).text_color(theme::muted()).child(format!(
                "Checked out as review/{} at the PR's latest commit, and refreshed when the author pushes. The agent never pushes here.",
                pr.number
            )))
        });

    div()
        .flex()
        .flex_col()
        .gap_4()
        .when_some(run_on, |d, run_on| d.child(run_on))
        .child(section("Project").child(div().flex().flex_wrap().gap_1p5().children(projects)))
        .when(!github_accounts.is_empty(), |d| d.child(section("GitHub account").child(div().flex().flex_col().gap_1().child(div().flex().flex_wrap().gap_1p5().children(github_accounts)).child(div().text_size(theme::sz(12.)).text_color(theme::muted()).child("Who this project's sessions push and use gh as. You can change it later in the project's ⋯ menu.")))))
        .when(true, |d| {
            let plain = !ws.is_git_project(&form.project_id);
            let set_up = form.project_id.clone();
            d.when(!plain, |d| d.when_some(compact_worktree, |d, compact| d.child(compact)).when(form.new_worktree || form.from_pr || form.choose_worktree || form.existing.is_none(), |d| d.child(start_from)))
                .when(plain, |d| {
                    d.child(
                        section("Folder").child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(div().flex_1().text_size(theme::sz(12.5)).text_color(theme::muted()).child("This folder has no git, so the session works in the folder itself. Set up git to give each session its own worktree."))
                                .child(ui::button("ns-set-up-git", "Set up git").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.set_up_git(&set_up, cx);
                                    with_new_session_form(this, |f| f.existing = None);
                                    cx.notify();
                                }))),
                        ),
                    )
                })
        })
        .child(section("Who drives it").child(div().flex().gap_2().children(agents)))
        .when(!form.review_mode && !form.new_worktree && !form.from_pr && form.agent.uses_accounts(), |d| d.child(render_resume_list(ws, form, cx)))
        .when(form.agent.uses_accounts() && server.is_some(), |d| {
            let agent = form.agent;
            let state = server.expect("checked");
            let chips: Vec<AnyElement> = state
                .accounts
                .iter()
                .filter(|a| a.agent == agent)
                .map(|account| {
                    let id = account.id.clone();
                    let signed = state.signed_in.get(&account.id).copied().unwrap_or(false);
                    ui::chip(
                        SharedString::from(format!("ns-server-account-{}", account.id)),
                        form.account_id.as_deref() == Some(account.id.as_str()),
                        if signed { account.display() } else { format!("{} (not signed in)", account.display()) },
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let id = id.clone();
                        with_new_session_form(this, |f| f.account_id = Some(id));
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect();
            d.child(section(format!("{} account on {}", agent.name(), ws.server.name())).child(div().flex().flex_wrap().gap_1p5().children(chips)))
        })
        .when(form.agent.uses_accounts() && server.is_none(), |d| {
            let agent = form.agent;
            d.child(section(format!("{} account", agent.name())).child(account_dropdown(
                ws,
                agent,
                form.account_id.as_ref(),
                None,
                |this, id| with_new_session_form(this, |f| f.account_id = Some(id)),
                cx,
            )))
        })
        .when(!form.review_mode, |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(dialog_frame::label("Session name (optional)"))
                    .child(form.name.clone()),
            )
        })
        .child(
            // In one line: where it runs, who it pushes as and what comes with it.
            div()
                .px_3()
                .py_2p5()
                .rounded_full()
                .bg(theme::hover())
                .text_size(theme::sz(13.))
                .text_color(theme::text_soft())
                .child(new_session_note(ws, form, &project_list)),
        )
        .child(command_preview(preview))
        .into_any_element()
}

/// The server's project for a project here, with the server's default account for Claude: the
/// one at the same place under home, else the same name and folder (as the moves find it).
pub fn server_counterpart(ws: &Workspace, project_id: &str) -> Option<(String, Option<String>)> {
    let server = ws.server.state.as_ref()?;
    let here = ws.state.project(project_id)?;
    let server_home = ws.server.client.as_ref()?.hello.home.clone();
    let root = glasscode_core::sync::map_path(&here.root, &glasscode_core::paths::home(), &server_home, &here.name, None);
    let found = server.projects.iter().find(|p| p.root == root).or_else(|| server.projects.iter().find(|p| p.name == here.name && p.root.file_name() == here.root.file_name()))?;
    Some((found.id.clone(), server.defaults.claude.clone()))
}

/// Aim the new-session form at the server: its project, its default account, Claude, and a new
/// or chosen worktree there (a worktree picked on this Mac is not on the server).
pub fn aim_at_server(form: &mut NewSessionForm, project: String, account: Option<String>) {
    form.on_server = true;
    form.agent = AgentKind::Claude;
    form.account_id = account;
    form.project_id = project;
    form.existing = None;
    form.choose_worktree = true;
}

/// "Runs on this Mac and stays in sync on devbox · GitHub: your-account · …"
fn new_session_note(ws: &Workspace, form: &NewSessionForm, projects: &[glasscode_core::model::Project]) -> String {
    let project = projects.iter().find(|p| p.id == form.project_id);
    let mut parts = Vec::new();
    parts.push(match (form.on_server, ws.server.config.is_some()) {
        (true, _) => format!("Runs on {}, and keeps running while {} sleeps", ws.server.name(), crate::platform::this_computer()),
        // The person last chose the server, but it is not connected: this Mac, and it says so.
        (false, true) if ws.state.prefs.new_on_server && !ws.server.connected() => {
            format!("Runs on {}: {} is not connected (new sessions start there again once it is)", crate::platform::this_computer(), ws.server.name())
        }
        (false, true) => format!("Runs on {} and stays in sync on {}", crate::platform::this_computer(), ws.server.name()),
        (false, false) => format!("Runs on {}", crate::platform::this_computer()),
    });
    if let Some(login) = ws.github_account_for(&form.project_id) {
        let whose = match project {
            Some(p) if p.github_account.is_some() => format!("{}'s account", p.name),
            _ => "the default".to_string(),
        };
        parts.push(format!("GitHub: {login} ({whose})"));
    }
    if form.agent != AgentKind::Shell && !form.on_server {
        parts.push("the browser tools come with it".to_string());
    }
    parts.join(" · ")
}

fn ago(time: std::time::SystemTime) -> String {
    let minutes = time.elapsed().map(|d| d.as_secs() / 60).unwrap_or(0);
    match minutes {
        0..=1 => "just now".into(),
        2..=59 => format!("{minutes} min ago"),
        60..=119 => "1 hour ago".into(),
        120..=1439 => format!("{} hours ago", minutes / 60),
        1440..=2879 => "yesterday".into(),
        _ => format!("{} days ago", minutes / 1440),
    }
}

/// Start fresh, or pick an earlier conversation of this worktree to resume.
fn render_resume_list(ws: &Workspace, form: &NewSessionForm, cx: &mut Context<Workspace>) -> AnyElement {
    let agent = form.agent;
    let radio = |selected: bool| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .mt(theme::sz(2.))
            .size(theme::sz(14.))
            .rounded_full()
            .border_1()
            .border_color(if selected { theme::accent() } else { theme::faint() })
            .when(selected, |d| d.child(div().size(theme::sz(6.)).rounded_full().bg(theme::accent())))
    };
    let row = |id: SharedString, selected: bool| {
        div()
            .id(id)
            .flex()
            .items_start()
            .gap_2p5()
            .px_2p5()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(if selected { theme::accent() } else { theme::border() })
            .bg(if selected { theme::hover() } else { theme::raised() })
            .cursor_pointer()
            .hover(|s| s.border_color(theme::faint()))
            .child(radio(selected))
    };
    let mut rows: Vec<AnyElement> = vec![
        row("resume-new".into(), form.resume.is_none())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                with_new_session_form(this, |f| f.resume = None);
                cx.notify();
            }))
            .child(div().text_color(theme::text_strong()).child("Start a new conversation"))
            .into_any_element(),
    ];
    match &form.history {
        None => rows.push(
            div().px_1().text_size(theme::sz(12.)).text_color(theme::faint()).child(format!("Looking for earlier {} conversations in this worktree…", agent.name())).into_any_element(),
        ),
        Some(list) if list.is_empty() => rows.push(
            div().px_1().text_size(theme::sz(12.)).text_color(theme::faint()).child(format!("No earlier {} conversations in this worktree.", agent.name())).into_any_element(),
        ),
        Some(list) => {
            let shown = if form.history_all { list.len() } else { list.len().min(5) };
            for (index, conversation) in list.iter().take(shown).enumerate() {
                let selected = form.resume.as_ref().is_some_and(|r| r.id == conversation.id);
                let (open_in, account) = if form.on_server {
                    let state = ws.server.state.as_ref();
                    (
                        state.and_then(|s| s.sessions.iter().find(|r| r.session.agent_session_id.as_deref() == Some(conversation.id.as_str()))).map(|r| format!("server:{}", r.session.id)),
                        state.and_then(|s| s.accounts.iter().find(|a| a.id == conversation.account_id)).map(|a| a.label.clone()).unwrap_or_else(|| conversation.account_id.clone()),
                    )
                } else {
                    (
                        ws.state.sessions.iter().find(|s| s.agent_session_id.as_deref() == Some(conversation.id.as_str())).map(|s| s.id.clone()),
                        ws.state.account(&conversation.account_id).map(|a| a.label.clone()).unwrap_or_else(|| conversation.account_id.clone()),
                    )
                };
                let picked = conversation.clone();
                let is_open = open_in.is_some();
                let mut meta = vec![ago(conversation.updated), account];
                if is_open {
                    meta.push("open in a tab".into());
                }
                rows.push(
                    row(SharedString::from(format!("resume-{index}")), selected)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if let Some(session) = &open_in {
                                // Two terminals on one conversation would write over each other.
                                this.modal = None;
                                match session.strip_prefix("server:") {
                                    Some(id) => this.open_server_session(id, window, cx),
                                    None => this.open_session(session, window, cx),
                                }
                                return;
                            }
                            let picked = picked.clone();
                            with_new_session_form(this, |f| {
                                f.account_id = Some(picked.account_id.clone());
                                f.resume = Some(picked);
                            });
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text_strong()).child(conversation.title.clone()))
                                .when_some(conversation.last_prompt.clone(), |d, last| {
                                    d.child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::sz(12.)).text_color(theme::muted()).child(format!("Last: {last}")))
                                }),
                        )
                        .child(div().flex_none().text_size(theme::sz(11.5)).text_color(if is_open { theme::codex() } else { theme::faint() }).child(meta.join(" · ")))
                        .into_any_element(),
                );
            }
            if list.len() > shown {
                rows.push(
                    div()
                        .id("resume-more")
                        .px_1()
                        .text_size(theme::sz(12.))
                        .text_color(theme::link())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            with_new_session_form(this, |f| f.history_all = true);
                            cx.notify();
                        }))
                        .child(format!("Show {} more", list.len() - shown))
                        .into_any_element(),
                );
            }
        }
    }
    section("Conversation").child(div().flex().flex_col().gap_1p5().children(rows)).into_any_element()
}

/// What a shell session starts here, as the preview shows it: `zsh -l`, `powershell -NoLogo`.
fn shell_line() -> String {
    // Kept: on Windows the shell is found on PATH, which is too slow for each frame.
    static LINE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let shell = glasscode_core::sys::default_shell();
        let program = std::path::Path::new(&shell.program);
        let name = if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { program.file_stem() } else { program.file_name() };
        let name = name.map_or_else(|| shell.program.clone(), |n| n.to_string_lossy().into_owned());
        std::iter::once(name).chain(shell.session_args).collect::<Vec<_>>().join(" ")
    });
    LINE.clone()
}

fn command_preview(lines: Vec<String>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme::border())
        .bg(theme::bg())
        .child(dialog_frame::label("Glasscode will run"))
        .children(lines.into_iter().map(|line| {
            div()
                .font_family(theme::MONO_FONT)
                .text_size(theme::sz(11.5))
                .text_color(theme::text_soft())
                .child(format!("$ {line}"))
        }))
        .into_any_element()
}

fn new_session_action(form: &NewSessionForm) -> MainAction {
    let pull_request = form.review_mode || form.from_pr;
    if form.busy {
        return MainAction::new(if pull_request { "Fetching the pull request…" } else { "Creating the worktree…" }).when(false);
    }
    let agent = form.agent.name();
    let label = match (&form.pr_picked, pull_request) {
        (None, true) => return MainAction::new("Pick a pull request").when(false),
        (Some(pr), true) if form.review_mode => format!("Start review of #{}", pr.number),
        (Some(pr), true) => format!("Start {agent} on #{}", pr.number),
        _ if form.agent == AgentKind::Shell => "Open terminal".to_string(),
        _ if form.resume.is_some() && !form.new_worktree => format!("Resume {agent} conversation"),
        _ if form.on_server => format!("Start {agent} on the server"),
        _ => format!("Start {agent} session"),
    };
    MainAction::new(label)
}

fn render_handoff(ws: &Workspace, form: &HandoffForm, cx: &mut Context<Workspace>) -> AnyElement {
    let Some(session) = ws.state.session(&form.session_id) else {
        return div().child("This session is gone.").into_any_element();
    };
    let from_account = session.account_id.as_deref().and_then(|id| ws.state.account(id));
    let same_agent = form.to_agent == session.agent;
    let agents: Vec<AnyElement> = [AgentKind::Claude, AgentKind::Codex]
        .into_iter()
        .map(|agent| {
            let detail = if agent == session.agent {
                "Same agent, another account"
            } else if agent == AgentKind::Codex {
                "Hand the work to Codex"
            } else {
                "Hand the work to Claude"
            };
            ui::choice_card(
                SharedString::from(format!("ho-agent-{}", agent.name())),
                form.to_agent == agent,
                agent.name(),
                detail,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let account = this
                    .active_session()
                    .cloned()
                    .and_then(|s| pick_account(this, &s, agent));
                with_handoff_form(this, |f| {
                    f.to_agent = agent;
                    f.to_account = account;
                });
                cx.notify();
            }))
            .into_any_element()
        })
        .collect();
    fn check(
        id: &'static str,
        checked: bool,
        title: &str,
        detail: String,
        toggle: fn(&mut HandoffForm),
        cx: &mut Context<Workspace>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .items_start()
            .gap_2p5()
            .py_1p5()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                with_handoff_form(this, toggle);
                cx.notify();
            }))
            .child(ui::checkbox(SharedString::from(format!("{id}-box")), checked).mt_0p5())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_color(theme::text()).child(title.to_string()))
                    .child(div().text_size(theme::sz(12.)).text_color(theme::muted()).child(detail)),
            )
    }
    let changes = ws.changes.len();
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .bg(theme::input())
                .child(dialog_frame::label("From").flex_none())
                .child(ui::dot(theme::agent_color(session.agent)))
                .child(
                    div().max_w(gpui::relative(0.5)).truncate().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "{} · {}",
                        session.agent.name(),
                        from_account.map(|a| a.display()).unwrap_or_default()
                    )),
                )
                .child(icons::icon(icons::BRANCH, theme::sz(13.), theme::sz(13.), theme::muted()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::MONO_FONT)
                        .text_size(theme::sz(11.5))
                        .text_color(theme::muted())
                        .child(session.branch.clone()),
                ),
        )
        .child(section("Continue with").child(div().flex().gap_2().children(agents)))
        .child(section(format!("{} account", form.to_agent.name())).child(account_dropdown(
            ws,
            form.to_agent,
            form.to_account.as_ref(),
            session.account_id.as_ref(),
            |this, id| with_handoff_form(this, |f| f.to_account = Some(id)),
            cx,
        )))
        .when(same_agent, |d| {
            d.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(theme::input())
                    .text_color(theme::text_soft())
                    .child("Same agent: the whole conversation moves to the other account as it is and resumes there."),
            )
        })
        .when(!same_agent, |d| {
            d.child(
                section("Carry over")
                    .child(check(
                        "ho-transcript",
                        form.include_transcript,
                        "Previous conversation",
                        "The next agent reads what it needs from it".into(),
                        |f| f.include_transcript = !f.include_transcript,
                        cx,
                    ))
                    .child(check(
                        "ho-diff",
                        form.include_diff,
                        "Uncommitted changes",
                        match changes {
                            0 => "Nothing has changed in this worktree".to_string(),
                            1 => "1 changed file in this worktree".to_string(),
                            _ => format!("{changes} changed files in this worktree"),
                        },
                        |f| f.include_diff = !f.include_diff,
                        cx,
                    ))
                    .child(check(
                        "ho-terminal",
                        form.include_terminal,
                        "Last screen of the session",
                        "Recent output, so it sees where things stopped".into(),
                        |f| f.include_terminal = !f.include_terminal,
                        cx,
                    )),
            )
            .child(section("Note for the next agent (optional)").child(form.note.clone()))
            .child(
                section("Open in").child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            ui::choice_card("ho-same-tab", !form.new_tab, "This tab", "The tab switches over and keeps its history")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    with_handoff_form(this, |f| f.new_tab = false);
                                    cx.notify();
                                })),
                        )
                        .child(
                            ui::choice_card("ho-new-tab", form.new_tab, "New tab", "Keep the original session open beside it")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    with_handoff_form(this, |f| f.new_tab = true);
                                    cx.notify();
                                })),
                        ),
                ),
            )
        })
        .into_any_element()
}

fn handoff_action(ws: &Workspace, form: &HandoffForm) -> MainAction {
    let Some(session) = ws.state.session(&form.session_id) else { return MainAction::new("This session is gone").when(false) };
    let same_agent = session.agent == form.to_agent;
    if form.to_account.is_none() {
        MainAction::new(format!("Add a {} account first", form.to_agent.name())).when(false)
    } else if same_agent && session.account_id == form.to_account {
        MainAction::new("Already on this account").when(false)
    } else if same_agent {
        MainAction::new("Switch account")
    } else {
        MainAction::new(format!("Hand off to {}", form.to_agent.name()))
    }
}

/// The Claude and Codex accounts, one card each, with adding another.
pub(crate) fn account_groups(ws: &Workspace, form: &AccountsForm, cx: &mut Context<Workspace>) -> Vec<AnyElement> {
    use crate::settings_ui::{group, row, row_with};
    let mut groups: Vec<AnyElement> = Vec::new();
    for agent in [AgentKind::Claude, AgentKind::Codex] {
        let accounts: Vec<Account> = ws.state.accounts_for(agent).cloned().collect();
        let mut rows: Vec<gpui::Div> = Vec::new();
        for account in &accounts {
            let is_default = ws.state.defaults.for_agent(agent) == Some(&account.id);
            let used = ws
                .state
                .sessions
                .iter()
                .filter(|s| s.account_id.as_deref() == Some(account.id.as_str()))
                .count();
            let folder = account.effective_dir();
            let default_id = account.id.clone();
            let login_id = account.id.clone();
            let remove_id = account.id.clone();
            let title = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).text_color(theme::text()).child(account.label.clone()))
                .when_some(account.plan.clone(), |d, plan| d.child(ui::badge(plan, theme::text_soft())))
                // On glass a badge's words are `text`, not the accent (Amber on light glass is faint).
                .when(is_default, |d| d.child(ui::badge("Default for new sessions", theme::text())));
            let used_text = match used {
                0 => "Not used".to_string(),
                1 => "Used by 1 session".to_string(),
                n => format!("Used by {n} sessions"),
            };
            // Signed in: the login's file is there (known at once); who and what, once its CLI
            // has answered in the background.
            let said = form.logins.get(&account.id);
            let signed_in = said.map_or_else(|| glasscode_core::discover::signed_in(account), |s| s.signed_in);
            let signing = form.signin.as_ref().is_some_and(|s| s.account_id == account.id && s.failed.is_none());
            let login_text = match (signed_in, said) {
                (true, Some(s)) => match (&s.who, &s.kind) {
                    (Some(who), Some(kind)) => format!("Signed in as {who} · {kind}"),
                    (Some(who), None) => format!("Signed in as {who}"),
                    (None, Some(kind)) => format!("Signed in with {kind}"),
                    (None, None) => "Signed in".to_string(),
                },
                (true, None) => "Signed in".to_string(),
                (false, _) => "Not signed in".to_string(),
            };
            let out_id = account.id.clone();
            let buttons = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .when(!is_default, |d| {
                    d.child(ui::button(SharedString::from(format!("default-{default_id}")), "Make default").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.state.defaults.set(agent, Some(default_id.clone()));
                            this.save();
                            cx.notify();
                        }),
                    ))
                })
                .when(!signing, |d| {
                    // The one thing to do on an account that is not signed in; a quiet choice on one that is.
                    let id = SharedString::from(format!("login-{login_id}"));
                    let button = if signed_in { ui::button(id, "Sign in again") } else { ui::primary_button(id, "Sign in") };
                    d.child(button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_login(&login_id, window, cx))))
                })
                .when(signed_in && !signing, |d| {
                    d.child(ui::button(SharedString::from(format!("logout-{out_id}")), "Sign out").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.account_sign_out(&out_id, cx))))
                })
                .when(used == 0, |d| {
                    d.child(ui::button(SharedString::from(format!("remove-{remove_id}")), "Remove").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_account(&remove_id, cx)),
                    ))
                })
                .into_any_element();
            let title = title.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sz(6.))
                    .text_size(theme::sz(12.))
                    .text_color(theme::text_soft())
                    .child(ui::dot(if signed_in { theme::added() } else { theme::faint() }))
                    .child(login_text),
            );
            rows.push(row_with(title, format!("{used_text} · {}", crate::settings_ui::tilde(&folder)), Some(buttons)));
            if let Some(signin) = form.signin.as_ref().filter(|s| s.account_id == account.id) {
                rows.push(signin_row(signin, account, form, cx));
            }
        }
        if form.adding == Some(agent) {
            // The new account's fields as a row of the card: its words, then the two fields of
            // one width and the buttons under them.
            rows.push(
                crate::settings_ui::card(format!("A new {} account", agent.name()), "Its name in Glasscode, and its plan if you want it shown. Then you sign in in your browser.")
                    .body(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme::sz(8.))
                            .child(crate::settings_ui::field(&form.label))
                            .child(crate::settings_ui::field(&form.plan))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(theme::sz(8.))
                                    .child(ui::primary_button("add-confirm", format!("Add and sign in with {}", agent.name())).on_click(
                                        cx.listener(|this, _: &ClickEvent, window, cx| this.add_account_from_form(window, cx)),
                                    ))
                                    .child(ui::button("add-cancel", "Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        if let Some(form) = this.settings.form.as_mut() {
                                            form.adding = None;
                                        }
                                        cx.notify();
                                    }))),
                            ),
                    )
                    .into_row(),
            );
        } else {
            rows.push(row(
                format!("Add another {} account", agent.name()),
                "You sign in in your browser; the official CLI keeps the login",
                Some(
                    ui::button(SharedString::from(format!("add-{}", agent.name())), "Add…")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if let Some(form) = this.settings.form.as_mut() {
                                form.adding = Some(agent);
                                form.label.update(cx, |i, cx| i.set_text("", cx));
                                form.plan.update(cx, |i, cx| i.set_text("", cx));
                                crate::text_input::focus(&form.label, window, cx);
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            ));
        }
        let signed_in = match accounts.len() {
            1 => "1 account; each session runs on one, new sessions on the default".to_string(),
            n => format!("{n} accounts; each session runs on one, new sessions on the default"),
        };
        groups.push(group(&format!("{} accounts", agent.name()), &signed_in, rows));
    }

    groups
}

/// Under an account while it signs in: what to do in the browser, the link again, a field for a
/// code, Cancel; or why it did not work, and the ways on from there.
fn signin_row(signin: &SignIn, account: &Account, form: &AccountsForm, cx: &mut Context<Workspace>) -> gpui::Div {
    let quiet = "Glasscode never sees your password or your tokens: the official CLI signs in, in this account's own folder.";
    if let Some(why) = &signin.failed {
        let (again, terminal) = (account.id.clone(), account.id.clone());
        return crate::settings_ui::card(format!("{} did not sign in", account.label), why.clone())
            .body(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::sz(8.))
                    .child(ui::primary_button("signin-again", "Try again").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_login(&again, window, cx))))
                    // The way from before: the CLI itself, in a terminal here.
                    .child(ui::button("signin-terminal", "Sign in in a terminal instead").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_login_terminal(&terminal, window, cx))))
                    .child(ui::button("signin-close", "Close").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.signin_cancel(cx)))),
            )
            .into_row();
    }
    let link = signin.url.clone();
    let copy = signin.url.clone();
    let waiting = div()
        .flex()
        .items_center()
        .gap(theme::sz(8.))
        .text_size(theme::sz(13.))
        .text_color(theme::text())
        .child(crate::motion::spinner("signin-spinner", 14., theme::text_soft()))
        .child(if signin.url.is_some() { "Waiting for you in the browser…" } else { "Opening your browser…" });
    let actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::sz(8.))
        .when_some(link, |d, url| d.child(ui::button("signin-open", "Open the page again").on_click(move |_: &ClickEvent, _, cx| crate::center::open_url(&url, cx))))
        .when_some(copy, |d, url| {
            d.child(ui::button("signin-copy", "Copy the link").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                this.show_toast("The sign-in link is copied", cx);
            })))
        })
        .child(ui::button("signin-cancel", "Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.signin_cancel(cx))));
    let code = signin.wants_code.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(theme::sz(6.))
            .pt(theme::sz(4.))
            .child(div().text_size(theme::sz(12.)).text_color(theme::text_soft()).child("Most times the browser finishes by itself. If its page shows a code instead, paste it here."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::sz(8.))
                    .child(crate::settings_ui::field(&form.code))
                    .child(ui::button("signin-code", "Use this code").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.signin_send_code(cx)))),
            )
    });
    crate::settings_ui::card(format!("Signing in to {}", account.label), quiet).body(div().flex().flex_col().gap(theme::sz(10.)).child(waiting).child(actions).children(code)).into_row()
}

/// The terminal an account signs in in (or an install runs in), while it is open.
pub(crate) fn accounts_terminal(form: &AccountsForm, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    form.terminal.as_ref().map(|(title, terminal)| {
        crate::settings_ui::card(title.clone(), "This runs in the official CLI. Glasscode never sees your password or tokens.")
            .control(ui::button("close-login", "Close terminal").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(form) = this.settings.form.as_mut() {
                    form.terminal = None;
                }
                cx.notify();
            })))
            .body(div().h(theme::sz(320.)).rounded_md().border_1().border_color(theme::border_strong()).overflow_hidden().child(terminal.clone()))
            .render()
    })
}

/// A field of the form that adds a CLI: its name over it, and under it what it is for.
fn add_cli_field(label: &str, hint: &str, input: Entity<TextInput>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sz(6.))
        .child(dialog_frame::label(label.to_string()))
        .child(input)
        .when(!hint.is_empty(), |d| d.child(dialog_frame::hint(hint.to_string())))
        .into_any_element()
}

pub(crate) fn render_add_cli(form: &AddCliForm, cx: &mut Context<Workspace>) -> AnyElement {
    let custom = form.custom;
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            ui::segmented()
                .self_start()
                .child(
                    ui::segment("add-cli-npm", !custom, "From npm")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.set_add_cli_mode(false, window, cx))),
                )
                .child(
                    ui::segment("add-cli-custom", custom, "Custom")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.set_add_cli_mode(true, window, cx))),
                ),
        )
        .map(|d| {
            if custom {
                d.child(add_cli_field("Name", "What to call it in Glasscode.", form.name.clone()))
                    .child(add_cli_field("Install command", "Run to install or update it.", form.install.clone()))
                    .child(add_cli_field(
                        "Version command",
                        "Prints its version, so Glasscode can show it.",
                        form.version.clone(),
                    ))
            } else {
                d.child(add_cli_field("npm package", "Installed with npm install -g.", form.npm_package.clone()))
                    // Its placeholder says what an empty one means.
                    .child(add_cli_field("Command (optional)", "", form.npm_bin.clone()))
            }
        })
        .into_any_element()
}

/// What a CLI's row says under its name: the version installed, the pinned one when it is
/// another, and the newest published.
fn cli_versions_line(status: &glasscode_core::versions::CliStatus) -> String {
    let installed = match (&status.installed, &status.approved) {
        (None, Some(pinned)) => format!("Not installed · pinned {pinned}"),
        (None, None) => "Not installed".to_string(),
        (Some(v), Some(pinned)) if v != pinned => format!("{v} installed · pinned {pinned}"),
        (Some(v), Some(_)) => format!("{v} installed, the pinned version"),
        (Some(v), None) => format!("{v} installed"),
    };
    match &status.latest {
        Some(latest) if status.installed.as_deref() == Some(latest.as_str()) => format!("{installed} · the latest"),
        Some(latest) => format!("{installed} · latest {latest}"),
        None => installed,
    }
}

/// Debug builds: `GLASSCODE_DEBUG_CLI=sample` shows made-up CLIs in Updates › CLI versions (one
/// that refuses arguments and has an update, one as it should be, one not installed, one the
/// person added), so a screen check sees each state of a row without the real programs.
#[cfg(debug_assertions)]
type CliSample = (Vec<glasscode_core::versions::CliStatus>, std::collections::HashMap<String, (String, Result<(), Vec<String>>)>);

#[cfg(debug_assertions)]
fn cli_sample() -> Option<CliSample> {
    use glasscode_core::versions::{CliKind, CliStatus};
    if std::env::var("GLASSCODE_DEBUG_CLI").ok().as_deref() != Some("sample") {
        return None;
    }
    let status = |name: &str, installed: Option<&str>, approved: Option<&str>, latest: Option<&str>, builtin: bool, kind: CliKind| CliStatus {
        name: name.to_string(),
        installed: installed.map(str::to_string),
        approved: approved.map(str::to_string),
        latest: latest.map(str::to_string),
        path: None,
        builtin,
        kind,
    };
    let list = vec![
        status("Claude Code", Some("2.1.329"), None, Some("2.1.330"), true, CliKind::ClaudeCode),
        status("Codex", Some("0.41.0"), Some("0.41.0"), Some("0.41.0"), true, CliKind::Codex),
        status("Gemini", None, None, Some("0.9.2"), false, CliKind::Npm { package: "@google/gemini-cli".into() }),
        status("my-agent", Some("1.4.0"), None, None, false, CliKind::Command { install: "brew install my-agent".into() }),
    ];
    let refused = vec![
        "runtime::claude args: -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-mode default --version → error: unknown option '--include-partial-messages'".to_string(),
        "review::claude args: -p --output-format json --max-turns 40 --version → error: unknown option '--max-turns'".to_string(),
    ];
    let contracts = std::collections::HashMap::from([("Claude Code".to_string(), ("2.1.329".to_string(), Err(refused))), ("Codex".to_string(), ("0.41.0".to_string(), Ok(())))]);
    Some((list, contracts))
}

/// Updates › CLI versions: a row for each CLI in the one layout of Settings (its name, its
/// versions under it, its buttons at the right edge), and what its argument contract says under
/// the words. A CLI that refuses arguments says so in one sentence that wraps in the card; the
/// argument lists themselves show behind "Details", in the code font.
pub(crate) fn cli_rows(ws: &Workspace, cx: &mut Context<Workspace>) -> Vec<gpui::Div> {
    use crate::settings_ui::{card_with, disclosure, inset, row};
    #[cfg(debug_assertions)]
    let sample = cli_sample();
    #[cfg(debug_assertions)]
    let (statuses, contracts) = match &sample {
        Some((statuses, contracts)) => (statuses, contracts),
        None => (&ws.cli_status, &ws.cli_contracts),
    };
    #[cfg(not(debug_assertions))]
    let (statuses, contracts) = (&ws.cli_status, &ws.cli_contracts);

    let mut rows: Vec<gpui::Div> = statuses
        .iter()
        .map(|status| {
            let ok = status.is_ok();
            let name = status.name.clone();
            let installed = status.installed.is_some();
            let update = status.update_available().then(|| status.latest.clone()).flatten();
            // Built-ins: offer the pinned version when it differs. Nothing installed: an Install.
            let install_pinned = status.install_command().filter(|_| !ok && update.is_none());
            let install_fresh = (!installed && update.is_none()).then(|| status.install_latest_command());
            let builtin = status.builtin;
            // The argument contract of the installed version (alt-m4, M22).
            let contract = contracts.get(&name).filter(|(version, _)| status.installed.as_deref() == Some(version.as_str())).map(|(_, result)| result.clone());
            let refused = contract.as_ref().and_then(|result| result.as_ref().err().cloned());

            // On glass the words stay `text`; a CLI that is not right gets an orange dot.
            let title = div()
                .flex()
                .items_center()
                .gap(theme::sz(8.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text())
                .when(!ok || refused.is_some(), |d| d.child(ui::dot(theme::attention())))
                .child(name.clone());

            let buttons = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::sz(8.))
                .when_some(update, |d, version| {
                    let (name, v) = (name.clone(), version.clone());
                    d.child(ui::button(SharedString::from(format!("update-{name}")), if installed { format!("Update to {version}") } else { format!("Install {version}") }).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.cli_install(name.clone(), Some(v.clone()), window, cx)
                    })))
                })
                .when_some(install_pinned, |d, _command| {
                    let name = name.clone();
                    d.child(ui::button(SharedString::from(format!("install-{name}")), "Install pinned version").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let pin = this.cli_status.iter().find(|s| s.name == name).and_then(|s| s.approved.clone());
                        this.cli_install(name.clone(), pin, window, cx)
                    })))
                })
                .when_some(install_fresh, |d, _command| {
                    let name = name.clone();
                    d.child(ui::button(SharedString::from(format!("install-fresh-{name}")), "Install").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.cli_install(name.clone(), None, window, cx))))
                })
                .when(!builtin, |d| {
                    let name = name.clone();
                    d.child(ui::button(SharedString::from(format!("remove-{name}")), "Remove").on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| this.remove_custom_cli(name.clone(), cx))))
                });

            let framed = card_with(title, cli_versions_line(status)).control(buttons);
            match (contract, refused) {
                (None, _) => framed,
                (Some(_), None) => framed.footer("Takes every argument list Glasscode starts it with."),
                (Some(_), Some(failures)) => {
                    let open = ws.settings.cli_details.contains(&name);
                    let toggle = name.clone();
                    let warning = div()
                        .flex()
                        .items_start()
                        .gap(theme::sz(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme::sz(12.))
                                .text_color(theme::text())
                                .child("Refuses some of Glasscode's arguments, so sessions may not start. Install the version you had approved before."),
                        )
                        .child(
                            disclosure(SharedString::from(format!("cli-details-{name}")), if failures.len() == 1 { "Details".to_string() } else { format!("Details · {}", failures.len()) }, open)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.cli_details_toggle(toggle.clone(), cx))),
                        );
                    let body = div().flex().flex_col().min_w_0().gap(theme::sz(8.)).child(warning).when(open, |d| {
                        d.child(inset().children(failures.iter().map(|failure| {
                            div().min_w_0().font_family(theme::MONO_FONT).text_size(theme::sz(11.5)).line_height(theme::sz(17.)).text_color(theme::text_soft()).child(failure.clone())
                        })))
                    });
                    framed.body(body)
                }
            }
            .into_row()
        })
        .collect();
    rows.push(row(
        "Another CLI",
        "From npm, or with an install command of your own",
        Some(ui::button(SharedString::from("add-cli"), "Add a CLI…").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add_cli(window, cx))).into_any_element()),
    ));
    rows
}

// ----- workspace operations driven by dialogs ----------------------------------------

impl Workspace {
    /// Look up earlier conversations for the dialog's worktree and agent (when they changed).
    pub fn load_resume_list(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::NewSession(form)) = self.modal.as_ref() else { return };
        let on_server = form.on_server;
        let root = if on_server {
            self.server.state.as_ref().and_then(|s| s.projects.iter().find(|p| p.id == form.project_id)).map(|p| p.root.clone())
        } else {
            self.state.project(&form.project_id).map(|p| p.root.clone())
        };
        let folder = if form.new_worktree { None } else { form.existing.clone().or(root) };
        let key = folder.filter(|_| form.agent.uses_accounts()).map(|f| (form.agent, f));
        if key == form.history_key {
            return;
        }
        let accounts = self.state.accounts.clone();
        with_new_session_form(self, |f| {
            f.history_key = key.clone();
            f.history = None;
            f.history_all = false;
            f.resume = None;
        });
        let Some((agent, folder)) = key else { return };
        let wanted = Some((agent, folder.clone()));
        let client = if on_server { self.server.client.clone() } else { None };
        let task = cx.background_spawn(async move {
            match client {
                // The server's own conversations, read by glasscoded there.
                Some(client) => client
                    .call::<Vec<PastConversation>>("history.list", serde_json::json!({ "agent": agent, "folder": folder }))
                    .unwrap_or_default(),
                None => history::conversations(agent, &accounts, &folder),
            }
        });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                with_new_session_form(this, |f| {
                    if f.history_key == wanted {
                        f.history = Some(list);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn create_session_from_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewSession(form)) = self.modal.as_mut() else { return };
        if form.busy {
            return;
        }
        let from_pr = form.from_pr;
        let picked = form.pr_picked.clone();
        if from_pr && picked.is_none() {
            form.error = Some("Pick the pull request first.".into());
            cx.notify();
            return;
        }
        let Some(Modal::NewSession(form)) = self.modal.as_mut() else { return };
        if form.on_server {
            let name = form.name.read(cx).text();
            let new_worktree = form.new_worktree && !from_pr;
            let resume = if new_worktree || from_pr { None } else { form.resume.clone() };
            let branch = form.branch.read(cx).text().trim().replace(' ', "-");
            let repo = self.server.state.as_ref().and_then(|s| s.repos.get(&form.project_id).cloned());
            let _ = &repo;
            let mut create = glasscode_core::remote::CreateSession {
                project_id: form.project_id.clone(),
                worktree: if new_worktree || from_pr { None } else { form.existing.clone() },
                new_branch: new_worktree.then_some(branch),
                agent: form.agent,
                account_id: form.agent.uses_accounts().then(|| form.account_id.clone()).flatten(),
                title: Some(name.trim().to_string()).filter(|n| !n.is_empty()).or_else(|| resume.as_ref().map(|c| c.title.chars().take(48).collect())),
                resume: resume.map(|c| c.id),
                initial_prompt: None,
                start: new_worktree.then_some(glasscode_core::remote::StartFrom::Main),
                review: None,
                review_files: Default::default(),
                model: None,
                mode: None,
                held: None,
            };
            form.busy = true;
            form.error = None;
            if let (true, Some(pr)) = (from_pr, picked) {
                create.title = create.title.or_else(|| Some(pr.title.chars().take(60).collect()));
                create.start = Some(glasscode_core::remote::StartFrom::PullRequest { number: pr.number, head: pr.head.clone(), same_repo: pr.same_repo });
            }
            self.create_server_session(create, window, cx);
            cx.notify();
            return;
        }
        let Some(project) = self.state.project(&form.project_id).cloned() else { return };
        let agent = form.agent;
        let account_id = if agent.uses_accounts() { form.account_id.clone() } else { None };
        if agent.uses_accounts() && account_id.is_none() {
            form.error = Some(format!("Add a {} account first (Accounts → Add).", agent.name()));
            cx.notify();
            return;
        }
        let name = form.name.read(cx).text();
        let plain = !project.root.join(".git").exists();
        let new_worktree = form.new_worktree && !from_pr && !plain;
        let resume = if new_worktree || from_pr { None } else { form.resume.clone() };

        let branch = form.branch.read(cx).text().trim().replace(' ', "-");
        let existing = form.existing.clone().unwrap_or(project.root.clone());
        form.busy = true;
        form.error = None;
        cx.notify();

        let root = project.root.clone();
        let project_name = project.name.clone();
        let env = self.env.clone();
        // Resuming on another account: copy the conversation over first, as a switch does.
        let copy = resume.as_ref().filter(|c| Some(&c.account_id) != account_id.as_ref()).and_then(|c| {
            let from = self.state.account(&c.account_id).cloned()?;
            let to = self.state.account(account_id.as_deref()?).cloned()?;
            Some((from, to, c.id.clone()))
        });
        let fetch = !self.state.prefs.fresh_main_off;
        let task = cx.background_spawn(async move {
            if let Some((from, to, id)) = &copy {
                agents::copy_conversation(agent, from, to, id)
                    .map_err(|e| anyhow::anyhow!("could not copy the conversation to {}: {e}", to.label))?;
            }
            let no_review: Option<glasscode_core::model::ReviewRef> = None;
            match (from_pr, picked) {
                (true, Some(pr)) => {
                    let checkout = git::checkout_pr_branch(&root, &project_name, pr.number, &pr.head, pr.same_repo)?;
                    // Its author's association decides whether the session is quarantined (D27).
                    let association = repo_of_pr_url(&pr.url).and_then(|repo| glasscode_core::github_api::pr_association(&repo, pr.number, &env));
                    Ok::<_, anyhow::Error>((checkout.path, checkout.branch, Some(checkout.note), no_review, Some((pr, association))))
                }
                _ if new_worktree => {
                    let fresh = git::start_base(&root, fetch);
                    let note = (fetch && !fresh.fetched).then(|| format!("Could not fetch origin (offline?); the branch starts from {} as it is on {}.", fresh.base, crate::platform::this_computer()));
                    let path = git::add_worktree(&root, &project_name, &branch, &fresh.base)?;
                    Ok((path, branch, note, no_review, None))
                }
                _ => {
                    let branch = if git::repo_root(&existing).is_ok() { git::current_branch(&existing) } else { String::new() };
                    Ok((existing, branch, None, no_review, None))
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((worktree, branch, note, review, pr)) => {
                    let (pr, association) = match pr {
                        Some((pr, association)) => (Some(pr), association),
                        None => (None, None),
                    };
                    let title = match (name.trim(), &resume, &review, &pr) {
                        (_, _, Some(_), Some(pr)) => review_title(pr),
                        ("", _, None, Some(pr)) => pr.title.chars().take(60).collect(),
                        ("", Some(c), _, _) => c.title.chars().take(48).collect::<String>(),
                        ("", None, _, _) if branch.is_empty() => format!("{} · {}", agent.name(), worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                        ("", None, _, _) => format!("{} · {}", agent.name(), branch),
                        (name, _, _, _) => name.to_string(),
                    };
                    let session = Session {
                        id: if name.trim().is_empty() { new_id() } else { this.claim_custom_title(new_id()) },
                        project_id: project.id.clone(),
                        worktree,
                        branch,
                        title,
                        agent,
                        account_id: account_id.clone(),
                        agent_session_id: resume.as_ref().map(|c| c.id.clone()).or_else(|| Workspace::new_session_id_for(agent)),
                        transcript_path: None,
                        lineage: vec![this.state.lineage_tag(agent, account_id.as_deref())],
                        initial_prompt: None,
                        team_task: None,
                        model: None,
                        mode: None,
                        review: review.clone(),
                        film: None,
                        created_at: now(),
                    };
                    // Started to carry on with a pull request: its work is that pull request's (M32).
                    if let (None, Some(pr)) = (&review, &pr)
                        && let Some(repo) = repo_of_pr_url(&pr.url)
                    {
                        this.state.pr_of.insert(session.id.clone(), glasscode_core::model::pr_ref(&repo, pr.number));
                    }
                    this.modal = None;
                    // A stranger's pull request is worked on quarantined (D27): before it starts.
                    if let Some(pr) = &pr {
                        this.control_quarantine_for(&session.id, &pr.author, association.as_deref());
                    }
                    this.add_and_open_session(session, window, cx);
                    this.refresh_worktrees(cx);
                    if let Some(note) = note {
                        this.show_toast(note, cx);
                    }
                }
                Err(err) => {
                    with_new_session_form(this, |f| {
                        f.busy = false;
                        f.error = Some(if f.review_mode || f.from_pr {
                            format!("Could not check out the pull request: {err}")
                        } else if f.new_worktree {
                            format!("Could not create the worktree: {err}")
                        } else {
                            format!("Could not start the session: {err}")
                        });
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn perform_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Handoff(form)) = self.modal.as_ref() else { return };
        let Some(session) = self.state.session(&form.session_id).cloned() else { return };
        let Some(to_account) = form.to_account.clone() else { return };
        if session.agent == form.to_agent {
            if session.account_id.as_deref() == Some(to_account.as_str()) {
                return;
            }
            self.modal = None;
            self.switch_account(&to_account, window, cx);
            return;
        }
        let to_agent = form.to_agent;
        let new_tab = form.new_tab;
        let options = HandoffOptions {
            include_terminal: form.include_terminal,
            include_diff: form.include_diff,
            include_transcript: form.include_transcript,
            note: form.note.read(cx).text(),
        };
        self.modal = None;
        self.handoff_with(&session, to_agent, to_account, options, new_tab, window, cx);
    }

    /// Hand a session to another agent or account without the dialog (the `glasscode` command):
    /// the notes include its screen, diff and transcript.
    #[allow(clippy::too_many_arguments)]
    pub fn handoff_now(&mut self, session_id: &str, to_agent: AgentKind, to_account: String, note: String, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.state.session(session_id).cloned() else { return };
        if session.agent == to_agent {
            if session.account_id.as_deref() != Some(to_account.as_str()) {
                if self.state.active_session.as_deref() != Some(session_id) {
                    self.select_session(session_id, window, cx);
                }
                self.switch_account(&to_account, window, cx);
            }
            return;
        }
        let options = HandoffOptions { include_terminal: true, include_diff: true, include_transcript: true, note };
        self.handoff_with(&session, to_agent, to_account, options, new_tab, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn handoff_with(&mut self, session: &Session, to_agent: AgentKind, to_account: String, options: HandoffOptions, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = session.clone();
        let from_label = self.state.lineage_tag(session.agent, session.account_id.as_deref());
        let to_label = self.state.lineage_tag(to_agent, Some(&to_account));
        let tail = self
            .terminals
            .get(&session.id)
            .map(|t| t.read(cx).text_tail(60))
            .unwrap_or_default();
        let packet = match handoff::write_packet(&session, &from_label, &to_label, &tail, &options) {
            Ok(packet) => packet,
            Err(err) => {
                self.show_toast(format!("Handoff failed: {err}"), cx);
                return;
            }
        };
        if new_tab {
            let mut lineage = session.lineage.clone();
            lineage.push(to_label.clone());
            let created = Session {
                id: new_id(),
                project_id: session.project_id.clone(),
                worktree: session.worktree.clone(),
                branch: session.branch.clone(),
                title: format!("{} · {}", session.title, to_agent.name()),
                agent: to_agent,
                account_id: Some(to_account),
                agent_session_id: Workspace::new_session_id_for(to_agent),
                transcript_path: None,
                lineage,
                initial_prompt: Some(packet.prompt),
                team_task: None,
                model: None,
                mode: None,
                review: None,
                film: None,
                created_at: now(),
            };
            self.add_session(created, window, cx);
        } else {
            if let Some(s) = self.state.session_mut(&session.id) {
                s.hand_to(to_agent, to_account, Workspace::new_session_id_for(to_agent), packet.prompt, to_label.clone());
            }
            self.chat_agent_changed(&session.id, cx);
            self.save();
            self.restart_session(&session.id, window, cx);
        }
        self.show_toast(
            format!("Handed off to {to_label}. Notes: {}", packet.path.display()),
            cx,
        );
    }

    pub fn add_account_from_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.settings.form.as_mut() else { return };
        let Some(agent) = form.adding else { return };
        let label = form.label.read(cx).text();
        let plan = form.plan.read(cx).text();
        let label = if label.trim().is_empty() {
            format!("{} account {}", agent.name(), self.state.accounts_for(agent).count() + 1)
        } else {
            label.trim().to_string()
        };
        let account = Account {
            id: format!("{}-{}", agent.name().to_lowercase(), &new_id()[..8]),
            agent,
            label,
            plan: (!plan.trim().is_empty()).then(|| plan.trim().to_string()),
            system_default: false,
        };
        let id = account.id.clone();
        self.state.accounts.push(account);
        if self.state.defaults.for_agent(agent).is_none() {
            self.state.defaults.set(agent, Some(id.clone()));
        }
        if let Some(form) = self.settings.form.as_mut() {
            form.adding = None;
        }
        self.save();
        self.start_login(&id, window, cx);
    }

    /// Sign an account in: its CLI's own login runs out of sight and opens the browser, and the
    /// account's row says where things stand (`glasscode_core::signin`). No terminal.
    pub fn start_login(&mut self, account_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.state.account(account_id).cloned() else { return };
        if self.view != crate::shell::View::Settings || self.settings.section != crate::settings_ui::Section::Accounts {
            self.open_settings(crate::settings_ui::Section::Accounts, window, cx);
        }
        self.signin_begin(&account.id, cx);
    }

    /// The sign-in itself, on the Accounts page that shows.
    pub(crate) fn signin_begin(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let Some(account) = self.state.account(account_id).cloned() else { return };
        // A screen check never starts an agent's program (debug builds).
        if cfg!(debug_assertions) && std::env::var("GLASSCODE_DEBUG_NO_AGENTS").as_deref() == Ok("1") && std::env::var_os("GLASSCODE_DEBUG_SIGNIN").is_none() {
            self.show_toast("Signing in does not start in this test copy (GLASSCODE_DEBUG_NO_AGENTS is set)", cx);
            return;
        }
        let Some(form) = self.settings.form.as_mut() else { return };
        // One at a time: an earlier one ends (its CLI with it).
        form.signin = None;
        form.terminal = None;
        form.code.update(cx, |input, cx| input.set_text("", cx));
        // An account named by its address signs in with that address filled in.
        let started = glasscode_core::signin::start(&account, &self.env, Some(account.label.as_str()));
        let failed = started.as_ref().err().map(|err| format!("{err:#}"));
        match started {
            Ok(attempt) => form.signin = Some(SignIn { account_id: account.id.clone(), attempt, url: None, wants_code: false, failed: None }),
            Err(_) => {
                // The CLI could not start at all: say so where the sign-in would show.
                self.show_toast(format!("Could not start the sign-in: {}", failed.unwrap_or_default()), cx);
                cx.notify();
                return;
            }
        }
        // Look at it four times a second, for as long as it runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                match this.update(cx, |this, cx| this.signin_tick(cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// What the running sign-in said since the last look. False once there is nothing to wait for.
    fn signin_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(signin) = self.settings.form.as_mut().and_then(|form| form.signin.as_mut()) else { return false };
        if signin.failed.is_some() {
            return false;
        }
        let account_id = signin.account_id.clone();
        let mut ended = None;
        for event in signin.attempt.poll() {
            match event {
                glasscode_core::signin::Event::Url(url) => signin.url = Some(url),
                glasscode_core::signin::Event::WantsCode => signin.wants_code = true,
                glasscode_core::signin::Event::Ended(result) => ended = Some(result),
            }
            cx.notify();
        }
        match ended {
            None => true,
            Some(Ok(())) => {
                if let Some(form) = self.settings.form.as_mut() {
                    form.signin = None;
                }
                let label = self.state.account(&account_id).map(|a| a.label.clone()).unwrap_or_default();
                self.show_toast(format!("{label} is signed in"), cx);
                self.accounts_ask_logins(cx);
                false
            }
            Some(Err(why)) => {
                if let Some(signin) = self.settings.form.as_mut().and_then(|form| form.signin.as_mut()) {
                    signin.failed = Some(upper_first(&why));
                }
                false
            }
        }
    }

    /// Cancel a sign-in, or close what is left of one that failed.
    pub(crate) fn signin_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.settings.form.as_mut() {
            // Dropping it ends its CLI.
            form.signin = None;
        }
        cx.notify();
    }

    /// The code from the browser page goes to the CLI.
    pub(crate) fn signin_send_code(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.settings.form.as_mut() else { return };
        let code = form.code.read(cx).text().trim().to_string();
        let Some(signin) = form.signin.as_mut() else { return };
        if code.is_empty() {
            return;
        }
        if let Err(err) = signin.attempt.send_code(&code) {
            signin.failed = Some(format!("The code could not be given to the CLI: {err}."));
        }
        form.code.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// Ask each account's CLI whether it is signed in, and as whom: in the background, as each
    /// answer starts a program.
    pub(crate) fn accounts_ask_logins(&mut self, cx: &mut Context<Self>) {
        if cfg!(debug_assertions) && std::env::var("GLASSCODE_DEBUG_NO_AGENTS").as_deref() == Ok("1") {
            return;
        }
        let accounts: Vec<Account> = self.state.accounts.clone();
        let env = self.env.clone();
        let task = cx.background_spawn(async move { accounts.iter().filter_map(|account| Some((account.id.clone(), glasscode_core::signin::status(account, &env)?))).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let answers = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.settings.form.as_mut() {
                    form.logins.extend(answers);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sign an account out, with its CLI's own command.
    pub(crate) fn account_sign_out(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let Some(account) = self.state.account(account_id).cloned() else { return };
        let env = self.env.clone();
        let label = account.label.clone();
        let id = account.id.clone();
        let task = cx.background_spawn(async move { glasscode_core::signin::sign_out(&account, &env).map_err(|err| format!("{err:#}")) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        if let Some(form) = this.settings.form.as_mut() {
                            form.logins.insert(id, Default::default());
                        }
                        this.show_toast(format!("{label} is signed out"), cx);
                    }
                    Err(why) => this.show_toast(format!("Could not sign {label} out: {why}"), cx),
                }
                this.accounts_ask_logins(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The way from before, kept for when the browser way does not work: the CLI itself in a
    /// terminal on the page.
    pub fn start_login_terminal(&mut self, account_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.state.account(account_id).cloned() else { return };
        if let Some(form) = self.settings.form.as_mut() {
            form.signin = None;
        }
        let launch = agents::login_launch(&account, &self.env);
        let spec = SpawnSpec {
            program: launch.program,
            args: launch.args,
            cwd: glasscode_core::paths::home(),
            env: launch.env,
        };
        match TerminalView::spawn(spec, cx) {
            Ok(terminal) => {
                let handle = terminal.read(cx).focus_handle_clone();
                window.focus(&handle, cx);
                let hint = match account.agent {
                    AgentKind::Claude => "type /login if it doesn't ask you to sign in",
                    _ => "a browser window opens to sign in",
                };
                if let Some(form) = self.settings.form.as_mut() {
                    form.terminal = Some((
                        format!("Sign in: {} · {} ({hint})", account.agent.name(), account.label),
                        terminal,
                    ));
                }
            }
            Err(err) => self.show_toast(format!("Could not start sign-in: {err}"), cx),
        }
        cx.notify();
    }

    /// Install a CLI the person chose. `version` picks a specific version (built-ins pin to it so
    /// Glasscode stops flagging it); `None` installs the newest / runs the custom install command.
    /// New sessions use it once they start (reopen the app, or start a fresh session). Running
    /// agents keep the version they launched with.
    pub fn cli_install(&mut self, name: String, version: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.cli_status.iter().find(|s| s.name == name) else { return };
        let command = match &version {
            Some(v) if Some(v) == status.latest.as_ref() => status.install_latest_command(),
            Some(v) => status.install_command_for(v),
            None => status.install_latest_command(),
        };
        // Built-ins carry a pin so the version check matches what was just installed; custom
        // CLIs are never pinned.
        if status.builtin {
            if let Some(v) = &version {
                let mut approved = glasscode_core::versions::load_approved();
                match name.as_str() {
                    "Claude Code" => approved.claude = Some(v.clone()),
                    _ => approved.codex = Some(v.clone()),
                }
                if let Err(e) = glasscode_core::versions::save_approved(&approved) {
                    self.show_toast(format!("Could not save the version choice: {e}"), cx);
                }
            }
        }
        if let (Some(v), Some(s)) = (&version, self.cli_status.iter_mut().find(|s| s.name == name)) {
            if s.builtin {
                s.approved = Some(v.clone());
            }
        }
        self.run_in_accounts_terminal(&command, window, cx);
    }

    /// Open the "add a CLI" modal.
    pub fn open_add_cli(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let modal = Modal::add_cli(window, cx);
        self.open_modal(modal, cx);
    }

    /// Switch the add-CLI modal between npm and custom modes.
    pub fn set_add_cli_mode(&mut self, custom: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::AddCli(form)) = self.modal.as_mut() {
            form.custom = custom;
            let first = if custom { &form.name } else { &form.npm_package };
            crate::text_input::focus(first, window, cx);
            cx.notify();
        }
    }

    /// Save the CLI described in the add-CLI modal and re-check versions.
    pub fn add_cli_from_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use glasscode_core::versions::{CliSource, CustomCli};
        let Some(Modal::AddCli(form)) = self.modal.as_ref() else { return };
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let cli = if form.custom {
            let name = text(&form.name);
            let install = text(&form.install);
            let version = text(&form.version);
            if name.is_empty() || install.is_empty() || version.is_empty() {
                self.show_toast("Give the CLI a name, an install command and a version command.", cx);
                return;
            }
            CustomCli { name, source: CliSource::Command { install, version } }
        } else {
            let package = text(&form.npm_package);
            if package.is_empty() {
                self.show_toast("Give the npm package name (e.g. prettier or @scope/name).", cx);
                return;
            }
            let bin = text(&form.npm_bin);
            CustomCli {
                name: package.clone(),
                source: CliSource::Npm { package, bin: (!bin.is_empty()).then_some(bin) },
            }
        };
        let name = cli.name.clone();
        if name == "Claude Code" || name == "Codex" {
            self.show_toast(format!("{name} is already built in."), cx);
            return;
        }
        if let Err(e) = glasscode_core::versions::add_cli(cli) {
            self.show_toast(format!("Could not save the CLI: {e}"), cx);
            return;
        }
        self.close_modal(window, cx);
        self.refresh_cli_status(cx);
        self.show_toast(format!("Added {name}."), cx);
    }

    /// Remove a custom CLI (the installed binary itself is left alone).
    pub fn remove_custom_cli(&mut self, name: String, cx: &mut Context<Self>) {
        if let Err(e) = glasscode_core::versions::remove_cli(&name) {
            self.show_toast(format!("Could not remove {name}: {e}"), cx);
            return;
        }
        self.cli_status.retain(|s| s.builtin || s.name != name);
        self.show_toast(format!("Removed {name}. The installed binary was left in place."), cx);
        cx.notify();
    }

    pub fn run_in_accounts_terminal(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (program, args) = glasscode_core::versions::terminal_command(command);
        let spec = SpawnSpec {
            program,
            args,
            cwd: glasscode_core::paths::home(),
            env: (*self.env).clone(),
        };
        if let Ok(terminal) = TerminalView::spawn(spec, cx) {
            let handle = terminal.read(cx).focus_handle_clone();
            window.focus(&handle, cx);
            // When the install finishes, re-check the installed versions so the row
            // updates (and the "Update to…" button clears) without a restart.
            cx.subscribe(&terminal, |this, _, event, cx| {
                if matches!(event, crate::terminal::TerminalEvent::Exited(_)) {
                    this.refresh_cli_status(cx);
                }
            })
            .detach();
            // The terminal lives on the accounts form; create it if the person came
            // straight to this page, otherwise the spawned install would be dropped.
            if self.settings.form.is_none() {
                self.settings.form = Some(AccountsForm::new(window, cx));
            }
            if let Some(form) = self.settings.form.as_mut() {
                form.terminal = Some((format!("Running: {command}"), terminal));
            }
        }
        cx.notify();
    }

    pub fn remove_account(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let Some(account) = self.state.account(account_id).cloned() else { return };
        self.state.accounts.retain(|a| a.id != account_id);
        if self.state.defaults.for_agent(account.agent) == Some(&account.id) {
            let next = self.state.accounts_for(account.agent).next().map(|a| a.id.clone());
            self.state.defaults.set(account.agent, next);
        }
        self.save();
        self.show_toast(
            format!(
                "Removed {} from Glasscode. Its folder {} was kept.",
                account.label,
                account.effective_dir().display()
            ),
            cx,
        );
    }
}

fn upper_first(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree_dialog::{RemoveForm, RemoveItem};
    use glasscode_core::gate::{Level, Policy, ProjectKey};
    use glasscode_core::trust::{Change, Pending};

    fn removing(single: bool, selected: bool, busy: bool) -> Modal {
        let item = RemoveItem { worktree: Default::default(), label: String::new(), check: None, selected, sessions: 0, programs: Vec::new(), result: None };
        Modal::RemoveWorktrees(RemoveForm { project_id: "p".into(), single, items: vec![item], delete_branches: false, branch_touched: false, protected_branches: Vec::new(), busy })
    }

    fn project() -> ProjectKey {
        ProjectKey::parse("github.com-example-shop").expect("a safe name")
    }

    fn trust(change: Change) -> Modal {
        Modal::TrustChange(Box::new(Pending { change, title: String::new(), lines: Vec::new(), policy: None, playbook: None, schedule: None }))
    }

    /// Every dialog that only asks.
    fn questions() -> Vec<Modal> {
        let project = project();
        vec![
            Modal::ConfirmRemoveProject { project_id: "p".into(), name: "shop".into(), sessions: 0 },
            Modal::ConfirmRemoveProject { project_id: "p".into(), name: "shop".into(), sessions: 2 },
            Modal::ConfirmDeleteFilm { id: "f".into(), title: "t".into(), there: true, storyboard: false },
            Modal::ConfirmDeleteFilm { id: "f".into(), title: "t".into(), there: false, storyboard: false },
            Modal::PolicyChanged { lines: Vec::new(), live: Policy::default() },
            Modal::ConfirmUninstall { lines: Vec::new(), blocked: false },
            Modal::AlwaysAllow { approval: 1, project: project.clone(), op: "git.push".into(), lines: Vec::new(), policy: Policy::default() },
            trust(Change::Level { project: project.clone(), level: Level::Autopilot }),
            trust(Change::RemoveCondition { project: project.clone(), index: 0 }),
            trust(Change::AddBrowserSite { project, host: "example.com".into() }),
            trust(Change::Playbook { id: "p".into(), on: false }),
            trust(Change::ApproveSchedule { id: "s".into() }),
        ]
    }

    #[test]
    fn the_button_of_a_question_says_what_it_does() {
        for modal in questions() {
            let main = modal.question().expect("a question has a main button");
            let label = main.label.to_string();
            assert!(!["Confirm", "OK", "Yes", ""].contains(&label.as_str()), "{label:?}");
        }
        let level = trust(Change::Level { project: project(), level: Level::Autopilot });
        assert_eq!(level.question().expect("it has one").label, "Set to Autopilot");
    }

    #[test]
    fn a_change_of_trust_tells_each_thing_once() {
        let level = Change::Level { project: project(), level: Level::Standard };
        let lines = [
            "github.com-example-shop: added, Standard",
            "github.com-example-shop: Trust level: Careful to Standard",
            "It starts a session: asks until now, without asking from now on.",
            "It makes a worktree: asks until now, without asking from now on.",
            "It moves a ticket: never until now, asks from now on.",
            "“Fix CI” starts acting by itself here.",
        ]
        .map(String::from);
        let told = trust_lines(&level, &lines);
        let heads: Vec<&str> = told.iter().map(|(line, _)| line.as_str()).collect();
        assert_eq!(heads, ["Trust level: Careful to Standard", "Asks until now, without asking from now on:", "Never until now, asks from now on:", "“Fix CI” starts acting by itself here."]);
        assert_eq!(told[1].1, ["Starts a session", "Makes a worktree"]);
        // Another change says whose it is.
        let other = trust_lines(&Change::RemoveCondition { project: project(), index: 0 }, &lines[..1]);
        assert_eq!(other[0].0, lines[0]);
    }

    #[test]
    fn red_is_for_what_does_not_come_back() {
        let danger = |modal: &Modal| modal.question().expect("a question has a main button").danger;
        let red: Vec<bool> = questions().iter().map(danger).collect();
        // The film's file and the whole of Glasscode's folder; not a project whose folder stays.
        assert_eq!(red, [false, false, true, false, false, true, false, false, false, false, false, false]);
    }

    #[test]
    fn enter_answers_only_the_harmless_questions() {
        let enters = |modal: &Modal| modal.question().expect("a question has a main button").takes_enter();
        let which: Vec<bool> = questions().iter().map(enters).collect();
        assert_eq!(which, [true, false, false, true, false, false, false, false, false, false, false, false]);
        assert!(!Modal::ConfirmUninstall { lines: Vec::new(), blocked: true }.question().expect("it has one").can);
    }

    #[test]
    fn a_press_beside_a_dialog_never_takes_an_answer_with_it() {
        assert!(Modal::PolicyChanged { lines: Vec::new(), live: Policy::default() }.keeps_answers(), "it came by itself");
        assert!(removing(false, true, false).keeps_answers(), "worktrees are ticked");
        assert!(!removing(false, false, false).keeps_answers());
        // One worktree is ticked by the app.
        assert!(!removing(true, true, false).keeps_answers());
        assert!(!Modal::Browser.keeps_answers() && !Modal::Switch.keeps_answers());
    }

    /// Its author's text is what the session reads first: who that is decides its profile, and an
    /// agent that started before its session was marked would keep the person's.
    #[test]
    fn a_session_from_a_pull_request_is_quarantined_before_its_agent_starts() {
        let source = include_str!("dialogs.rs");
        let start = source.split("pub fn create_session_from_form(").nth(1).unwrap().split("\n    }\n").next().unwrap();
        let at = |call: &str| start.find(call).unwrap_or_else(|| panic!("the start calls {call}"));
        assert!(at("github_api::pr_association(") < at("cx.spawn_in("), "GitHub is asked off the UI thread");
        assert!(at("control_quarantine_for(") < at("add_and_open_session("));
        assert_eq!(start.matches("add_and_open_session(").count(), 1, "no way around it");
        assert!(!start.contains("ensure_terminal(") && !start.contains("open_session(&"));
    }

    #[test]
    fn esc_leaves_a_dialog_that_works() {
        assert!(removing(true, true, true).busy());
        assert!(!removing(true, true, false).busy());
        // Moving goes on without its dialog.
        assert!(!Modal::Switch.busy());
        assert!(questions().iter().all(|modal| !modal.busy()));
    }
}
