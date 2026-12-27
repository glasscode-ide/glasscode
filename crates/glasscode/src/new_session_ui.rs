//! How the New session dialog looks: two rows of fields, "Create from" with its four tabs, the
//! agent, and what is seldom needed under Advanced. What it keeps and does is in `new_session.rs`.
//! A list has its rows from one place ([`list_rows`], [`tab_rows`]), for the eye and for the keys.

use std::path::Path;

use gpui::{AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, Hsla, SharedString, Stateful, Window, deferred, div, prelude::*, px};
use glasscode_core::git::{self, Branch, FreshBase};
use glasscode_core::github::PrHit;
use glasscode_core::model::{Account, AgentKind, Project, Session, SessionView};

use crate::dialog_frame::{MainAction, hint, label};
use crate::new_session::{self as form, Do, From, NewSessionForm, Named, Reach};
use crate::session_start::{ago_secs, pr_state};
use crate::text_input::TextInput;
use crate::ui::{self, MenuPlace, Tone};
use crate::workspace::Workspace;
use crate::{icons, motion, theme};

/// The agents, as the panel lists them.
pub const AGENTS: [AgentKind; 3] = [AgentKind::Claude, AgentKind::Codex, AgentKind::Shell];

/// The height of a field, and its corners.
const FIELD: f32 = 34.;
const RADIUS: f32 = 7.;
/// The names of the rows under Advanced have one width.
const NAME: f32 = 120.;
/// The most rows that a list draws: the search finds the others.
const MOST: usize = 80;

/// The name of a folder, for lists.
pub fn folder_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ----- the rows of the lists ---------------------------------------------------------------

/// What a row starts with.
#[derive(Clone)]
enum Mark {
    None,
    Icon(&'static [u8]),
    Number(u64),
}

/// A row of a list.
#[derive(Clone)]
pub struct Row {
    pub does: Do,
    pub can: bool,
    /// It is what is picked now.
    pub chosen: bool,
    /// It stays in view under or beside the rows that scroll.
    fixed: bool,
    /// The heading over it, of the first row of a group.
    group: Option<&'static str>,
    mark: Mark,
    label: SharedString,
    mono: bool,
    under: Option<SharedString>,
    note: Option<SharedString>,
    state: Option<(&'static str, Hsla)>,
}

impl Row {
    fn new(does: Do, mark: Mark, label: impl Into<SharedString>) -> Row {
        Row { does, can: true, chosen: false, fixed: false, group: None, mark, label: label.into(), mono: false, under: None, note: None, state: None }
    }

    /// Under the list or beside it.
    fn fixed(does: Do, mark: Mark, label: impl Into<SharedString>) -> Row {
        Row { fixed: true, ..Row::new(does, mark, label) }
    }

    fn chosen(self, chosen: bool) -> Row {
        Row { chosen, ..self }
    }

    fn note(self, note: impl Into<SharedString>) -> Row {
        Row { note: Some(note.into()).filter(|note: &SharedString| !note.is_empty()), ..self }
    }

