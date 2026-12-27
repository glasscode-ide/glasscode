//! Usage: every Claude and Codex account on this Mac, how close each is to its limits, and
//! where the tokens go (by day, project and session). The numbers come from the CLIs' own files
//! (`glasscode_core::usage`), read in the background 20 seconds after launch, then again every
//! 15 minutes (every 3 while the page is open), as the status bar and Today show usage too.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, Pixels, Role, ScrollHandle, SharedString, Stateful, Window, div, prelude::*, px, relative};
use glasscode_core::model::AgentKind;
use glasscode_core::usage::{self, AccountInput, AccountReport, Limit, Report, Scanner, SessionUsage, Tokens};

use crate::backdrop;
use crate::heads;
use crate::menus::{USAGE_ACCOUNTS, USAGE_DAYS};
use crate::theme;
use crate::ui;
use crate::usage_fit as fit;
use crate::workspace::Workspace;

const CHART_HEIGHT: f32 = 200.;
/// Between two cards of the page.
const GAP: f32 = 14.;
/// A meter past this says "Near the limit".
const NEAR: f64 = 80.;

/// The categorical palette (fixed order, validated for light and dark surfaces): an account
/// keeps its colour whatever the filter shows.
const LIGHT: [u32; 8] = [0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x008300, 0x4a3aa7, 0xe34948];
const DARK: [u32; 8] = [0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x008300, 0x9085e9, 0xe66767];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentFilter {
    #[default]
    All,
    Claude,
    Codex,
}

pub struct UsageUi {
    pub report: Option<Report>,
    pub loading: bool,
    pub last_scan: Option<Instant>,
    /// When the app started: the first scan is due 20 seconds after (`usage::scan_due`).
    pub started: Instant,
    pub agent: AgentFilter,
    /// Days shown: 7, 14 or 30.
    pub range: u32,
    pub table: bool,
    pub hover: Option<usize>,
    /// The open menu of the head, in a page too narrow for the segments (`menus::USAGE_ACCOUNTS`).
    pub menu: Option<&'static str>,
    scroll: ScrollHandle,
    /// The table in its card, sideways, and a drag of its thumb.
    table_scroll: ScrollHandle,
    table_grab: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    debug_done: bool,
    scanner: Arc<Mutex<Option<Scanner>>>,
    /// v2 (M41): the (account, window) over the usage threshold, so `usage.threshold` is said
    /// once per crossing.
    pub near: std::collections::BTreeSet<(String, u64)>,
}

impl Default for UsageUi {
    fn default() -> Self {
        Self {
            report: None,
            loading: false,
            last_scan: None,
            started: Instant::now(),
            agent: AgentFilter::All,
            range: 14,
            table: false,
            hover: None,
            menu: None,
            scroll: ScrollHandle::new(),
            table_scroll: ScrollHandle::new(),
            table_grab: Default::default(),
            debug_done: false,
            scanner: Arc::new(Mutex::new(None)),
            near: Default::default(),
        }
    }
}

fn now() -> i64 {
    glasscode_core::model::now() as i64
}

/// "46.7B", "3.4M", "120K".
fn fmt(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.1}B", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0}K", n / 1e3)
    } else {
        format!("{n:.0}")
    }
}

/// A round number at or above `n` for the chart's top line (1, 2 or 5 times a power of ten).
fn nice_ceiling(n: u64) -> u64 {
    if n == 0 {
        return 4;
    }
    let mut step = 1u64;
    while step.saturating_mul(10) <= n {
        step *= 10;
    }
    [1, 2, 5, 10].into_iter().map(|m| m * step).find(|v| *v >= n).unwrap_or(n)
}