    fn mono(self) -> Row {
        Row { mono: true, ..self }
    }
}

/// A heading over the first of `rows`.
fn grouped(name: &'static str, mut rows: Vec<Row>) -> Vec<Row> {
    if let Some(first) = rows.first_mut() {
        first.group = Some(name);
    }
    rows
}

/// Where the row `lit` is among what scrolls (rows and their headings). None: it does not scroll.
pub fn child_of(rows: &[Row], lit: usize) -> Option<usize> {
    if rows.get(lit)?.fixed {
        return None;
    }
    let scrolled = |row: &&Row| !row.fixed;
    if rows[..lit].iter().filter(scrolled).count() == 0 {
        // With the heading over it.
        return Some(0);
    }
    Some(rows[..=lit].iter().filter(scrolled).map(|row| 1 + usize::from(row.group.is_some())).sum::<usize>() - 1)
}

/// Whether each word of `query` is in one of `texts`.
fn matches(query: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    query.to_lowercase().split_whitespace().all(|word| texts.iter().any(|text| text.contains(word)))
}

/// The rows of the list `name`.
pub fn list_rows(ws: &Workspace, form: &NewSessionForm, name: &str, cx: &App) -> Vec<Row> {
    match name {
        form::PROJECTS => project_rows(ws, form, cx),
        form::RUN_ON => run_on_rows(ws, form),
        form::BASE => base_rows(form, cx),
        form::AGENT => agent_rows(ws, form, cx),
        form::CONVERSATIONS => conversation_rows(ws, form),
        form::MODES => {
            let default = Row::new(Do::Mode(None), Mark::None, "Default").chosen(form.choice.mode.is_none());
            let modes = form::modes(form.choice.agent).iter().map(|(words, mode)| Row::new(Do::Mode(Some(mode)), Mark::None, *words).chosen(form.choice.mode == Some(mode)));
            std::iter::once(default).chain(modes).collect()
        }
        form::GITHUB => github_rows(ws, form),
        _ => Vec::new(),
    }
}

/// The rows under the field of the tab, once there are any.
pub fn tab_rows(ws: &Workspace, form: &NewSessionForm, cx: &App) -> Vec<Row> {
    if form.plain {
        return Vec::new();
    }
    match form.choice.from {
        From::New => Vec::new(),
        From::PullRequest => pull_request_rows(form, cx),
        From::Branch => branch_rows(form, cx),
        From::Worktree => worktree_rows(ws, form, cx),
    }
}

/// The rows that Up, Down and Enter are for: of the open list, else of the tab while its field has
/// the keyboard. None: there is no such list.
pub fn rows_in_reach(ws: &Workspace, form: &NewSessionForm, window: &Window, cx: &App) -> Option<Vec<Row>> {
    if let Some(name) = ws.dialog.list() {
        return Some(list_rows(ws, form, name, cx));
    }
    let typed = form.tab_input().is_some_and(|input| input.read(cx).focus_handle_clone().is_focused(window));
    (typed && form.choice.from != From::New).then(|| tab_rows(ws, form, cx))
}

fn project_rows(ws: &Workspace, form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let server = ws.server.state.as_ref().filter(|_| form.on_server);
    let (projects, sessions): (Vec<&Project>, Vec<Session>) = match server {
        Some(server) => (server.projects.iter().collect(), server.sessions.iter().map(|remote| remote.session.clone()).collect()),
        None if form.on_server => (Vec::new(), Vec::new()),
        None => (ws.state.visible_projects().collect(), ws.state.sessions.clone()),
    };
    let query = form.project_query.read(cx).text();
    let repo = |project: &Project| match server {
        Some(server) => server.repos.get(&project.id).cloned(),
        None => ws.tickets_repo_of(&project.root),
    };
    let row = |project: &&Project| {
        let repo = repo(project);
        if !matches(&query, &[&project.name, repo.as_deref().unwrap_or_default()]) {
            return None;
        }
        let row = Row::new(Do::Project(project.id.clone()), Mark::Icon(icons::FOLDER), project.name.clone()).chosen(form.project_id == project.id);
        Some(Row { under: repo.map(SharedString::from), ..row })
    };
    let (recent, others) = form::recent_first(&projects, &sessions);
    let mut rows = if query.trim().is_empty() {
        let mut rows = grouped("Recent", recent.iter().filter_map(row).collect());
        rows.extend(grouped("Projects", others.iter().filter_map(row).collect()));
        rows
    } else {
        let mut found: Vec<&Project> = recent.into_iter().chain(others).collect();
        found.sort_by_key(|project| form::name_rank(&project.name, &query));
        grouped("Found", found.iter().filter_map(row).collect())
    };
    rows.truncate(MOST);
    if form.on_server {
        rows.push(Row::fixed(Do::ManageServers, Mark::Icon(icons::GEAR), "Manage servers…"));
    } else {
        rows.push(Row::fixed(Do::AddProject, Mark::Icon(icons::PLUS), "Add project…"));
        rows.push(Row::fixed(Do::ManageProjects, Mark::Icon(icons::GEAR), "Manage projects"));
    }
    rows
}

fn run_on_rows(ws: &Workspace, form: &NewSessionForm) -> Vec<Row> {
    let mut rows = vec![Row::new(Do::Here, Mark::Icon(icons::MONITOR), crate::platform::this_computer_label()).chosen(!form.on_server)];
    let server = ws.server.config.is_some();
    if server {
        let (words, color) = server_state(ws);
        rows.push(Row { state: Some((words, color)), ..Row::new(Do::Server, Mark::Icon(icons::SERVER), ws.server.name()).chosen(form.on_server) });
    }
    rows.push(Row::fixed(Do::ManageServers, Mark::Icon(icons::GEAR), if server { "Manage servers…" } else { "Add a server…" }));
    rows
}

fn server_state(ws: &Workspace) -> (&'static str, Hsla) {
    match ws.server.status {
        _ if ws.server.connected() => ("connected", theme::added()),
        crate::server_ui::ServerStatus::Connecting => ("connecting", theme::muted()),
        _ => ("offline", theme::removed()),
    }
}

/// The branch that a new one starts from when none is picked.
fn default_base(ws: &Workspace, form: &NewSessionForm) -> String {
    match &form.fresh {
        Some(fresh) => fresh.base.clone(),
        None if form.on_server || !ws.state.prefs.fresh_main_off => "origin/main".into(),
        None => "main".into(),
    }
}

fn base_rows(form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let query = form.base_query.read(cx).text();
    let picked = form.choice.base.as_deref();
    let row = |name: String, at: i64| {
        let chosen = picked == Some(name.as_str());
        matches(&query, &[&name]).then(|| Row::new(Do::Base(Some(name.clone())), Mark::Icon(icons::BRANCH), name).mono().note(ago_secs(now() - at)).chosen(chosen))
    };
    let default = form.fresh.as_ref().map(|fresh| fresh.base.clone()).filter(|base| matches(&query, &[base]));
    let default = default.map(|base| Row::new(Do::Base(None), Mark::Icon(icons::BRANCH), base).mono().note("default branch").chosen(picked.is_none()));
    let is_default = |name: &str| form.fresh.as_ref().is_some_and(|fresh| fresh.base == name);
    let of = |remote: bool| -> Vec<Row> {
        let names = form.known_branches().iter().filter(|b| if remote { b.remote } else { b.local }).map(|b| (if remote { format!("origin/{}", b.name) } else { b.name.clone() }, b.newest_commit));
        names.filter(|(name, _)| !is_default(name)).filter_map(|(name, at)| row(name, at)).take(MOST / 2).collect()
    };
    let here = if cfg!(windows) { "On this PC" } else { "On this Mac" };
    default.into_iter().chain(grouped("On origin", of(true))).chain(grouped(here, of(false))).collect()
}

fn branch_rows(form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let query = form.branch_query.read(cx).text();
    let row = |branch: &Branch| {
        let note = match &branch.worktree {
            Some(path) => format!("open in {}", folder_name(path)),
            None if !branch.local => format!("on origin, {}", ago_secs(now() - branch.newest_commit)),
            None => ago_secs(now() - branch.newest_commit),
        };
        Row::new(Do::Branch(branch.clone()), Mark::Icon(icons::BRANCH), branch.name.clone()).mono().note(note)
    };
    form.known_branches().iter().filter(|b| matches(&query, &[&b.name])).take(MOST).map(row).collect()
}

/// The worktrees of the project, where it is picked to run: folder, branch, and how it stands.
fn worktrees(ws: &Workspace, form: &NewSessionForm) -> Vec<(std::path::PathBuf, String)> {
    if !form.on_server {
        return ws.project_worktrees(&form.project_id);
    }
    let Some(server) = &ws.server.state else { return Vec::new() };
    let repo = server.projects.iter().find(|p| p.id == form.project_id).map(|p| folder_name(&p.root)).unwrap_or_default();
    server.worktrees.get(&form.project_id).map(|list| list.iter().map(|w| (w.path.clone(), w.label(&repo))).collect()).unwrap_or_default()
}

fn worktree_rows(ws: &Workspace, form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let query = form.worktree_query.read(cx).text();
    let sessions = |path: &Path| {
        let here = |s: &Session| s.worktree == path;
        let open = if form.on_server { ws.server.state.iter().flat_map(|s| &s.sessions).filter(|r| here(&r.session)).count() } else { ws.state.sessions.iter().filter(|s| here(s)).count() };
        match open {
            0 => String::new(),
            1 => "1 session".into(),
            open => format!("{open} sessions"),
        }
    };
    let row = |(path, branch): &(std::path::PathBuf, String)| {
        let folder = folder_name(path);
        if !matches(&query, &[branch, &folder]) {
            return None;
        }
        let state = sessions(path);
        // The folder says nothing more than the branch when it has its name.
        let note = [Some(folder.clone()).filter(|folder| *folder != git::slug(branch) && !branch.is_empty()), Some(state).filter(|s| !s.is_empty())];
        let note = note.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        Some(Row::new(Do::Worktree(path.clone()), Mark::Icon(icons::WORKTREE), if branch.is_empty() { folder } else { branch.clone() }).mono().note(note))
    };
    worktrees(ws, form).iter().filter_map(row).take(MOST).collect()
}

fn pull_request_rows(form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let Some(hits) = form.pr_hits.as_ref().filter(|_| form.pr_problem.is_none() && form.pr_elsewhere.is_none()) else { return Vec::new() };
    let row = |hit: &PrHit| Row { state: Some(pr_state(hit)), ..Row::new(Do::PullRequest(hit.clone()), Mark::Number(hit.number), hit.title.clone()).note(hit.author.clone()) };
    let searched = !form.pr_query.read(cx).text().trim().is_empty();
    let asked = |hit: &&PrHit| form.pr_asked.iter().any(|a| a.number == hit.number);
    let mut rows = grouped("Asking for your review", form.pr_asked.iter().map(row).collect());
    rows.extend(grouped(if searched { "Found" } else { "Open pull requests" }, hits.iter().filter(|hit| !asked(hit)).map(row).collect()));
    rows.truncate(MOST);
    rows
}

/// The accounts to pick from where it runs, each with what is worth knowing of it.
fn accounts(ws: &Workspace, form: &NewSessionForm) -> Vec<(Account, String)> {
    let agent = form.choice.agent;
    let (list, default, signed_out): (Vec<Account>, Option<String>, Box<dyn Fn(&Account) -> bool>) = match (&ws.server.state, form.on_server) {
        (_, false) => (ws.state.accounts_for(agent).cloned().collect(), ws.state.defaults.for_agent(agent).cloned(), Box::new(|_| false)),
        (Some(server), true) => (server.accounts.iter().filter(|a| a.agent == agent).cloned().collect(), server.defaults.for_agent(agent).cloned(), Box::new(|a| !server.signed_in.get(&a.id).copied().unwrap_or(false))),
        (None, true) => (Vec::new(), None, Box::new(|_| false)),
    };
    let several = list.len() > 1;
    let notes = |account: &Account| {
        let plan = account.plan.clone().filter(|plan| !plan.is_empty());
        let default = (several && default.as_ref() == Some(&account.id)).then(|| "default".to_string());
        let out = signed_out(account).then(|| "not signed in".to_string());
        [plan, default, out].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    };
    list.iter().map(|account| (account.clone(), notes(account))).collect()
}

/// The accounts, then what adds one, then the models.
fn agent_rows(ws: &Workspace, form: &NewSessionForm, cx: &App) -> Vec<Row> {
    let agent = form.choice.agent;
    if !agent.uses_accounts() {
        return Vec::new();
    }
    let list = accounts(ws, form);
    let add = if list.is_empty() { "Add an account…" } else { "Add another…" };
    let mut rows: Vec<Row> = list.into_iter().map(|(account, note)| Row::new(Do::Account(account.id.clone()), Mark::None, account.label.clone()).note(note).chosen(form.choice.account.as_ref() == Some(&account.id))).collect();
    rows.push(Row::fixed(Do::AddAccount, Mark::Icon(icons::PLUS), add));
    let typed = !form.other_model.read(cx).text().trim().is_empty();
    rows.push(Row::fixed(Do::Model(None), Mark::None, "Default").chosen(!typed && form.choice.alias.is_none()));
    rows.extend(form::aliases(agent).iter().map(|(name, alias)| Row::fixed(Do::Model(Some(alias)), Mark::None, *name).chosen(!typed && form.choice.alias == Some(alias))));
    rows
}

fn ago(time: std::time::SystemTime) -> String {
    ago_secs(time.elapsed().map(|d| d.as_secs() as i64).unwrap_or(0))
}

fn conversation_rows(ws: &Workspace, form: &NewSessionForm) -> Vec<Row> {
    let new = Row::new(Do::Conversation(None), Mark::Icon(icons::PLUS), "New conversation").chosen(form.choice.conversation.is_none());
    let earlier = form.history.iter().flatten().take(MOST).map(|conversation| {
        let is = |session: &Session| session.agent_session_id.as_deref() == Some(conversation.id.as_str());
        let (open, account) = if form.on_server {
            let server = ws.server.state.as_ref();
            (server.and_then(|s| s.sessions.iter().find(|r| is(&r.session))).map(|r| r.session.id.clone()), server.and_then(|s| s.accounts.iter().find(|a| a.id == conversation.account_id)).map(|a| a.label.clone()))
        } else {
            (ws.state.sessions.iter().find(|s| is(s)).map(|s| s.id.clone()), ws.state.account(&conversation.account_id).map(|a| a.label.clone()))
        };
        let note = match open {
            Some(_) => "open in a tab".to_string(),
            None => ago(conversation.updated),
        };
        let does = match open {
            Some(id) => Do::OpenSession { id, on_server: form.on_server },
            None => Do::Conversation(Some(conversation.clone())),
        };
        let chosen = form.choice.conversation.as_ref().is_some_and(|c| c.id == conversation.id);
        Row { under: account.map(SharedString::from), ..Row::new(does, Mark::Icon(icons::CHAT), conversation.title.clone()).note(note).chosen(chosen) }
    });
    std::iter::once(new).chain(grouped("Earlier", earlier.collect())).collect()
}

fn github_rows(ws: &Workspace, form: &NewSessionForm) -> Vec<Row> {
    let chosen = ws.github_account_for(&form.project_id);
    let row = |account: &glasscode_core::github_accounts::GhAccount| {
        let note = match (account.ok, ws.state.github.default.as_ref() == Some(&account.login)) {
            (false, _) => "not signed in",
            (_, true) => "default",
            _ => "",
        };
        Row::new(Do::GitHub(account.login.clone()), Mark::None, account.login.clone()).note(note).chosen(chosen.as_ref() == Some(&account.login))
    };
    ws.github.list.iter().flatten().map(row).collect()
}

// ----- small parts -------------------------------------------------------------------------

/// A press on `control` does `what`.
fn does(control: Stateful<Div>, what: Do, cx: &mut Context<Workspace>) -> Stateful<Div> {
    control.cursor_pointer().on_click(cx.listener(move |this, click: &ClickEvent, window, cx| this.new_session_do(what.clone(), Some(click), window, cx)))
}

fn glyph(data: &'static [u8], size: f32, color: Hsla) -> gpui::Svg {
    icons::icon(data, theme::sz(size), theme::sz(size), color).flex_none()
}

fn cut(words: impl Into<SharedString>) -> Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(words.into())
}

/// The box of a field that opens the list `name`: a mark, the value, and the chevron.
fn field(ws: &Workspace, name: &'static str, mark: Option<AnyElement>, value: Div, end: Option<AnyElement>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let open = ws.dialog.list() == Some(name);
    let field = div()
        .id(name)
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(theme::sz(8.))
        .h(theme::sz(FIELD))
        .px(theme::sz(10.))
        .rounded(theme::sz(RADIUS))
        .border_1()
        .border_color(if open { theme::accent() } else { theme::border_strong() })
        .bg(theme::input())
        .text_size(theme::sz(13.))
        .line_height(theme::sz(20.))
        .text_color(theme::text_strong())
        .when(!open, |d| d.hover(|s| s.border_color(theme::faint())).active(|s| s.bg(theme::hover())))
        .children(mark)
        .child(value.flex_1().min_w_0())
        .children(end)
        .child(glyph(icons::CHEVRON_DOWN, 12., theme::muted()));
    does(field, Do::List(name), cx)
}

/// The box of a text field with a sign of what it is for.
fn typed(input: &Entity<TextInput>, sign: &'static [u8], wrong: bool, window: &Window, cx: &App) -> Div {
    let focused = input.read(cx).focus_handle_clone().is_focused(window);
    let edge = match (wrong, focused) {
        (true, _) => theme::error_border(),
        (_, true) => theme::accent(),
        _ => theme::border_strong(),
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(theme::sz(8.))
        .h(theme::sz(FIELD))
        .px(theme::sz(10.))
        .rounded(theme::sz(RADIUS))
        .border_1()
        .border_color(edge)
        .bg(theme::input())
        .child(glyph(sign, 14., theme::muted()))
        .child(div().flex_1().min_w_0().child(input.clone()))
}

/// A line under a field: what is wrong with it, or worth knowing.
fn line(words: impl Into<SharedString>, color: Hsla) -> Div {
    div().text_size(theme::sz(12.)).line_height(theme::sz(17.)).text_color(color).child(words.into())
}

fn link(id: &'static str, words: &'static str, what: Do, cx: &mut Context<Workspace>) -> AnyElement {
    does(ui::word_link(id, words).text_size(theme::sz(12.)).text_color(theme::link()), what, cx).into_any_element()
}

/// How high a row and a heading of a list are, before the scale.
const ROW: f32 = 30.;
const ROW_OF_TWO: f32 = 42.;
const HEADING: f32 = 27.;

fn row_height(row: &Row) -> f32 {
    if row.under.is_some() { ROW_OF_TWO } else { ROW }
}

/// How high the rows that scroll are together, with their headings and the space around them.
fn rows_height(rows: &[Row]) -> f32 {
    let rows = rows.iter().filter(|row| !row.fixed);
    rows.map(|row| row_height(row) + if row.group.is_some() { HEADING } else { 0. }).sum::<f32>() + 2. * ui::ROWS_PAD
}

/// How much of the rows shows where there is room for `most`: all, or as many as end in the middle
/// of one, which says that there are more under it.
fn shown_height(rows: &[Row], most: f32) -> f32 {
    let all = rows_height(rows);
    if all <= most {
        return all;
    }
    let (mut top, mut shown) = (ui::ROWS_PAD, most);
    for row in rows.iter().filter(|row| !row.fixed) {
        top += if row.group.is_some() { HEADING } else { 0. };
        let middle = top + row_height(row) / 2.;
        if middle <= most && middle >= most * 0.8 {
            shown = middle;
        }
        top += row_height(row);
    }
    shown
}

/// One row of a list. The pointer and the keys share one light: a row that the pointer comes to
/// is the one that Enter picks.
fn draw_row(list: &'static str, index: usize, row: &Row, lit: bool, cx: &mut Context<Workspace>) -> AnyElement {
    let ink = if row.can { theme::text() } else { theme::faint() };
    let mark = match row.mark {
        Mark::None => None,
        Mark::Icon(data) => Some(glyph(data, 14., theme::muted()).into_any_element()),
        Mark::Number(number) => Some(div().flex_none().min_w(theme::sz(32.)).font_family(theme::MONO_FONT).text_size(theme::sz(12.)).text_color(theme::muted()).child(format!("#{number}")).into_any_element()),
    };
    let words = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(cut(row.label.clone()).text_color(ink).when(row.mono, |d| d.font_family(theme::MONO_FONT).text_size(theme::sz(12.))))
        .children(row.under.clone().map(|under| cut(under).text_size(theme::sz(11.5)).line_height(theme::sz(15.)).text_color(theme::muted())));
    let state = row.state.map(|(words, color)| {
        div().flex_none().px(theme::sz(6.)).rounded(theme::sz(4.)).bg(color.opacity(0.12)).text_size(theme::sz(11.)).line_height(theme::sz(18.)).text_color(color).whitespace_nowrap().child(words)
    });
    let drawn = div()
        .id((list, index))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sz(8.))
        .h(theme::sz(row_height(row)))
        .px(theme::sz(8.))
        .rounded(theme::sz(6.))
        .when(lit && row.can, |d| d.bg(theme::hover()))
        .when(row.can, |d| d.active(|s| s.bg(theme::selected())))
        .children(mark)
        .child(words)
        .children(row.note.clone().map(|note| cut(note).max_w(gpui::relative(0.45)).flex_none().text_size(theme::sz(11.5)).text_color(theme::muted())))
        .children(state)
        .when(row.chosen, |d| d.child(glyph(icons::CHECK, 13., theme::text())));
    if !row.can {
        return drawn.into_any_element();
    }
    does(drawn, row.does.clone(), cx)
        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
            if *over {
                this.with_new_session(|form| form.lit = index);
                cx.notify();
            }
        }))
        .into_any_element()
}

fn heading(words: &'static str) -> AnyElement {
    div().flex_none().h(theme::sz(HEADING)).px(theme::sz(8.)).pt(theme::sz(6.)).text_size(theme::sz(11.)).font_weight(FontWeight::MEDIUM).text_color(theme::muted()).child(words).into_any_element()
}

/// The rows that scroll, each with its heading, and those that stay.
fn drawn_rows(list: &'static str, rows: &[Row], lit: usize, cx: &mut Context<Workspace>) -> (Vec<AnyElement>, Vec<(Do, AnyElement)>) {
    let (mut scrolled, mut fixed) = (Vec::new(), Vec::new());
    for (index, row) in rows.iter().enumerate() {
        let drawn = draw_row(list, index, row, lit == index, cx);
        if row.fixed {
            fixed.push((row.does.clone(), drawn));
        } else {
            scrolled.extend(row.group.map(heading));
            scrolled.push(drawn);
        }
    }
    (scrolled, fixed)
}

/// Three rows that stand for what is still loading.
fn loading(id: &'static str) -> AnyElement {
    let row = |n: usize| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(8.))
            .h(theme::sz(30.))
            .px(theme::sz(8.))
            .child(motion::skeleton((id, n * 2), 28., 10.))
            .child(motion::skeleton((id, n * 2 + 1), 260. - 60. * n as f32, 10.))
    };
    div().flex().flex_col().p(theme::sz(4.)).children((0..3).map(row)).into_any_element()
}