/// "at 14:20" today, else "Mon 08:00".
fn reset_text(at: i64, now: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let (_, _, _, h, m, wd) = usage::local_parts(at);
    if usage::local_day(at) == usage::local_day(now) {
        format!("at {h:02}:{m:02}")
    } else if at - now < 6 * 86400 {
        format!("{} {h:02}:{m:02}", DAYS[wd as usize % 7])
    } else {
        let (_, mo, d, _, _, _) = usage::local_parts(at);
        format!("{} {d}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(mo as usize + 11) % 12])
    }
}

/// "Oct 20" for "2026-10-20".
fn day_label(day: &str) -> String {
    glasscode_core::linear::short_date(day)
}

fn dark_theme() -> bool {
    theme::bg().l < 0.5
}

fn series_color(slot: usize) -> Hsla {
    theme::c(if dark_theme() { DARK[slot % 8] } else { LIGHT[slot % 8] })
}

fn card() -> Div {
    backdrop::glass_strong(theme::sz(ui::CARD_RADIUS)).flex().flex_col().min_w_0().p(theme::sz(fit::CARD_PAD)).when(theme::is_light(), |d| d.shadow_md())
}

/// The head of a card: what it shows, and in one more line how. A control of the card is its next
/// child.
fn card_head(title: &'static str, about: impl Into<SharedString>) -> Div {
    div().flex().items_start().gap(theme::sz(12.)).child(div().flex().flex_col().flex_1().min_w_0().child(heads::card_head(None, title, None)).child(div().text_size(theme::sz(12.)).line_height(theme::sz(17.)).text_color(theme::card_soft_text()).child(about.into())))
}

/// An account's name in the room there is: a long one ends in "…", and its tip says all of it.
fn name(id: impl Into<gpui::ElementId>, label: &str) -> Stateful<Div> {
    div().id(id).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().tooltip(ui::tip(label.to_string())).child(label.to_string())
}

/// The mark of an account's colour.
fn swatch(slot: usize) -> Div {
    div().flex_none().size(theme::sz(9.)).rounded(theme::sz(3.)).bg(series_color(slot))
}

const AGENTS: [(AgentFilter, &str); 3] = [(AgentFilter::All, "All accounts"), (AgentFilter::Claude, "Claude"), (AgentFilter::Codex, "Codex")];
const RANGES: [(u32, &str); 3] = [(7, "7 days"), (14, "14 days"), (30, "30 days")];

/// One account as the page shows it.
struct Shown<'a> {
    slot: usize,
    label: String,
    plan: Option<String>,
    agent: AgentKind,
    report: Option<&'a AccountReport>,
}

impl Workspace {
    pub fn usage_tick(&mut self, cx: &mut Context<Self>) {
        // Debug builds: GLASSCODE_DEBUG_USAGE=1|table|claude|codex|30|hover:<day> opens the page so.
        if cfg!(debug_assertions) && !self.usage.debug_done {
            self.usage.debug_done = true;
            if let Ok(how) = std::env::var("GLASSCODE_DEBUG_USAGE") {
                self.enter(crate::shell::View::Usage);
                for part in how.split(',') {
                    match part {
                        "table" => self.usage.table = true,
                        "claude" => self.usage.agent = AgentFilter::Claude,
                        "codex" => self.usage.agent = AgentFilter::Codex,
                        "7" | "14" | "30" => self.usage.range = part.parse().unwrap_or(14),
                        _ => self.usage.hover = part.strip_prefix("hover:").and_then(|n| n.parse().ok()).or(self.usage.hover),
                    }
                }
            }
        }
        let open = self.view == crate::shell::View::Usage;
        if self.usage.loading {
            return;
        }
        if usage::scan_due(open, self.usage.started.elapsed(), self.usage.last_scan.map(|t| t.elapsed())) {
            self.usage_refresh(cx);
        }
    }