/// A quiet line where rows would be.
fn nothing(words: impl Into<SharedString>) -> AnyElement {
    div().flex_none().px(theme::sz(12.)).py(theme::sz(10.)).text_size(theme::sz(12.5)).text_color(theme::muted()).child(words.into()).into_any_element()
}

/// The list `name` that hangs from its field: a search at its top, the rows, and those that stay at
/// its foot. `instead`: what there is while there are no rows.
fn hanging(ws: &Workspace, form: &NewSessionForm, name: &'static str, search: Option<&Entity<TextInput>>, instead: AnyElement, cx: &mut Context<Workspace>) -> Option<Stateful<Div>> {
    if ws.dialog.list() != Some(name) {
        return None;
    }
    let rows = list_rows(ws, form, name, cx);
    let (scrolled, fixed) = drawn_rows(name, &rows, form.lit, cx);
    let search = search.map(|input| {
        div().flex().flex_none().items_center().gap(theme::sz(8.)).h(theme::sz(SEARCH)).px(theme::sz(12.)).border_b_1().border_color(theme::border()).child(glyph(icons::SEARCH, 14., theme::muted())).child(div().flex_1().min_w_0().child(input.clone()))
    });
    // What stays, and the search, have their place first.
    let taken = if search.is_some() { SEARCH } else { 0. } + if fixed.is_empty() { 0. } else { fixed.len() as f32 * ROW + 2. * ui::ROWS_PAD + 1. } + 2.;
    let high = theme::sz(shown_height(&rows, HANGS - taken));
    let list = if scrolled.is_empty() { instead } else { ui::scroll_rows((name, 0usize), &form.list_scroll, high, scrolled) };
    let foot = (!fixed.is_empty()).then(|| div().flex().flex_col().flex_none().p(theme::sz(4.)).border_t_1().border_color(theme::border()).children(fixed.into_iter().map(|(_, row)| row)));
    Some(panel(name, cx).max_h(theme::sz(HANGS)).children(search).child(list).children(foot))
}

/// How high a list that hangs can be, and the search at its top.
const HANGS: f32 = 312.;
const SEARCH: f32 = 36.;

/// The box of what hangs from a field. What is in it scrolls, not the box.
fn panel(name: &'static str, cx: &mut Context<Workspace>) -> Stateful<Div> {
    div()
        .id((name, 1usize))
        .occlude()
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .rounded(theme::sz(10.))
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::dialog())
        .shadow_lg()
        .text_size(theme::sz(13.))
        .line_height(theme::sz(19.))
        .text_color(theme::text())
        .font_weight(FontWeight::NORMAL)
        .on_mouse_down_out(cx.listener(Workspace::press_beside_list))
}

/// `field` with its list under it, which has a width of its own.
fn below(field: impl IntoElement, list: Option<Stateful<Div>>, right: bool) -> Div {
    let place = MenuPlace { right, up: false };
    let list = list.map(|list| deferred(crate::menus::hang(list.into_any_element(), place, false).under_the_title()).with_priority(ui::DIALOG_LIST_LAYER));
    div().relative().flex().min_w_0().child(field).children(list)
}

fn section(name: &'static str, field: impl IntoElement) -> Div {
    div().flex().flex_col().flex_1().min_w_0().gap(theme::sz(6.)).child(label(name)).child(field)
}

// ----- the dialog --------------------------------------------------------------------------

/// The main button.
pub fn action(ws: &Workspace, form: &NewSessionForm, cx: &App) -> MainAction {
    let (words, can) = form::main_label(&form.choice, form.busy, ws.new_session_reach(form), !form.project_id.is_empty(), &form.named(cx));
    MainAction::new(words).when(can).working(form.busy).key(crate::keymap::label(&crate::workspace::DialogGo))
}

/// What went wrong at the start, over the buttons.
pub fn notice(form: &NewSessionForm, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    form.problem.as_ref().map(|problem| told("ns-details", problem, form.details, None, cx))
}

/// A problem in words, with what git or GitHub said behind "Details".
fn told(id: &'static str, problem: &form::Problem, details: bool, more: Option<AnyElement>, cx: &mut Context<Workspace>) -> AnyElement {
    let raw = !problem.raw.is_empty() && problem.raw != problem.words;
    let actions = raw.then(|| link(id, if details { "Hide details" } else { "Details" }, Do::Details, cx)).into_iter().chain(more).collect();
    let said = (raw && details).then(|| {
        mono_box().id((id, 1usize)).max_h(theme::sz(84.)).overflow_y_scroll().child(problem.raw.clone())
    });
    div().flex().flex_col().gap(theme::sz(6.)).child(ui::notice(Tone::Bad, problem.words.clone(), None, actions)).children(said).into_any_element()
}

fn mono_box() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::sz(2.))
        .px(theme::sz(10.))
        .py(theme::sz(8.))
        .rounded(theme::sz(RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::raised())
        .font_family(theme::MONO_FONT)
        .text_size(theme::sz(11.5))
        .line_height(theme::sz(17.))
        .text_color(theme::text_soft())
}

/// At the left of the buttons: "Create more", and what it started last.
pub fn aside(form: &NewSessionForm, cx: &mut Context<Workspace>) -> AnyElement {
    let more = div().id("ns-more").flex().flex_none().items_center().gap(theme::sz(8.)).text_size(theme::sz(13.)).text_color(theme::text_soft()).child(ui::switch("ns-more-switch", form.more)).child("Create more");
    div()
        .flex()
        .items_center()
        .gap(theme::sz(12.))
        .min_w_0()
        .child(does(more, Do::More, cx))
        .children(form.started.as_ref().map(|started| cut(format!("Started {started}")).text_size(theme::sz(12.)).text_color(theme::muted())))
        .into_any_element()
}

pub fn render(ws: &Workspace, form: &NewSessionForm, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sz(16.))
        .child(where_it_runs(ws, form, cx))
        .child(create_from(ws, form, window, cx))
        .child(section("Agent", agent_field(ws, form, window, cx)))
        .child(advanced(ws, form, window, cx))
        .into_any_element()
}

fn where_it_runs(ws: &Workspace, form: &NewSessionForm, cx: &mut Context<Workspace>) -> Div {
    let server = ws.server.state.as_ref().filter(|_| form.on_server);
    let project = match server {
        Some(server) if form.aimed => server.projects.iter().find(|p| p.id == form.project_id),
        _ => ws.state.project(&form.project_id),
    };
    let value = match project {
        Some(project) => cut(project.name.clone()),
        None => cut("Pick a project").text_color(theme::muted()),
    };
    let reached = ws.new_session_reach(form) == Reach::Ready;
    let no_project = if reached { "No project has this name.".to_string() } else { format!("The projects on {} show once it is connected.", ws.server.name()) };
    let list = hanging(ws, form, form::PROJECTS, Some(&form.project_query), nothing(no_project), cx);
    let folder = glyph(icons::FOLDER, 14., theme::muted()).into_any_element();
    let projects = ui::list_below(field(ws, form::PROJECTS, Some(folder), value, None, cx), list.map(|list| list.w_full().into_any_element()));

    let (sign, name) = if form.on_server { (icons::SERVER, ws.server.name()) } else { (icons::MONITOR, crate::platform::this_computer_label().to_string()) };
    let state = form.on_server.then(|| {
        let (words, color) = server_state(ws);
        div().flex().flex_none().items_center().gap(theme::sz(6.)).text_size(theme::sz(12.)).text_color(theme::muted()).child(ui::dot(color)).child(words).into_any_element()
    });
    let list = hanging(ws, form, form::RUN_ON, None, div().into_any_element(), cx);
    let run_on = ui::list_below(field(ws, form::RUN_ON, Some(glyph(sign, 14., theme::muted()).into_any_element()), cut(name.clone()), state, cx), list.map(|list| list.w_full().into_any_element()));

    let under = match ws.new_session_reach(form) {
        Reach::Offline => Some(div().flex().items_center().gap(theme::sz(6.)).child(line(format!("{name} is offline."), theme::muted())).child(link("ns-connect", "Connect…", Do::ManageServers, cx))),
        Reach::Connecting => Some(div().flex().items_center().gap(theme::sz(6.)).child(motion::spinner("ns-connecting", 12., theme::muted())).child(line(format!("Connecting to {name}…"), theme::muted()))),
        Reach::Ready if form.on_server && form.project_id.is_empty() => Some(div().flex().items_center().gap(theme::sz(6.)).child(line(format!("This project is not on {name}."), theme::muted())).child(link("ns-copy", "Manage servers…", Do::ManageServers, cx))),
        Reach::Ready => None,
    };
    div().flex().flex_col().gap(theme::sz(6.)).child(div().flex().gap(theme::sz(12.)).child(section("Project", projects)).child(section("Run on", run_on))).children(under)
}

// ----- "Create from" -----------------------------------------------------------------------

fn create_from(ws: &Workspace, form: &NewSessionForm, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let head = |chip: Option<Div>| div().flex().items_center().justify_between().gap(theme::sz(12.)).h(theme::sz(22.)).child(label("Create from")).children(chip);
    let part = div().flex().flex_col();
    if form.plain {
        return part.gap(theme::sz(4.)).child(head(None)).child(plain_folder(form, cx));
    }
    let chip = (form.choice.from == From::New).then(|| base_chip(ws, form, cx));
    part.child(head(chip)).child(tabs(form, cx)).child(div().flex().flex_col().gap(theme::sz(6.)).pt(theme::sz(8.)).child(tab(ws, form, window, cx)))
}

/// A folder without git has no branches to choose from.
fn plain_folder(form: &NewSessionForm, cx: &mut Context<Workspace>) -> Div {
    let folder = form.choice.worktree.as_deref().map(folder_name).unwrap_or_default();
    div()
        .flex()
        .flex_col()
        .gap(theme::sz(6.))
        .child(picked(Mark::Icon(icons::FOLDER), folder, false, None, None, cx))
        .child(div().flex().items_center().gap(theme::sz(6.)).child(line("This folder has no git, so the session works in the folder itself.", theme::muted())).child(link("ns-set-up-git", "Set up git", Do::SetUpGit, cx)))
}

fn tabs(form: &NewSessionForm, cx: &mut Context<Workspace>) -> Div {
    let all = [(From::New, icons::SPARKLE, "New"), (From::PullRequest, icons::PULL_REQUEST, "Pull request"), (From::Branch, icons::BRANCH, "Branch"), (From::Worktree, icons::WORKTREE, "Worktree")];
    // The server opens a new branch, a pull request or a worktree; its branches are not listed.
    let shown = all.into_iter().filter(|(from, ..)| !(form.on_server && *from == From::Branch));
    let tab = |(from, sign, name): (From, &'static [u8], &'static str)| {
        let on = form.choice.from == from;
        let tab = div()
            .id(name)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(theme::sz(40.))
            .h(theme::sz(30.))
            .rounded_t(theme::sz(6.))
            .aria_label(name)
            .tooltip(ui::tip(name))
            .when(!on, |d| d.hover(|s| s.bg(theme::tint())).active(|s| s.bg(theme::selected())))
            .child(glyph(sign, 16., if on { theme::text_strong() } else { theme::muted() }))
            .when(on, |d| d.child(div().absolute().left_0().right_0().bottom(px(-1.)).h(px(2.)).bg(theme::text_strong())));
        does(tab, Do::Tab(from), cx)
    };
    div().flex().items_end().gap(theme::sz(4.)).border_b_1().border_color(theme::border()).children(shown.map(tab).collect::<Vec<_>>())
}

/// What the default branch is like now, for the chip's tooltip, and whether it could not be fetched.
fn base_note(ws: &Workspace, form: &NewSessionForm) -> (String, bool) {
    if form.on_server {
        return (format!("{} fetches origin first, so the branch starts from the latest commit", ws.server.name()), false);
    }
    if let Some(base) = &form.choice.base {
        return (format!("The new branch starts from {base}"), false);
    }
    match &form.fresh {
        None => ("Fetching the latest commit…".into(), false),
        Some(FreshBase { base, .. }) if ws.state.prefs.fresh_main_off => (format!("Starts from {base} as it is on {}. Settings, Git and projects, can fetch it first.", crate::platform::this_computer()), false),
        Some(FreshBase { fetched: true, newest_commit: Some(at), .. }) => (format!("Fetched just now, newest commit {}", ago_secs(now() - at)), false),
        Some(FreshBase { fetched: true, .. }) => ("Fetched just now".into(), false),
        Some(FreshBase { base, .. }) => (format!("Could not fetch (offline?). The branch starts from {base} as it is on {}.", crate::platform::this_computer()), true),
    }
}

/// The branch that a new one starts from. A press opens the list of the others (this computer).
fn base_chip(ws: &Workspace, form: &NewSessionForm, cx: &mut Context<Workspace>) -> Div {
    let (note, bad) = base_note(ws, form);
    let waits = !form.on_server && form.fresh.is_none() && form.choice.base.is_none();
    let color = if bad { theme::modified() } else { theme::text_soft() };
    let open = ws.dialog.list() == Some(form::BASE);
    let sign = if waits { motion::spinner("ns-fetching", 12., theme::muted()).into_any_element() } else { glyph(if bad { icons::WARNING } else { icons::BRANCH }, 12., color).into_any_element() };
    let chip = div()
        .id(form::BASE)
        .flex()
        .min_w_0()
        .max_w(theme::sz(320.))
        .items_center()
        .gap(theme::sz(6.))
        .h(theme::sz(22.))
        .px(theme::sz(8.))
        .rounded(theme::sz(6.))
        .border_1()
        .border_color(if open { theme::accent() } else { theme::border() })
        .font_family(theme::MONO_FONT)
        .text_size(theme::sz(11.5))
        .text_color(color)
        .child(sign)
        .child(cut(form.choice.base.clone().unwrap_or_else(|| default_base(ws, form))))
        .when(!open, |d| d.tooltip(ui::tip(note)));
    if form.on_server {
        return div().flex().min_w_0().child(chip);
    }
    let chip = chip.child(glyph(icons::CHEVRONS, 11., theme::muted())).when(!open, |d| d.hover(|s| s.bg(theme::tint())).active(|s| s.bg(theme::selected())));
    let instead = match &form.branches {
        None => loading("ns-base-loading"),
        Some(Err(err)) => nothing(form::problem(form::Tried::Worktree, err).words),
        Some(Ok(_)) => nothing("No branch has this name."),
    };
    let list = hanging(ws, form, form::BASE, Some(&form.base_query), instead, cx).map(|list| list.w(theme::sz(340.)));
    below(does(chip, Do::List(form::BASE), cx), list, true)
}