    pub fn usage_refresh(&mut self, cx: &mut Context<Self>) {
        if self.usage.loading {
            return;
        }
        self.usage.loading = true;
        self.usage.last_scan = Some(Instant::now());
        let inputs: Vec<AccountInput> = self
            .state
            .accounts
            .iter()
            .filter(|a| a.agent != AgentKind::Shell)
            .map(|a| AccountInput {
                id: a.id.clone(),
                agent: a.agent,
                dir: a.effective_dir(),
                sessions: self.state.sessions.iter().filter(|s| s.account_id.as_deref() == Some(a.id.as_str())).map(|s| s.id.clone()).collect(),
            })
            .collect();
        let scanner = self.usage.scanner.clone();
        let task = cx.background_spawn(async move {
            let mut guard = scanner.lock().unwrap_or_else(|e| e.into_inner());
            let scanner = guard.get_or_insert_with(Scanner::load);
            let report = scanner.scan(&inputs, now());
            if report.files_read > 0 {
                scanner.save();
            }
            report
        });
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |this, cx| {
                this.usage.loading = false;
                // v2 (M41): an account's window that crossed the threshold, for the usage-handoff
                // built-in (journal_note writes nothing with the engine at v1).
                let mut events = Vec::new();
                for account in &report.accounts {
                    let label = this.state.account(&account.id).map_or_else(|| account.id.clone(), |a| a.label.clone());
                    events.extend(glasscode_core::journal::usage_events(&mut this.usage.near, &account.id, &label, &account.limits));
                }
                for event in events {
                    this.journal_note(event);
                }
                this.usage.report = Some(report);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Which project a session folder belongs to: a Glasscode session's or project's, else
    /// Glasscode's worktree folder for a project, else the folder's own name.
    fn usage_project(&self, cwd: &str) -> String {
        let path = Path::new(cwd);
        let named = |id: &str| self.state.project(id).map(|p| p.name.clone());
        if let Some(name) = self.state.sessions.iter().filter(|s| path.starts_with(&s.worktree)).max_by_key(|s| s.worktree.as_os_str().len()).and_then(|s| named(&s.project_id)) {
            return name;
        }
        if let Some(p) = self.state.projects.iter().filter(|p| path.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()) {
            return p.name.clone();
        }
        if let Ok(rest) = path.strip_prefix(glasscode_core::paths::worktrees_dir()) {
            if let Some(first) = rest.components().next() {
                let folder = first.as_os_str().to_string_lossy().into_owned();
                // `<project>`, or the folder the project's settings file names (`app-wt`).
                if let Some(p) = self.state.projects.iter().find(|p| self.worktrees_of(p, &folder)) {
                    return p.name.clone();
                }
                return folder;
            }
        }
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| cwd.to_string())
    }

    /// Whether a usage record's folder belongs to a project switched off in Settings › Git and projects.
    /// Its tokens are then left out of the By project and Top sessions breakdowns. Mirrors the
    /// folder→project resolution in `usage_project`.
    fn usage_hidden(&self, cwd: &str) -> bool {
        let path = Path::new(cwd);
        if let Some(s) = self.state.sessions.iter().filter(|s| path.starts_with(&s.worktree)).max_by_key(|s| s.worktree.as_os_str().len()) {
            return self.state.is_hidden(&s.project_id);
        }
        if let Some(p) = self.state.projects.iter().filter(|p| path.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()) {
            return self.state.is_hidden(&p.id);
        }
        if let Ok(rest) = path.strip_prefix(glasscode_core::paths::worktrees_dir()) {
            if let Some(first) = rest.components().next() {
                let folder = first.as_os_str().to_string_lossy().into_owned();
                if let Some(p) = self.state.projects.iter().find(|p| self.worktrees_of(p, &folder)) {
                    return self.state.is_hidden(&p.id);
                }
            }
        }
        false
    }

    fn usage_session_title(&self, s: &SessionUsage) -> String {
        if let Some(session) = self.state.sessions.iter().find(|x| x.agent_session_id.as_deref() == Some(s.id.as_str())) {
            return self.session_title(session);
        }
        if let Some(title) = &s.title {
            return title.clone();
        }
        let folder = Path::new(&s.cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if folder.is_empty() { format!("Session {}", s.id.chars().take(8).collect::<String>()) } else { format!("In {folder}") }
    }

    pub fn render_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = now();
        let days = usage::last_days(self.usage.range, now);
        let range_label = format!("last {} days", self.usage.range);
        let filter = self.usage.agent;
        // Every account keeps the colour of its place among all of them.
        let shown: Vec<Shown> = self
            .state
            .accounts
            .iter()
            .filter(|a| a.agent != AgentKind::Shell)
            .enumerate()
            .filter(|(_, a)| match filter {
                AgentFilter::All => true,
                AgentFilter::Claude => a.agent == AgentKind::Claude,
                AgentFilter::Codex => a.agent == AgentKind::Codex,
            })
            .map(|(slot, a)| {
                let report = self.usage.report.as_ref().and_then(|r| r.accounts.iter().find(|x| x.id == a.id));
                let plan = a.plan.clone().or_else(|| report.and_then(|r| r.plan.clone()).map(|p| capitalize(&p)));
                Shown { slot, label: format!("{} · {}", a.agent.name(), a.label), plan, agent: a.agent, report }
            })
            .collect();

        let header = self.usage_header(cx);
        let body: AnyElement = if self.usage.report.is_none() {
            card()
                .gap(theme::sz(4.))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child(format!("Reading {}'s transcripts…", crate::platform::this_computer())))
                .child(div().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child("The first time takes a few seconds; after that only what is new is read."))
                .into_any_element()
        } else {
            let cards = div().flex().flex_wrap().gap(theme::sz(GAP)).children(shown.iter().map(|s| self.usage_account_card(s, &days, &range_label, now)));
            div()
                .flex()
                .flex_col()
                .gap(theme::sz(GAP))
                .child(cards)
                .child(self.usage_chart(&shown, &days, cx))
                .child(div().flex().flex_wrap().gap(theme::sz(GAP)).child(self.usage_by_project(&shown, &days, &range_label)).child(self.usage_top_sessions(&shown, &days, &range_label)))
                .child(card().text_size(theme::sz(12.)).line_height(theme::sz(18.)).text_color(theme::card_soft_text()).child(format!(
                    "Limits come from each CLI: the rate limits Codex writes into its session logs, and the ones Claude Code gives a session's status line. Tokens are counted from the transcripts on {} (input, output and cache). Glasscode never reads login tokens.",
                    crate::platform::this_computer()
                )))
                .into_any_element()
        };
        let layer = self.backdrop_layer(crate::tickets_view::BACKDROP, window, cx);
        let column = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(theme::sz(fit::MAX_WIDTH))
            .gap(theme::sz(GAP))
            .px(theme::sz(fit::MARGIN))
            .pt(theme::sz(12.))
            .pb(self.foot(24.))
            .child(header)
            .child(body);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(layer)
            .child(ui::scroll_area("usage-page", &self.usage.scroll, div().flex().justify_center().w_full().child(column)))
            .into_any_element()
    }