fn tab(ws: &Workspace, form: &NewSessionForm, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let part = div().flex().flex_col().gap(theme::sz(6.));
    match form.choice.from {
        From::New => {
            let named = form.named(cx);
            let wrong = matches!(named, Named::Taken(_) | Named::Bad);
            part.child(div().flex().child(typed(&form.branch, icons::SEARCH, wrong, window, cx))).children(new_branch_line(ws, form, named, cx))
        }
        From::PullRequest => match &form.choice.pull_request {
            Some(hit) => part.child(picked(Mark::Number(hit.number), hit.title.clone(), false, Some(hit.author.clone()), Some(pr_state(hit)), cx)),
            None => part.child(div().flex().child(typed(&form.pr_query, icons::SEARCH, form.pr_elsewhere.is_some(), window, cx))).child(pull_requests(ws, form, window, cx)),
        },
        From::Branch => match &form.choice.branch {
            Some(branch) => part.child(picked(Mark::Icon(icons::BRANCH), branch.name.clone(), true, (!branch.local).then(|| "on origin".to_string()), None, cx)),
            None => {
                let instead = match &form.branches {
                    None => loading("ns-branches-loading"),
                    Some(Err(err)) => nothing(form::problem(form::Tried::Worktree, err).words),
                    Some(Ok(list)) if list.is_empty() => nothing("This project has no branch yet."),
                    Some(Ok(_)) => nothing("No branch has this name."),
                };
                part.child(div().flex().child(typed(&form.branch_query, icons::SEARCH, false, window, cx))).child(tab_list(ws, form, "ns-branches", instead, window, cx))
            }
        },
        From::Worktree => match &form.choice.worktree {
            Some(path) => {
                let branch = worktrees(ws, form).into_iter().find(|(p, _)| p == path).map(|(_, branch)| branch).unwrap_or_default();
                let folder = folder_name(path);
                let (name, folder) = if branch.is_empty() { (folder, None) } else { (branch, Some(folder)) };
                part.child(picked(Mark::Icon(icons::WORKTREE), name, true, folder, None, cx)).children(conversations(ws, form, cx))
            }
            None => part.child(div().flex().child(typed(&form.worktree_query, icons::SEARCH, false, window, cx))).child(tab_list(ws, form, "ns-worktrees", nothing("No worktree has this name."), window, cx)),
        },
    }
}

/// What the name in the field means, when it is not simply a new branch.
fn new_branch_line(ws: &Workspace, form: &NewSessionForm, named: Named, cx: &mut Context<Workspace>) -> Option<Div> {
    let base = form.choice.base.clone().unwrap_or_else(|| default_base(ws, form));
    Some(match named {
        Named::New => return None,
        Named::Here => line(format!("This branch exists. The session opens it as it is; {base} is not used."), theme::muted()),
        Named::OnOrigin => line(format!("This branch exists on origin. The session opens it as it is there; {base} is not used."), theme::muted()),
        Named::Bad => line("Git does not take this name for a branch.", theme::error_text()),
        Named::Taken(path) => div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(theme::sz(4.))
            .child(line(format!("This branch is checked out in {}.", folder_name(&path)), theme::error_text()))
            .child(link("ns-use-worktree", "Use that worktree", Do::Worktree(path), cx)),
    })
}

/// What is picked, in place of its field and list, and what takes it back.
fn picked(mark: Mark, name: String, mono: bool, note: Option<String>, state: Option<(&'static str, Hsla)>, cx: &mut Context<Workspace>) -> Div {
    let plain = matches!(mark, Mark::Icon(data) if std::ptr::eq(data, icons::FOLDER));
    let mark = match mark {
        Mark::Icon(data) => glyph(data, 15., theme::text_soft()).into_any_element(),
        Mark::Number(number) => div().flex_none().font_family(theme::MONO_FONT).text_size(theme::sz(12.)).text_color(theme::muted()).child(format!("#{number}")).into_any_element(),
        Mark::None => div().into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap(theme::sz(8.))
        .h(theme::sz(40.))
        .pl(theme::sz(12.))
        .pr(theme::sz(6.))
        .rounded(theme::sz(RADIUS))
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::raised())
        .text_size(theme::sz(13.))
        .child(mark)
        .child(cut(name).flex_1().text_color(theme::text_strong()).when(mono, |d| d.font_family(theme::MONO_FONT).text_size(theme::sz(12.5))))
        .children(note.map(|note| cut(note).flex_none().max_w(gpui::relative(0.4)).text_size(theme::sz(12.)).text_color(theme::muted())))
        .children(state.map(|(words, color)| div().flex_none().px(theme::sz(6.)).rounded(theme::sz(4.)).bg(color.opacity(0.12)).text_size(theme::sz(11.)).line_height(theme::sz(18.)).text_color(color).child(words)))
        .when(!plain, |d| d.child(does(ui::quiet_icon("ns-unpick", icons::CLOSE, "Pick another"), Do::Unpick, cx)))
}

/// How high the list of a tab can be in a window of this height, both without the size of the text.
/// A low window has the agent in view under it. In one lower still the dialog scrolls, and the row
/// that the keys come to must not be under its buttons.
fn tab_room(window: f32) -> f32 {
    match window {
        ..480. => 78.,
        480. ..640. => 112.,
        _ => 180.,
    }
}

/// The list under the field of a tab.
fn tab_list(ws: &Workspace, form: &NewSessionForm, name: &'static str, instead: AnyElement, window: &Window, cx: &mut Context<Workspace>) -> AnyElement {
    let rows = tab_rows(ws, form, cx);
    // While another list is open the keys are for that one.
    let lit = if ws.dialog.list().is_none() { form.lit } else { usize::MAX };
    let (scrolled, _) = drawn_rows(name, &rows, lit, cx);
    let most = tab_room(f32::from(window.viewport_size().height) / theme::scale());
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(theme::sz(RADIUS))
        .border_1()
        .border_color(theme::border())
        .text_size(theme::sz(13.))
        .line_height(theme::sz(19.))
        .child(if scrolled.is_empty() { instead } else { ui::scroll_rows((name, 0usize), &form.tab_scroll, theme::sz(shown_height(&rows, most)), scrolled) })
        .into_any_element()
}

fn pull_requests(ws: &Workspace, form: &NewSessionForm, window: &Window, cx: &mut Context<Workspace>) -> AnyElement {
    if let Some(link) = &form.pr_elsewhere {
        let repo = link.repo.clone().unwrap_or_default();
        return line(format!("#{} is in {repo}, which is another project.", link.number), theme::error_text()).into_any_element();
    }
    if let Some(problem) = &form.pr_problem {
        let again = link("ns-search-again", "Try again", Do::SearchAgain, cx);
        return told("ns-search-details", problem, form.details, Some(again), cx);
    }
    let instead = match &form.pr_hits {
        None => loading("ns-prs-loading"),
        Some(_) if form.pr_query.read(cx).text().trim().is_empty() => nothing("No open pull requests."),
        Some(_) => nothing("No open pull request matches. A number finds a closed one."),
    };
    tab_list(ws, form, "ns-prs", instead, window, cx)
}

/// A worktree with earlier conversations of the agent can carry one on.
fn conversations(ws: &Workspace, form: &NewSessionForm, cx: &mut Context<Workspace>) -> Option<Div> {
    form.history.as_ref().filter(|list| !list.is_empty())?;
    let value = match &form.choice.conversation {
        Some(conversation) => cut(conversation.title.clone()),
        None => cut("New conversation"),
    };
    let age = form.choice.conversation.as_ref().map(|c| div().flex_none().text_size(theme::sz(12.)).text_color(theme::muted()).child(ago(c.updated)).into_any_element());
    let list = hanging(ws, form, form::CONVERSATIONS, None, div().into_any_element(), cx).map(|list| list.w_full().into_any_element());
    Some(setting("Conversation", ui::list_below(field(ws, form::CONVERSATIONS, None, value, age, cx), list)).pt(theme::sz(2.)))
}

// ----- the agent ---------------------------------------------------------------------------

fn agent_field(ws: &Workspace, form: &NewSessionForm, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let choice = &form.choice;
    let agent = choice.agent;
    let account = accounts(ws, form).into_iter().map(|(account, _)| account).find(|account| choice.account.as_ref() == Some(&account.id));
    let words = form.words(cx);
    let model = Some(words.model.trim().to_string()).filter(|model| !model.is_empty()).or_else(|| form::aliases(agent).iter().find(|(_, alias)| choice.alias == Some(alias)).map(|(name, _)| name.to_string()));
    let more = |words: String, color: Hsla| div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(color).child(format!(" · {words}"));
    let value = div()
        .flex()
        .overflow_hidden()
        .child(div().flex_none().child(agent.name()))
        .when(agent.uses_accounts(), |d| match &account {
            Some(account) => d.child(more(account.display(), theme::muted())),
            // What a server has is not known before it answers.
            None if ws.new_session_reach(form) != Reach::Ready => d,
            None => d.child(more("no account".into(), theme::modified())),
        })
        .children(model.filter(|_| agent.uses_accounts()).map(|model| more(model, theme::muted()).flex_none().max_w(gpui::relative(0.4))));
    let chat = choice.view == SessionView::Chat && agent.uses_accounts() && !form.on_server;
    let view = agent.uses_accounts().then(|| glyph(if chat { icons::CHAT } else { icons::TERMINAL }, 15., theme::muted()).into_any_element());
    let field = field(ws, form::AGENT, Some(icons::brand(icons::agent_brand(agent), 16.)), value, view, cx);
    let panel = (ws.dialog.list() == Some(form::AGENT)).then(|| agent_panel(ws, form, window, cx));
    below(field, panel, false)
}

/// How high the panel is for every agent, so that it stays where it is when another one is picked,
/// and how high the accounts in it can be before they scroll.
const PANEL: f32 = 250.;
const ACCOUNTS: f32 = 4. * ROW + 2. * ui::ROWS_PAD;

/// The agents at the left, the accounts of the one that is picked, its models, and how it opens.
fn agent_panel(ws: &Workspace, form: &NewSessionForm, window: &Window, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let agent = form.choice.agent;
    let rail = AGENTS.map(|one| {
        let on = one == agent;
        let mark = div()
            .id(one.name())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::sz(34.))
            .rounded(theme::sz(8.))
            .aria_label(one.name())
            .tooltip(ui::tip(one.name()))
            .when(on, |d| d.bg(theme::selected()))
            .when(!on, |d| d.hover(|s| s.bg(theme::hover())).active(|s| s.bg(theme::selected())))
            .child(icons::brand(icons::agent_brand(one), 18.));
        does(mark, Do::Agent(one), cx)
    });
    let rail = div().flex().flex_col().flex_none().items_center().gap(theme::sz(4.)).w(theme::sz(44.)).children(rail);
    let column = || div().flex().flex_col().min_h_0().min_w_0().overflow_hidden().rounded(theme::sz(8.)).bg(theme::raised());
    let title = |words: &'static str| div().flex_none().px(theme::sz(12.)).pt(theme::sz(8.)).child(label(words));
    let body = div().flex().flex_1().min_h_0().gap(theme::sz(6.)).p(theme::sz(6.)).child(rail);
    if !agent.uses_accounts() {
        let words = column().flex_1().child(title("Shell")).child(nothing("A plain terminal. It needs no account."));
        return panel(form::AGENT, cx).w(theme::sz(520.)).h(theme::sz(PANEL)).child(body.child(words));
    }
    let rows = agent_rows(ws, form, cx);
    let (scrolled, fixed) = drawn_rows(form::AGENT, &rows, form.lit, cx);
    let (add, models): (Vec<_>, Vec<_>) = fixed.into_iter().partition(|(does, _)| matches!(does, Do::AddAccount));
    let of = |rows: Vec<(Do, AnyElement)>| rows.into_iter().map(|(_, row)| row);
    let none = scrolled.is_empty().then(|| match ws.new_session_reach(form) {
        Reach::Ready => nothing(format!("No {} account yet.", agent.name())),
        _ => nothing(format!("The accounts on {} show once it is connected.", ws.server.name())),
    });
    let accounts = column()
        .flex_1()
        .child(title("Account"))
        .children(none)
        .when(!scrolled.is_empty(), |d| d.child(ui::scroll_rows((form::AGENT, 2usize), &form.list_scroll, theme::sz(shown_height(&rows, ACCOUNTS)), scrolled)))
        .child(div().flex().flex_col().flex_none().px(theme::sz(4.)).pb(theme::sz(4.)).children(of(add)));
    let focused = form.other_model.read(cx).focus_handle_clone().is_focused(window);
    let other = div()
        .flex()
        .flex_none()
        .items_center()
        .mx(theme::sz(6.))
        .mt(theme::sz(4.))
        .mb(theme::sz(6.))
        .h(theme::sz(30.))
        .px(theme::sz(8.))
        .rounded(theme::sz(6.))
        .border_1()
        .border_color(if focused { theme::accent() } else { theme::border_strong() })
        .bg(theme::input())
        .child(form.other_model.clone());
    let models = column()
        .flex_none()
        .w(theme::sz(176.))
        .child(title("Model"))
        .child(div().id("ns-models").flex().flex_col().min_h_0().overflow_y_scroll().p(theme::sz(4.)).pb_0().children(of(models)))
        .child(other);
    // The server's sessions are terminals.
    let foot = (!form.on_server).then(|| {
        let view = |id: &'static str, view: SessionView, sign: &'static [u8], words: &'static str, cx: &mut Context<Workspace>| {
            let on = form.choice.view == view;
            does(ui::segment(id, on, words).h(theme::sz(26.)).gap(theme::sz(6.)).flex_row_reverse().child(glyph(sign, 14., if on { theme::text_strong() } else { theme::muted() })), Do::View(view), cx)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(12.))
            .px(theme::sz(12.))
            .py(theme::sz(6.))
            .border_t_1()
            .border_color(theme::border())
            .child(label("Open in"))
            .child(ui::segmented().child(view("ns-view-chat", SessionView::Chat, icons::CHAT, "Chat", cx)).child(view("ns-view-terminal", SessionView::Terminal, icons::TERMINAL, "Terminal", cx)))
    });
    panel(form::AGENT, cx).w(theme::sz(520.)).h(theme::sz(PANEL)).child(body.child(accounts).child(models)).children(foot)
}

// ----- Advanced ----------------------------------------------------------------------------

/// A row of a name and its control.
fn setting(name: &'static str, control: impl IntoElement) -> Div {
    div().flex().items_center().gap(theme::sz(12.)).min_h(theme::sz(FIELD)).child(div().flex_none().w(theme::sz(NAME)).child(label(name))).child(div().flex_1().min_w_0().child(control))
}

/// A text field of a [`setting`].
fn boxed(input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let focused = input.read(cx).focus_handle_clone().is_focused(window);
    div().flex().items_center().h(theme::sz(FIELD)).px(theme::sz(10.)).rounded(theme::sz(RADIUS)).border_1().border_color(if focused { theme::accent() } else { theme::border_strong() }).bg(theme::input()).child(input.clone())
}

fn advanced(ws: &Workspace, form: &NewSessionForm, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let fold = div()
        .id("ns-advanced")
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sz(6.))
        .h(theme::sz(24.))
        .pl(theme::sz(4.))
        .pr(theme::sz(8.))
        .ml(theme::sz(-4.))
        .rounded(theme::sz(6.))
        .text_size(theme::sz(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_soft())
        .hover(|s| s.bg(theme::tint()).text_color(theme::text()))
        .active(|s| s.bg(theme::selected()))
        .child(glyph(if form.advanced { icons::CHEVRON_DOWN } else { icons::CHEVRON }, 12., theme::muted()))
        .child("Advanced");
    let head = div().flex().child(does(fold, Do::Advanced, cx));
    let part = div().flex().flex_col().gap(theme::sz(8.)).child(head);
    if !form.advanced {
        return part;
    }
    let choice = &form.choice;
    let mode = choice.mode_applies().then(|| {
        let value = form::modes(choice.agent).iter().find(|(_, mode)| choice.mode == Some(mode)).map_or("Default", |(words, _)| words);
        let list = hanging(ws, form, form::MODES, None, div().into_any_element(), cx).map(|list| list.w_full().into_any_element());
        setting("Permission mode", ui::list_below(field(ws, form::MODES, None, cut(value), None, cx), list))
    });
    // Who pushes and who `gh` is, where there is more than one.
    let several = !form.on_server && !form.plain && ws.github.list.as_ref().is_some_and(|list| list.len() > 1);
    let github = several.then(|| {
        let value = ws.github_account_for(&form.project_id).unwrap_or_else(|| "The one gh uses".into());
        let list = hanging(ws, form, form::GITHUB, None, div().into_any_element(), cx).map(|list| list.w_full().into_any_element());
        let field = ui::list_below(field(ws, form::GITHUB, None, cut(value), None, cx), list);
        setting("GitHub account", div().flex().items_center().gap(theme::sz(12.)).child(field.flex_1()).child(hint("Changes it for the whole project").flex_none()))
    });
    let commands = setting("Commands", div().flex().child(link("ns-commands", if form.commands { "Hide commands" } else { "Show commands" }, Do::Commands, cx)));
    let lines = form.commands.then(|| mono_box().children(commands_of(ws, form, cx).into_iter().map(|line| div().child(format!("$ {line}")))));
    part.child(setting("Session name", boxed(&form.name, window, cx)))
        .when(form.names_fork(), |d| d.child(setting("Branch name", boxed(&form.fork_branch, window, cx))))
        .children(mode)
        .children(github)
        .child(commands)
        .children(lines)
}