    /// The head: the page's name and a line about it, then which accounts, how many days, when the
    /// numbers were read, and the button that reads them again. One row at any width
    /// (`usage_fit::head`): the time goes into the button's tip, and the segments fold into menus.
    fn usage_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let (fit, free) = fit::head(self.panels().centre);
        let updated = match (&self.usage.report, self.usage.loading) {
            (_, true) => "Reading…".to_string(),
            (Some(r), false) => format!("Updated {}", crate::session_start::ago_secs(now() - r.scanned_at)),
            (None, false) => String::new(),
        };
        let again = if self.usage.loading {
            updated.clone()
        } else if updated.is_empty() {
            "Read the usage".into()
        } else {
            format!("{updated}. Read it again")
        };
        let agents = self.usage_choice(fit, USAGE_ACCOUNTS, "Accounts", AGENTS, self.usage.agent, |usage, agent| usage.agent = agent, cx);
        let ranges = self.usage_choice(fit, USAGE_DAYS, "Days", RANGES, self.usage.range, |usage, range| usage.range = range, cx);
        let refresh = ui::read_again("usage-refresh", again, self.usage.loading);
        heads::page_bar(
            heads::page_head(None, "Usage", Some(("How close each account is to its limits, and where the tokens go".into(), free)))
                .when(fit.updated && !updated.is_empty(), |d| d.child(div().flex_none().whitespace_nowrap().text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(updated)))
                .child(agents)
                .child(ranges)
                .child(refresh.when(!self.usage.loading, |b| b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.usage_refresh(cx))))),
        )
        .into_any_element()
    }

    /// One choice of the head, as segments, or as a button with a menu where they have no room.
    #[allow(clippy::too_many_arguments)]
    fn usage_choice<T: PartialEq + Copy + 'static>(&self, fit: fit::HeadFit, id: &'static str, name: &'static str, choices: [(T, &'static str); 3], now: T, set: fn(&mut UsageUi, T), cx: &mut Context<Self>) -> AnyElement {
        let pick = move |value: T| {
            move |this: &mut Workspace, _: &ClickEvent, _: &mut Window, cx: &mut Context<Workspace>| {
                set(&mut this.usage, value);
                this.usage.hover = None;
                this.usage.menu = None;
                cx.notify();
            }
        };
        if !fit.menus {
            return ui::segmented().flex_none().children(choices.map(|(value, label)| ui::segment(SharedString::from(format!("{id}-{label}")), value == now, label).whitespace_nowrap().on_click(cx.listener(pick(value))))).into_any_element();
        }
        let open = self.usage.menu == Some(id);
        let shown = choices.iter().find(|(value, _)| *value == now).map_or("", |(_, label)| label);
        let button = ui::value_pill(id, None, shown, open).border_color(theme::button_edge()).role(Role::Button).aria_expanded(open).tooltip(ui::tip(name)).on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
            let opens = this.menu_opens(id, click);
            this.usage.menu = opens.then_some(id);
            cx.notify();
        }));
        let menu = open.then(|| {
            ui::menu(SharedString::from(format!("{id}-menu")), 168.)
                .role(Role::Menu)
                .aria_label(name)
                .on_mouse_down_out(cx.listener(Workspace::press_beside_menu))
                .child(ui::menu_title(name))
                .children(choices.map(|(value, label)| ui::menu_row(SharedString::from(format!("{id}-{label}")), label, None, value == now, true).on_click(cx.listener(pick(value)))))
                .into_any_element()
        });
        ui::below(button, menu, ui::MenuPlace { right: true, up: false }).flex_none().into_any_element()
    }

    fn usage_account_card(&self, s: &Shown, days: &[String], range_label: &str, now: i64) -> AnyElement {
        let color = series_color(s.slot);
        let limits: Vec<Limit> = s.report.map(|r| r.limits.clone()).unwrap_or_default();
        let tokens: u64 = s.report.map(|r| days.iter().filter_map(|d| r.days.get(d)).map(Tokens::total).sum()).unwrap_or(0);
        let sessions = s.report.map(|r| r.sessions.iter().filter(|x| days.iter().any(|d| x.days.get(d).is_some_and(|t| t.total() > 0))).count()).unwrap_or(0);
        let seen = s.report.and_then(|r| r.limits_seen);
        let meters: Vec<AnyElement> = limits
            .iter()
            .map(|l| {
                let pct = l.used_percent.clamp(0., 100.);
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(div().flex().items_baseline().gap_2().text_size(theme::sz(13.)).child(div().text_color(theme::text_soft()).child(l.label())).child(div().ml_auto().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(format!("{pct:.0}%"))))
                    .child(div().h(theme::sz(8.)).rounded(theme::sz(4.)).bg(theme::hover()).child(div().h_full().w(relative((pct / 100.) as f32)).rounded(theme::sz(4.)).bg(color)))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_size(theme::sz(12.))
                            .text_color(theme::card_soft_text())
                            .child(l.resets_at.map(|r| format!("Resets {}", reset_text(r, now))).unwrap_or_default())
                            .when(pct >= NEAR, |d| d.child(div().ml_auto().flex().items_center().gap_1().text_color(theme::text()).child(div().text_color(theme::modified()).child("▲")).child("Near the limit"))),
                    )
                    .into_any_element()
            })
            .collect();
        let no_limits = match s.agent {
            AgentKind::Claude => "Claude gives its 5-hour and weekly limits only to a session's status line. They show here once a Claude session started from Glasscode has run on this account.",
            _ => "No limits read yet: Codex writes them into its session log with each reply.",
        };
        let stat = |value: String, label: String| div().flex().flex_col().child(div().text_size(theme::sz(17.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(value)).child(div().text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(label));
        card()
            .flex_1()
            .min_w(theme::sz(300.))
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(swatch(s.slot))
                    .child(name(("usage-account", s.slot), &s.label).flex_1().text_size(theme::sz(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
                    .when_some(s.plan.clone(), |d, plan| d.child(div().flex_none().px_2().rounded_full().border_1().border_color(theme::border()).text_size(theme::sz(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text_soft()).child(plan))),
            )
            .when(meters.is_empty(), |d| d.child(div().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child(no_limits)))
            .children(meters)
            .when_some(seen.filter(|_| !limits.is_empty()), |d, at| {
                let (_, _, _, h, m, _) = usage::local_parts(at);
                d.child(div().text_size(theme::sz(11.5)).text_color(theme::card_soft_text()).child(if usage::local_day(at) == usage::local_day(now) { format!("As of {h:02}:{m:02}") } else { format!("As of {}", day_label(&usage::local_day(at))) }))
            })
            .child(
                div()
                    .flex()
                    .gap_6()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(stat(fmt(tokens), format!("tokens · {range_label}")))
                    .child(stat(sessions.to_string(), "sessions".into()))
                    .child(stat(crate::platform::this_computer_label().into(), "runs on".into())),
            )
            .into_any_element()
    }

    fn usage_chart(&self, shown: &[Shown], days: &[String], cx: &mut Context<Self>) -> AnyElement {
        let per_day: Vec<Vec<u64>> = days.iter().map(|d| shown.iter().map(|s| s.report.and_then(|r| r.days.get(d)).map(Tokens::total).unwrap_or(0)).collect()).collect();
        let max = per_day.iter().map(|v| v.iter().sum::<u64>()).max().unwrap_or(0);
        let top = nice_ceiling(max);
        let n = days.len();
        let legend = div().flex().flex_wrap().gap_x(theme::sz(14.)).gap_y(theme::sz(4.)).text_size(theme::sz(12.)).text_color(theme::card_soft_text()).children(shown.iter().map(|s| div().flex().items_center().min_w_0().max_w(theme::sz(220.)).gap(theme::sz(6.)).child(swatch(s.slot)).child(name(("usage-legend", s.slot), &s.label))));
        let head = card_head("Tokens per day", "Input, output and cache, from each account's transcripts here")
            .child(ui::quiet_button("usage-table", None, if self.usage.table { "Show chart" } else { "Show as table" }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.usage.table = !this.usage.table;
                cx.notify();
            })));
        if self.usage.table {
            let row = || div().flex().py(theme::sz(6.)).border_b_1().border_color(theme::border()).text_size(theme::sz(12.5)).whitespace_nowrap();
            let day = |text: String| div().flex_none().w(theme::sz(fit::DAY)).text_color(theme::card_soft_text()).child(text);
            let account = || div().flex_1().min_w(theme::sz(fit::ACCOUNT_MIN)).pl(theme::sz(12.)).flex().justify_end();
            let total = |text: String| div().flex_none().w(theme::sz(fit::TOTAL)).text_right().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child(text);
            let header = row()
                .text_color(theme::card_soft_text())
                .font_weight(FontWeight::SEMIBOLD)
                .child(day("Day".into()))
                .children(shown.iter().map(|s| account().child(name(("usage-column", s.slot), &s.label))))
                .child(total("Total".into()).text_color(theme::card_soft_text()));
            let rows = days.iter().zip(per_day.iter()).rev().map(|(d, values)| row().child(day(day_label(d))).children(values.iter().map(|v| account().text_color(theme::text_soft()).child(fmt(*v)))).child(total(fmt(values.iter().sum()))));
            // As wide as the card, and never narrower than its columns: then it scrolls in the card.
            let table = div().flex().flex_col().flex_none().w_full().min_w(theme::sz(fit::table(shown.len()))).pb(theme::sz(8.)).child(header).children(rows);
            return card()
                .gap(theme::sz(10.))
                .child(head)
                .child(
                    div()
                        .relative()
                        .child(div().id("usage-table-scroll").flex().overflow_x_scroll().restrict_scroll_to_axis().track_scroll(&self.usage.table_scroll).child(table))
                        .child(ui::across_bar(self.usage.table_scroll.clone(), self.usage.table_grab.clone())),
                )
                .into_any_element();
        }
        let ticks: Vec<u64> = (0..=4).map(|i| top / 4 * i).collect();
        let axis = div()
            .relative()
            .flex_none()
            .w(theme::sz(fit::AXIS))
            .h(theme::sz(CHART_HEIGHT))
            .children(ticks.iter().map(|t| div().absolute().right_0().bottom(theme::sz(*t as f32 / top as f32 * CHART_HEIGHT - 7.)).text_size(theme::sz(11.5)).text_color(theme::card_soft_text()).child(fmt(*t))));
        let grid = ticks.iter().map(|t| div().absolute().left_0().right_0().bottom(theme::sz(*t as f32 / top as f32 * CHART_HEIGHT)).h(px(1.)).bg(theme::border()));
        let hover = self.usage.hover;
        let bars = div().absolute().top_0().left_0().right_0().bottom_0().flex().items_end().children(per_day.iter().enumerate().map(|(i, values)| {
            let mut segments: Vec<AnyElement> = Vec::new();
            let last = values.iter().rposition(|v| *v > 0);
            for (k, value) in values.iter().enumerate().rev() {
                if *value == 0 {
                    continue;
                }
                let h = (*value as f32 / top as f32 * CHART_HEIGHT).max(2.);
                segments.push(div().flex_none().w_full().h(theme::sz(h)).bg(series_color(shown[k].slot)).when(Some(k) == last, |d| d.rounded_t(theme::sz(3.))).into_any_element());
            }
            div()
                .id(("usage-day", i))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .gap(theme::sz(2.))
                .px(theme::sz(if n > 20 { 1.5 } else { 4. }))
                .rounded_md()
                .when(hover == Some(i), |d| d.bg(theme::hover()))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.usage.hover = Some(i);
                    } else if this.usage.hover == Some(i) {
                        this.usage.hover = None;
                    }
                    cx.notify();
                }))
                .children(segments)
        }));
        let tip = hover.filter(|i| *i < n).map(|i| {
            let values = &per_day[i];
            let side = if i < n / 2 { div().absolute().top(theme::sz(4.)).left(relative((i as f32 + 1.) / n as f32)) } else { div().absolute().top(theme::sz(4.)).right(relative((n - i) as f32 / n as f32)) };
            side.w(theme::sz(230.))
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme::border_strong())
                .bg(theme::raised())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(day_label(&days[i])))
                .children(shown.iter().zip(values.iter()).map(|(s, v)| {
                    div().flex().items_center().gap_2().text_size(theme::sz(12.5)).text_color(theme::text_soft()).child(swatch(s.slot)).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.label.clone())).child(div().flex_none().text_color(theme::text_strong()).child(fmt(*v)))
                }))
                .child(div().mt_1().pt_1().border_t_1().border_color(theme::border()).flex().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).child(div().flex_1().child("Total")).child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(fmt(values.iter().sum()))))
        });
        let every = fit::label_every(self.panels().centre, n);
        let labels = div().flex().mt_1p5().children(days.iter().enumerate().map(|(i, d)| {
            // A day is narrower than its name, which goes out over the days beside it.
            let label = ((n - 1 - i) % every == 0).then(|| div().flex_none().child(day_label(d)));
            div().flex_1().min_w_0().h(theme::sz(18.)).flex().justify_center().text_size(theme::sz(11.5)).text_color(theme::card_soft_text()).whitespace_nowrap().children(label)
        }));
        card()
            .gap(theme::sz(12.))
            .child(head)
            .child(legend)
            .child(
                div()
                    .flex()
                    .gap_2p5()
                    .child(axis)
                    .child(div().flex_1().min_w_0().flex().flex_col().child(div().relative().h(theme::sz(CHART_HEIGHT)).children(grid).child(bars).children(tip)).child(labels)),
            )
            .into_any_element()
    }

    fn usage_by_project(&self, shown: &[Shown], days: &[String], range_label: &str) -> AnyElement {
        let mut totals: Vec<(String, u64)> = Vec::new();
        for s in shown {
            for session in s.report.map(|r| r.sessions.as_slice()).unwrap_or_default() {
                let t: u64 = days.iter().filter_map(|d| session.days.get(d)).map(Tokens::total).sum();
                if t == 0 || self.usage_hidden(&session.cwd) {
                    continue;
                }
                let name = self.usage_project(&session.cwd);
                match totals.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, v)) => *v += t,
                    None => totals.push((name, t)),
                }
            }
        }
        totals.sort_by(|a, b| b.1.cmp(&a.1));
        if totals.len() > 6 {
            let rest: u64 = totals[5..].iter().map(|(_, v)| v).sum();
            totals.truncate(5);
            totals.push(("Other".into(), rest));
        }
        let all: u64 = totals.iter().map(|(_, v)| v).sum();
        let max = totals.first().map(|(_, v)| *v).unwrap_or(1).max(1);
        let one = series_color(0);
        card()
            .flex_1()
            .min_w(theme::sz(300.))
            .child(card_head("By project", format!("Share of the tokens · {range_label}")))
            .when(totals.is_empty(), |d| d.child(div().pt_2().text_size(theme::sz(13.)).text_color(theme::card_soft_text()).child("No tokens in this range.")))
            .children(totals.into_iter().map(|(name, v)| {
                div()
                    .pt_3()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .text_size(theme::sz(13.))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text()).child(name))
                            .child(div().text_color(theme::text_strong()).child(fmt(v)))
                            .child(div().w(theme::sz(48.)).text_right().text_color(theme::card_soft_text()).child(format!("{:.0}%", v as f64 / all.max(1) as f64 * 100.))),
                    )
                    .child(div().h(theme::sz(10.)).rounded_r(theme::sz(4.)).bg(theme::hover()).child(div().h_full().w(relative(v as f32 / max as f32)).rounded_r(theme::sz(4.)).bg(one)))
            }))
            .into_any_element()
    }

    fn usage_top_sessions(&self, shown: &[Shown], days: &[String], range_label: &str) -> AnyElement {
        let mut rows: Vec<(String, String, usize, u64)> = Vec::new();
        for s in shown {
            for session in s.report.map(|r| r.sessions.as_slice()).unwrap_or_default() {
                let t: u64 = days.iter().filter_map(|d| session.days.get(d)).map(Tokens::total).sum();
                if t > 0 && !self.usage_hidden(&session.cwd) {
                    rows.push((self.usage_session_title(session), s.label.clone(), s.slot, t));
                }
            }
        }
        rows.sort_by(|a, b| b.3.cmp(&a.3));
        rows.truncate(6);
        card()
            .flex_1()
            .min_w(theme::sz(300.))
            .child(card_head("Sessions that used the most", capitalize(range_label)))
            .when(rows.is_empty(), |d| d.child(div().pt_2().text_size(theme::sz(13.)).text_color(theme::card_soft_text()).child("No sessions in this range.")))
            .child(div().pt_1().flex().flex_col().children(rows.into_iter().enumerate().map(|(i, (title, account, slot, t))| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .when(i > 0, |d| d.border_t_1().border_color(theme::border()))
                    .text_size(theme::sz(13.))
                    .child(swatch(slot))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text()).child(title))
                    // The session's title keeps the room: a long name of an account gives way.
                    .child(name(("usage-top", i), &account).flex_none().max_w(relative(0.36)).text_size(theme::sz(12.)).text_color(theme::card_soft_text()))
                    .child(div().flex_none().w(theme::sz(64.)).text_right().text_color(theme::text_strong()).child(fmt(t)))
            })))
            .into_any_element()
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(fmt(46_727_574_883), "46.7B");
        assert_eq!(fmt(3_400_000), "3.4M");
        assert_eq!(fmt(120_400), "120K");
        assert_eq!(fmt(512), "512");
        assert_eq!(nice_ceiling(0), 4);
        assert_eq!(nice_ceiling(3_200_000_000), 5_000_000_000);
        assert_eq!(nice_ceiling(1_000), 1_000);
        assert_eq!(nice_ceiling(1_001), 2_000);
    }
}