/// What a shell session starts here: `zsh -l`, `powershell -NoLogo`.
fn shell_line() -> String {
    // Kept: on Windows the shell is found on PATH, which is too slow for each frame.
    static LINE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let shell = glasscode_core::sys::default_shell();
        let program = Path::new(&shell.program);
        let name = if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { program.file_stem() } else { program.file_name() };
        let name = name.map_or_else(|| shell.program.clone(), |n| n.to_string_lossy().into_owned());
        std::iter::once(name).chain(shell.session_args).collect::<Vec<_>>().join(" ")
    });
    LINE.clone()
}

/// What will run, in short: the folders start at home, and the account has its name and not its
/// folder.
fn commands_of(ws: &Workspace, form: &NewSessionForm, cx: &App) -> Vec<String> {
    let choice = &form.choice;
    let words = form.words(cx);
    let project = if form.on_server { ws.server.state.as_ref().and_then(|s| s.projects.iter().find(|p| p.id == form.project_id)) } else { ws.state.project(&form.project_id) };
    let name = project.map(|p| p.name.clone()).unwrap_or_default();
    let mut lines = Vec::new();
    if form.on_server {
        lines.push(format!("ssh {}", ws.server.config.as_ref().map(|c| c.ssh_target.clone()).unwrap_or_default()));
    }
    let trees = if form.on_server { "~/.glasscode/worktrees".to_string() } else { crate::settings_ui::tilde(&glasscode_core::paths::worktrees_dir()).replace('\\', "/") };
    // The folder that the project's settings file names, as `add_worktree` makes it.
    let template = project.and_then(|p| ws.project_file(&p.id)).and_then(|l| l.settings.worktree_folder.as_deref());
    let folder = |branch: &str| format!("{trees}/{}", glasscode_core::project_settings::worktree_dir(Path::new(""), &name, branch, template).to_string_lossy().replace('\\', "/"));
    match (choice.from, &choice.pull_request, &choice.branch, &choice.worktree) {
        (From::New, ..) => {
            let typed = form::branch_name(&words.branch);
            let branch = if typed.is_empty() { form.generated.clone() } else { typed };
            let base = choice.base.clone().unwrap_or_else(|| default_base(ws, form));
            match form.named(cx) {
                Named::Here => lines.push(format!("git worktree add {} {branch}", folder(&branch))),
                Named::OnOrigin => lines.extend([format!("git fetch origin {branch}"), format!("git worktree add {} -b {branch} origin/{branch}", folder(&branch))]),
                _ => {
                    if let Some(remote) = base.strip_prefix("origin/").filter(|_| form.on_server || !ws.state.prefs.fresh_main_off) {
                        lines.push(format!("git fetch origin {remote}"));
                    }
                    lines.push(format!("git worktree add {} -b {branch} {base}", folder(&branch)));
                }
            }
        }
        (From::PullRequest, Some(hit), ..) if hit.same_repo => {
            lines.push(format!("git fetch origin {}", hit.head));
            lines.push(format!("git worktree add {} {}", folder(&hit.head), hit.head));
        }
        (From::PullRequest, Some(hit), ..) => {
            let typed = form::branch_name(&words.fork_branch);
            let branch = if typed.is_empty() { format!("pr/{}", hit.number) } else { typed };
            lines.push(format!("git fetch origin pull/{}/head", hit.number));
            lines.push(format!("git worktree add {} -b {branch}", folder(&format!("pr/{}", hit.number))));
        }
        (From::Branch, _, Some(branch), _) if branch.local => lines.push(format!("git worktree add {} {}", folder(&branch.name), branch.name)),
        (From::Branch, _, Some(branch), _) => lines.extend([format!("git fetch origin {}", branch.name), format!("git worktree add {} -b {name} origin/{name}", folder(&branch.name), name = branch.name)]),
        (From::Worktree, _, _, Some(path)) => lines.push(format!("cd {}", crate::settings_ui::tilde(path).replace('\\', "/"))),
        _ => {}
    }
    let mut run: Vec<String> = Vec::new();
    match choice.agent {
        // The server starts its own shell there.
        AgentKind::Shell if form.on_server => run.push("zsh -l".into()),
        AgentKind::Shell => run.push(shell_line()),
        agent => {
            let claude = agent == AgentKind::Claude;
            run.push(if claude { "claude" } else { "codex" }.into());
            if let Some(conversation) = &choice.conversation {
                run.push(format!("{} {}", if claude { "--resume" } else { "resume" }, conversation.id));
            }
            if let Some(model) = Some(words.model.trim()).filter(|model| !model.is_empty()).or(choice.alias) {
                run.push(format!("--model {model}"));
            }
            if let Some(mode) = choice.mode.filter(|_| choice.mode_applies()) {
                if claude { run.push(format!("--permission-mode {mode}")) } else { run.extend(glasscode_core::agents::codex_mode_args(Some(mode))) }
            }
            if let Some((account, _)) = accounts(ws, form).into_iter().find(|(account, _)| choice.account.as_ref() == Some(&account.id)) {
                run.push(format!("  # as {}", account.label));
            }
        }
    }
    lines.push(run.join(" "));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(group: Option<&'static str>, fixed: bool) -> Row {
        Row { group, fixed, ..Row::new(Do::Here, Mark::None, "x") }
    }

    #[test]
    fn a_row_is_found_past_the_headings() {
        // A heading, two rows, a heading, one row, and one that stays at the foot.
        let rows = [row(Some("Recent"), false), row(None, false), row(Some("Projects"), false), row(None, true)];
        assert_eq!(child_of(&rows, 0), Some(0), "the first row shows with its heading");
        assert_eq!(child_of(&rows, 1), Some(2));
        assert_eq!(child_of(&rows, 2), Some(4));
        assert_eq!(child_of(&rows, 3), None);
        assert_eq!(child_of(&rows, 9), None);
    }

    #[test]
    fn a_list_is_as_high_as_its_rows() {
        // Two headings, two rows of one line, one of two; the row at the foot is not of them.
        let two = Row { under: Some("acme/shop".into()), ..row(None, false) };
        let rows = [row(Some("Recent"), false), two, row(Some("Projects"), false), row(None, true)];
        let all = 2. * HEADING + 2. * ROW + ROW_OF_TWO + 2. * ui::ROWS_PAD;
        assert_eq!(rows_height(&rows), all);
        assert_eq!((shown_height(&rows, all), shown_height(&rows, 900.)), (all, all));
        // Less room: it ends in the middle of the last row there is room for the half of.
        assert_eq!(shown_height(&rows, all - 1.), all - ui::ROWS_PAD - ROW / 2.);
        // Or at the end of the room, when that would leave much of it.
        let long: Vec<Row> = (0..3).map(|n| row(Some("Many").filter(|_| n == 2), false)).collect();
        assert_eq!(shown_height(&long, 90.), 90.);
    }

    #[test]
    fn a_low_window_has_shorter_lists_in_the_tabs() {
        assert_eq!([900., 900. / 1.3, 560., 560. / 1.3].map(tab_room), [180., 180., 112., 78.]);
    }

    #[test]
    fn a_search_takes_each_word_on_its_own() {
        assert!(matches("", &["shop"]));
        assert!(matches("ACME sh", &["shop", "acme/shop"]));
        assert!(!matches("shop api", &["shop", "acme/shop"]));
    }
}
