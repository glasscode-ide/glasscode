//! Telling the person a session is done or needs them, the way Zed does: a small window at
//! the top right of the screen (the bottom right on Windows, of the screen Glasscode's window is on;
//! it takes no focus and stays above other apps), with Open and Dismiss, and a short sound. Only
//! when they are not looking at that session already. It goes by itself after a while, or when the
//! session is opened.
//!
//! The card is one calm surface (the owner, 2026-11-21): the agent's mark, what happened with
//! its state as a small dot, the session's title on up to two lines, and the actions as a row of
//! quiet words under it, with Dismiss as a cross in the corner. A request keeps Approve or Review
//! and Deny, and has no cross: it is answered, not put away.
//!
//! Debug builds: `GLASSCODE_DEBUG_NOTIFY=done|needs|approval|review|manager|ticket|film|long|all`
//! shows made-up ones at launch, past the delivery rules and with no sound, to look at the card;
//! `toast` keeps a very long message at the foot of the window.
//!
//! In a Manager v2 home every notice goes through `glasscode_core::delivery` first (M42): by
//! matter, the same words are never said twice, new evidence on a matter just told updates its
//! notification quietly, a burst or an hour's cap turns into Inbox lines, quiet hours hold all
//! but urgent ones for one digest, and opening or dismissing one acknowledges it. What is not a
//! popup is a line in the journal (Today's Activity).

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, AvailableSpace, Bounds, ClickEvent, Context, DisplayId, Div, Element, ElementId, Entity, FontWeight,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Position, Render, SharedString, Size, Style, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use glasscode_core::model::AgentKind;
use glasscode_core::sys::Sound;

use crate::theme;
use crate::ui;
use crate::workspace::Workspace;

/// The card, at 100 %.
const CARD_WIDTH: f32 = 368.;
const CARD_HEIGHT: f32 = 116.;
/// From the window's edge to the card. On the Mac the card draws its own edge and shadow, and
/// the window is larger by the shadow's room. Windows 11 draws an edge, round corners and a
/// shadow around each window itself, so there the card fills its window: a card inside that
/// frame would be a box in a box.
const INSET: f32 = if cfg!(windows) { 0. } else { 8. };
/// The window, at 100 %.
const WIDTH: f32 = CARD_WIDTH + 2. * INSET;
const HEIGHT: f32 = CARD_HEIGHT + 2. * INSET;
/// From the screen's edge (or the work area's) to the window: the card is 20 from the edge.
const MARGIN: f32 = 20. - INSET;
/// Between two windows: 12 between two cards at 100 % on Windows, 16 on the Mac (two windows
/// do not overlap).
const GAP: f32 = if cfg!(windows) { 12. } else { 0. };
const SHOWN_FOR: Duration = Duration::from_secs(45);
const MAX_SHOWN: usize = 4;
/// More characters than a card or a message shows, and few enough that a very long text costs
/// nothing to lay out.
const WORDS_MAX: usize = 300;
/// The message at the foot of the window, at 100 %: how wide it may be, how narrow it may get
/// beside a panel before it goes over it, and its room to the window's edge.
const TOAST_WIDTH: f32 = 420.;
const TOAST_LEAST: f32 = 240.;
const TOAST_EDGE: f32 = 16.;
/// The lines it shows at most: enough for what went wrong and why.
const TOAST_LINES: usize = 4;
/// Over a dialog: the most room from the window's edge to the message, at 100 %, and the least there
/// and between it and the dialog's box, at any scale.
const TOAST_OFF: f32 = 12.;
const TOAST_NEAR: f32 = 4.;
/// The height of a message on one line, where a dialog has the height of the window, and the most it is
/// wide, at 100 %.
const TOAST_LINE: f32 = 26.;
const TOAST_LINE_WIDTH: f32 = 640.;

thread_local! {
    /// v2: the matters told, on the main thread (M42), as the last run left them
    /// (`manager/delivery.json`: a restart forgets no snooze and nothing the quiet hours hold).
    static DELIVERY: std::cell::RefCell<glasscode_core::delivery::Delivery> = std::cell::RefCell::new(load_delivery());
    /// It changed since it was last written.
    static DELIVERY_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn load_delivery() -> glasscode_core::delivery::Delivery {
    use glasscode_core::store::Store as _;
    // Only a v2 home keeps one; elsewhere the file is not there and this is empty.
    glasscode_core::delivery::DeliveryFile::load().map(|file| file.delivery).unwrap_or_default()
}

/// A change to what was told: kept at the next tick.
fn delivery_mut<R>(change: impl FnOnce(&mut glasscode_core::delivery::Delivery) -> R) -> R {
    DELIVERY_DIRTY.with(|dirty| dirty.set(true));
    DELIVERY.with(|d| change(&mut d.borrow_mut()))
}

/// Write what was told, when it changed (off the main thread).
fn keep_delivery() {
    if !DELIVERY_DIRTY.with(|dirty| dirty.replace(false)) {
        return;
    }
    let kept = DELIVERY.with(|d| d.borrow().kept(glasscode_core::clock::now_ms()));
    std::thread::spawn(move || {
        use glasscode_core::store::Store as _;
        if let Err(err) = (glasscode_core::delivery::DeliveryFile { delivery: kept }).save() {
            log::warn!("notifications: what was told could not be kept ({err})");
        }
    });
}

/// The matter of a notification: its popup's id and what kind of notice it is, so a session's
/// "needs you" and its "finished" are two matters, and each manager notice its own.
fn matter_of(id: &str, kind: &str) -> String {
    format!("{id}#{kind}")
}

/// v2: the person opened or dismissed a popup: every matter it stood for is acknowledged.
pub(crate) fn acknowledge(id: &str) {
    let prefix = format!("{id}#");
    delivery_mut(|d| d.seen_all(&prefix));
}

/// v2: the person snoozed a popup for an hour: what it stands for comes as Inbox lines until then.
pub(crate) fn snooze(id: &str) {
    let prefix = format!("{id}#");
    let until = glasscode_core::clock::now_ms() + 3_600_000;
    delivery_mut(|d| d.snooze_all(&prefix, until));
}

/// v2: a session went on working: what it said before is over (its next stop is new).
pub(crate) fn session_moved_on(id: &str) {
    let prefix = format!("{id}#");
    delivery_mut(|d| d.close_all(&prefix));
}

/// v2: what is still waiting on the person, oldest first, with its age: for the brief.
pub(crate) fn still_waiting(now_ms: u64) -> Vec<(String, u64)> {
    DELIVERY.with(|d| d.borrow().waiting(now_ms).into_iter().map(|(m, age)| (m.title.clone(), age)).collect())
}

/// What a notification is about, and so where its Open leads.
#[derive(Clone)]
enum About {
    /// The session its id names.
    Session,
    /// A ticket or a review request: on the Board.
    Ticket(crate::tickets_ui::Key),
    /// From the manager about no session: its page. Its initials, for the icon.
    Manager(SharedString),
    /// A film that is ready, by its id: Play plays it. `on_screen`: the window shows it already.
    Film { id: String, on_screen: bool },
    /// A storyboard that waits for the person, by its film session: Open shows it in the tab.
    Storyboard { session: String, on_screen: bool },
}

pub struct Popup {
    session_id: String,
    about: About,
    agent: AgentKind,
    title: SharedString,
    body: SharedString,
    needs_you: bool,
    /// An agent's request waiting for the person: Approve and Deny instead of Open.
    approval: Option<u64>,
    /// The request leaves the Mac or removes something: Review (on its card, with the full
    /// payload) instead of Allow (M21.2).
    review: bool,
    workspace: WeakEntity<Workspace>,
    main: Option<AnyWindowHandle>,
    /// When it goes by itself.
    until: Instant,
    /// v2 (M42): Snooze beside Dismiss.
    snooze: bool,
    /// Not shown yet: it fades in. One that only moves up a place (Windows opens it again in a
    /// new window) is there at once.
    fresh: bool,
    /// The picture of the film it is about, once it is read.
    picture: Option<std::sync::Arc<gpui::RenderImage>>,
}

impl Popup {
    /// Read the picture of the film it is about, in the background.
    fn look(&mut self, cx: &mut Context<Self>) {
        let About::Film { id, .. } = &self.about else { return };
        let id = id.clone();
        // Twice as large as it shows, so that it is sharp on a dense screen and its lines stay whole.
        let read = cx.background_spawn(async move { crate::films_view::read_picture(&id, 240) });
        cx.spawn(async move |this, cx| {
            let picture = read.await.map(|(_, picture)| picture);
            let _ = this.update(cx, |popup, cx| {
                popup.picture = picture;
                cx.notify();
            });
        })
        .detach();
    }

    fn open_session(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (workspace, id, about) = (self.workspace.clone(), self.session_id.clone(), self.about.clone());
        acknowledge(&id);
        // A film plays in the system's player: Glasscode's window does not come in front of it.
        let comes = !matches!(about, About::Film { .. });
        if comes {
            cx.activate(true);
        }
        if let Some(main) = self.main {
            let _ = main.update(cx, |_, main_window, cx| {
                if comes {
                    main_window.activate_window();
                }
                let _ = workspace.update(cx, |ws, cx| match about {
                    About::Manager(_) => ws.show_manager(main_window, cx),
                    About::Ticket(key) => ws.open_ticket(key, cx),
                    About::Film { id, .. } => ws.film_play(&id, main_window, cx),
                    About::Storyboard { session, .. } => ws.film_tab_of(&session, main_window, cx),
                    About::Session => ws.open_session(&id, main_window, cx),
                });
            });
        }
        window.remove_window();
    }

    /// Review a request on its card in Today, where its full payload is.
    fn review(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        cx.activate(true);
        if let Some(main) = self.main {
            let _ = main.update(cx, |_, main_window, cx| {
                main_window.activate_window();
                let _ = workspace.update(cx, |ws, cx| ws.open_today(main_window, cx));
            });
        }
        window.remove_window();
    }

    fn decide(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (workspace, id) = (self.workspace.clone(), self.approval);
        if let (Some(main), Some(id)) = (self.main, id) {
            let _ = main.update(cx, |_, main_window, cx| {
                let _ = workspace.update(cx, |ws, cx| ws.control_decide(id, allow, false, main_window, cx));
            });
        }
        window.remove_window();
    }
}

/// The action the notification is for ("Open", "Approve", "Review"): the strongest word of the
/// row, on a faint tint, not a filled block.
fn main_action(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    action_base(id, label).bg(theme::selected()).text_color(theme::text_strong()).font_weight(FontWeight::SEMIBOLD).hover(|s| s.bg(theme::border_strong()))
}

/// Another action of the row ("Snooze for 1 hour", "Deny"): a quiet word.
fn action(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    action_base(id, label).text_color(theme::text_soft()).font_weight(FontWeight::MEDIUM).hover(|s| s.bg(theme::hover()).text_color(theme::text_strong()))
}

fn action_base(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex().flex_none().items_center().h(theme::sz(26.)).px(theme::sz(10.)).rounded(theme::sz(7.)).text_size(theme::sz(12.5)).whitespace_nowrap().cursor_pointer().child(label)
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A window of its own: its rem follows the scale as the main window's does, so the short
        // forms grow with the `sz` sizes and the window (`popup_bounds`).
        window.set_rem_size(theme::rem_size());
        let state = if self.needs_you { crate::sidebar::attention() } else { theme::added() };
        let square = |glyph| div().size(theme::sz(28.)).flex_none().rounded(theme::sz(8.)).flex().items_center().justify_center().bg(theme::selected()).child(crate::icons::icon(glyph, theme::sz(15.), theme::sz(15.), theme::text_soft()));
        let mark = match &self.about {
            About::Manager(initials) => div().size(theme::sz(28.)).flex_none().rounded_full().flex().items_center().justify_center().bg(crate::scenes_ui::gold_bg()).text_color(crate::scenes_ui::gold()).text_size(theme::sz(11.)).font_weight(FontWeight::SEMIBOLD).child(initials.clone()),
            About::Ticket(_) => square(crate::icons::TICKETS),
            About::Film { .. } => div().flex_none().w(theme::sz(112.)).child(match &self.picture {
                Some(picture) => ui::picture_box(Some(picture.clone()), gpui::ObjectFit::Cover, 6.),
                None => ui::picture_blank(6.),
            }),
            About::Storyboard { .. } => square(crate::icons::FILM),
            About::Session => crate::sidebar::agent_icon(self.agent, 28., true),
        };
        // A film plays right away: the other notifications lead somewhere.
        let main = if matches!(self.about, About::Film { .. }) { "Play" } else { "Open" };
        let actions = div()
            .flex()
            .items_center()
            .gap(theme::sz(4.))
            // The first action's words stand in line with the text over it.
            .ml(theme::sz(-10.))
            .when(self.approval.is_none(), |d| {
                let d = d.child(main_action("popup-open", main).ml(theme::sz(10.)).on_click(cx.listener(Self::open_session)));
                if !self.snooze {
                    return d;
                }
                // v2: what it stands for waits an hour as Inbox lines (M42).
                d.child(action("popup-snooze", "Snooze for 1 hour").on_click(cx.listener(|this, _: &ClickEvent, window, _| {
                    snooze(&this.session_id);
                    window.remove_window();
                })))
            })
            .when(self.approval.is_some() && !self.review, |d| {
                d.child(main_action("popup-allow", "Approve").ml(theme::sz(10.)).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.decide(true, window, cx))))
                    .child(action("popup-deny", "Deny").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.decide(false, window, cx))))
            })
            .when(self.approval.is_some() && self.review, |d| {
                d.child(main_action("popup-review", "Review").ml(theme::sz(10.)).on_click(cx.listener(Self::review)))
                    .child(action("popup-deny", "Deny").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.decide(false, window, cx))))
            });
        let asks = self.approval.is_some();
        let card = div()
            .size_full()
            .flex()
            .items_start()
            .gap(theme::sz(12.))
            .pl(theme::sz(14.))
            .pr(theme::sz(10.))
            .py(theme::sz(12.))
            .bg(theme::dialog())
            // The system frames the window on Windows (see `INSET`).
            .when(!cfg!(windows), |d| d.rounded(theme::sz(14.)).border_1().border_color(theme::border_strong()).shadow_md())
            .child(div().pt(theme::sz(1.)).child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sz(7.))
                            .h(theme::sz(20.))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::sz(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).child(self.title.clone()))
                            .child(ui::dot(state)),
                    )
                    .child(div().mt(theme::sz(2.)).text_size(theme::sz(12.5)).line_height(theme::sz(17.)).text_color(theme::muted()).overflow_hidden().text_ellipsis().line_clamp(2).child(self.body.clone()))
                    .child(div().flex_1())
                    .child(actions),
            )
            // Each has it. A request that is closed is not answered: it still waits in Inbox.
            .child(
                div()
                    .id("popup-dismiss")
                    .role(gpui::Role::Button)
                    .aria_label(if asks { "Close. The request waits in Inbox." } else { "Close" })
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(theme::sz(22.))
                    .mt(theme::sz(-2.))
                    .rounded(theme::sz(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .active(|s| s.bg(theme::selected()))
                    .child(crate::icons::icon(crate::icons::CLOSE, theme::sz(11.), theme::sz(11.), theme::muted()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, _| {
                        if !asks {
                            acknowledge(&this.session_id);
                        }
                        window.remove_window();
                    })),
            );
        // It comes in once, when it first shows (`motion`: short and once).
        let card = if self.fresh { crate::motion::fade_in("popup", card).into_any_element() } else { card.into_any_element() };
        div().size_full().p(theme::sz(INSET)).font_family(theme::UI_FONT).child(card)
    }
}

impl Workspace {
    /// Show a notification for a session (and play the sound, unless switched off).
    pub fn notify_session(&mut self, session_id: &str, agent: AgentKind, title: String, body: String, needs_you: bool, cx: &mut Context<Self>) {
        self.notify(session_id, About::Session, agent, title, body, needs_you, None, false, cx);
    }

    /// The manager has something for the person that is about no session: Open goes to its page.
    pub fn notify_manager(&mut self, title: String, body: String, cx: &mut Context<Self>) {
        let (initials, agent) = (self.state.manager.initials(), self.state.manager.brain);
        self.notify("manager", About::Manager(initials.into()), agent, title, body, true, None, false, cx);
    }

    /// An urgent message from a teammate the person allows to alarm them (v1's inbox rule): in a
    /// v2 home it passes quiet hours and the caps (M42).
    pub fn notify_manager_urgent(&mut self, title: String, body: String, cx: &mut Context<Self>) {
        let (initials, agent) = (self.state.manager.initials(), self.state.manager.brain);
        self.notify("manager", About::Manager(initials.into()), agent, title, body, true, None, true, cx);
    }

    /// An agent asks to do something: Approve and Deny right in the notification; for what leaves the
    /// Mac or removes something (`review`), Review, which opens its card.
    pub fn notify_approval(&mut self, id: u64, agent: AgentKind, title: String, body: String, review: bool, cx: &mut Context<Self>) {
        self.notify(&format!("approval:{id}"), About::Session, agent, title, body, true, Some((id, review)), false, cx);
    }

    /// A ticket assigned to the person, or a pull request that asks for their review.
    pub fn notify_ticket(&mut self, key: crate::tickets_ui::Key, title: String, body: String, cx: &mut Context<Self>) {
        let id = match &key {
            crate::tickets_ui::Key::Ticket(id) => format!("ticket:{id}"),
            crate::tickets_ui::Key::Pr(repo, n) => format!("pr:{repo}#{n}"),
        };
        self.notify(&id, About::Ticket(key), AgentKind::Claude, title, body, true, None, false, cx);
    }

    /// A film is ready: Play plays it. Whether it was told in a notification: when not (the person
    /// looks at it, the quiet hours), the window says it in its own way.
    pub(crate) fn notify_film(&mut self, id: &str, title: &str, on_screen: bool, cx: &mut Context<Self>) -> bool {
        self.notify(&format!("film:{id}"), About::Film { id: id.into(), on_screen }, AgentKind::Claude, "Film ready".into(), title.into(), false, None, false, cx)
    }

    /// A storyboard waits for the person: Open shows it. `number` is the render that waits: the next
    /// storyboard of the same session is told of again.
    pub(crate) fn notify_storyboard(&mut self, session: &str, number: u64, title: &str, on_screen: bool, cx: &mut Context<Self>) -> bool {
        let about = About::Storyboard { session: session.into(), on_screen };
        self.notify(&format!("storyboard:{session}:{number}"), about, AgentKind::Claude, "Storyboard ready".into(), format!("{title}. Look at it before it is recorded."), false, None, false, cx)
    }

    /// Whether it is on the screen, or soon will be.
    #[allow(clippy::too_many_arguments)]
    fn notify(&mut self, session_id: &str, about: About, agent: AgentKind, title: String, body: String, needs_you: bool, approval: Option<(u64, bool)>, urgent: bool, cx: &mut Context<Self>) -> bool {
        // A test copy (debug, in the background) never puts windows on the person's screen.
        if cfg!(debug_assertions) && std::env::var_os("GLASSCODE_DEBUG_BACKGROUND").is_some() {
            log::warn!("notification (not shown in a test copy): {title} · {body}");
            return false;
        }
        // v2 (M42): the matter decides whether it is a popup at all, and with a sound.
        let sound;
        {
            use glasscode_core::delivery::{Decision, Notice, Presence, Rules, Severity};
            let severity = if urgent {
                Severity::Urgent
            } else if approval.is_some() || needs_you {
                Severity::Warn
            } else {
                Severity::Notice
            };
            let on_screen = match &about {
                About::Film { on_screen, .. } | About::Storyboard { on_screen, .. } => *on_screen,
                _ => self.center == crate::center::Center::Session && self.state.active_session.as_deref() == Some(session_id),
            };
            let watching = self.window_active && on_screen;
            self.popups.retain(|(_, handle)| handle.update(cx, |_, _, _| ()).is_ok());
            let shown = self.popups.iter().any(|(id, _)| id == session_id);
            let presence = Presence { window_active: self.window_active, watching, shown };
            let rules = Rules { quiet: self.state.notify.quiet, silent: self.state.notify.sound_off };
            let now = glasscode_core::clock::now_ms();
            let minute = glasscode_core::clock::local_minutes(now).map_or(12 * 60, glasscode_core::clock::minute_of_day);
            let kind = if approval.is_some() {
                "approval".to_string()
            } else if matches!(about, About::Manager(_)) {
                // Each manager notice by its subject (its title).
                format!("manager:{title}")
            } else if needs_you {
                "needs".to_string()
            } else {
                "done".to_string()
            };
            let notice = Notice { matter: matter_of(session_id, &kind), severity, title: title.clone(), body: body.clone() };
            match delivery_mut(|d| d.offer(notice, presence, &rules, now, minute)) {
                Decision::Popup { sound: with } => sound = with,
                Decision::Update { .. } => sound = false,
                other => {
                    let outcome = match other {
                        Decision::Held => "held for the end of the quiet hours",
                        Decision::Nothing => "said before",
                        _ => "an Inbox line",
                    };
                    let session = self.state.session(session_id).map(|s| s.id.clone());
                    glasscode_core::journal::append(glasscode_core::journal::decision("notify", outcome, &format!("{title}: {body}"), serde_json::json!({ "matter": session_id, "decision": format!("{other:?}") }), None).session(session.as_deref()));
                    return false;
                }
            }
        }
        let popup = Popup {
            session_id: session_id.to_string(),
            about,
            agent,
            title: one_line(&title).into(),
            body: one_line(&body).into(),
            needs_you,
            approval: approval.map(|(id, _)| id),
            review: approval.is_some_and(|(_, review)| review),
            workspace: cx.weak_entity(),
            main: self.main_window,
            until: Instant::now() + SHOWN_FOR,
            snooze: true,
            fresh: true,
            picture: None,
        };
        self.show_popup(popup, cx);
        if sound {
            glasscode_core::sys::play_sound(if needs_you { Sound::NeedsYou } else { Sound::Done });
        }
        true
    }

    /// Show a notification. One goes on the screen at a time: a second one in the same moment
    /// (several review requests found in one pass) waits for the next tick. Opening and moving
    /// several popup windows in one pass left windows behind on Windows, some of them empty.
    fn show_popup(&mut self, popup: Popup, cx: &mut Context<Self>) {
        let just_shown = self.popup_shown.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(400));
        if just_shown || !self.popup_queue.is_empty() {
            // The newest word for a session is the one that waits.
            self.popup_queue.retain(|waiting| waiting.session_id != popup.session_id);
            self.popup_queue.push_back(popup);
            return;
        }
        self.place_popup(popup, cx);
    }

    /// The next notification that waits, if the last one has had its moment.
    fn show_waiting_popup(&mut self, cx: &mut Context<Self>) {
        if self.popup_shown.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(400)) {
            return;
        }
        if let Some(popup) = self.popup_queue.pop_front() {
            self.place_popup(popup, cx);
        }
    }

    /// Put a notification on the screen, in the first place; the ones shown move on a place.
    fn place_popup(&mut self, popup: Popup, cx: &mut Context<Self>) {
        self.popup_shown = Some(std::time::Instant::now());
        let session_id = popup.session_id.clone();
        let session_id = session_id.as_str();
        // On Windows it goes on the screen Glasscode's window is on. On the Mac it stays on the
        // main screen: a place on another one was not tried there.
        let here = self.main_display.filter(|_| cfg!(windows)).and_then(|id| cx.find_display(id));
        let Some(display) = here.or_else(|| cx.primary_display()) else { return };
        // Windows leaves out the taskbar (the work area); the Mac counts from the top of the screen.
        let area = if cfg!(windows) { display.visible_bounds() } else { display.bounds() };
        // Forget the ones already gone; keep at most a few on screen.
        self.popups.retain(|(_, handle)| handle.update(cx, |_, _, _| ()).is_ok());
        while self.popups.len() >= places(area, theme::scale()) {
            let (_, oldest) = self.popups.remove(0);
            let _ = oldest.update(cx, |_, window, _| window.remove_window());
        }
        // A newer notice for the same session replaces the older one.
        let same: Vec<AnyWindowHandle> = self.popups.iter().filter(|(id, _)| id == session_id).map(|(_, h)| *h).collect();
        for handle in same {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.popups.retain(|(id, _)| id != session_id);

        let view = cx.new(|_| popup);
        view.update(cx, |popup, cx| popup.look(cx));
        let place = if cfg!(windows) {
            // The newest goes in the corner and the others move up a place, as Windows' own
            // notifications do. A window cannot move, so each one opens again a place higher,
            // with the time it has left.
            let shown = std::mem::take(&mut self.popups);
            let count = shown.len();
            for (i, (id, handle)) in shown.into_iter().enumerate() {
                let Some(older) = handle.downcast::<Popup>().and_then(|popup| popup.entity(cx).ok()) else {
                    self.popups.push((id, handle));
                    continue;
                };
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                older.update(cx, |older, _| older.fresh = false);
                if let Some(handle) = open_popup(older, popup_bounds(area, count - i, theme::scale()), display.id(), cx) {
                    self.popups.push((id, handle));
                }
            }
            0
        } else {
            self.popups.len()
        };
        if let Some(handle) = open_popup(view, popup_bounds(area, place, theme::scale()), display.id(), cx) {
            self.popups.push((session_id.to_string(), handle));
        }
    }

    /// Debug builds: `GLASSCODE_DEBUG_NOTIFY` (see the top of this file), from a few seconds
    /// after launch, one at each tick as sessions tell things one at a time. Made-up words;
    /// nothing is told to the delivery rules and no sound plays.
    #[cfg(debug_assertions)]
    fn debug_sample_popups(&mut self, cx: &mut Context<Self>) {
        static WANTED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let Some(wanted) = WANTED.get_or_init(|| std::env::var("GLASSCODE_DEBUG_NOTIFY").ok()) else { return };
        let long = "Add a local prod replica on kind, with the seed data and a script that tears it down again";
        // Far more than any card holds, with a piece that has no place to break.
        let huge = format!("{long}. C:\\Users\\sam\\code\\{}. {}", "acme".repeat(200), format!("{long}. ").repeat(40));
        if wanted.split(',').any(|w| w == "toast") {
            self.show_toast(huge.clone(), cx);
        }
        let samples: [(&str, AgentKind, &str, &str, bool, Option<(u64, bool)>, About); 8] = [
            ("done", AgentKind::Claude, "Claude finished", long, false, None, About::Session),
            ("needs", AgentKind::Codex, "Codex needs you", "Rename the export of acme/app", true, None, About::Session),
            ("approval", AgentKind::Claude, "Claude asks to run a command", "C:\\Users\\sam\\code\\acme\\app\\target\\debug\\deps\\app_integration_tests-0123456789abcdef0123456789abcdef.exe --all-features", true, Some((1, false)), About::Session),
            ("review", AgentKind::Claude, "Claude asks to push", "git push origin sam/replica: it leaves this computer, so look at it first. The branch has 14 commits that touch the seed data, the teardown script and the workflow that builds the replica on each pull request, and two of them rewrite history", true, Some((2, true)), About::Session),
            ("manager", AgentKind::Claude, "Two sessions wait for you", "Sam Example asked about the replica; the lint fix is ready to merge", true, None, About::Manager("SE".into())),
            ("ticket", AgentKind::Claude, "#42 asks for your review", "Show each check in a tab of its own", true, None, About::Ticket(crate::tickets_ui::Key::Pr("acme/app".into(), 42))),
            ("film", AgentKind::Claude, "Film ready", "The cache that lied", false, None, About::Film { id: "the-cache-that-lied".into(), on_screen: false }),
            ("long", AgentKind::Claude, &huge, &huge, true, None, About::Session),
        ];
        let mut wanted = samples.into_iter().filter(|sample| wanted == "all" || wanted.split(',').any(|w| w == sample.0));
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((name, agent, title, body, needs_you, approval, about)) = wanted.nth(next) {
            let popup = Popup {
                session_id: format!("debug-{name}"),
                about,
                agent,
                title: one_line(title).into(),
                body: one_line(body).into(),
                needs_you,
                approval: approval.map(|(id, _)| id),
                review: approval.is_some_and(|(_, review)| review),
                workspace: cx.weak_entity(),
                main: self.main_window,
                until: Instant::now() + SHOWN_FOR,
                snooze: true,
                fresh: true,
                picture: None,
            };
            self.show_popup(popup, cx);
        }
    }

    /// v2 (M42): when the quiet hours end, what they held as one notification.
    pub fn notify_digest_tick(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        self.debug_sample_popups(cx);
        self.show_waiting_popup(cx);
        // Also with the quiet hours switched off: what they held still comes.
        let rules = glasscode_core::delivery::Rules { quiet: self.state.notify.quiet, silent: self.state.notify.sound_off };
        let now = glasscode_core::clock::now_ms();
        let minute = glasscode_core::clock::local_minutes(now).map_or(12 * 60, glasscode_core::clock::minute_of_day);
        keep_delivery();
        if let Some(digest) = delivery_mut(|d| d.digest(&rules, now, minute)) {
            let (initials, agent) = (self.state.manager.initials(), self.state.manager.brain);
            self.notify(&digest.matter, About::Manager(initials.into()), agent, digest.title, digest.body, false, None, false, cx);
        }
    }

    /// Close a session's notifications (it was opened).
    pub fn dismiss_popups_for(&mut self, session_id: &str, cx: &mut App) {
        acknowledge(session_id);
        let mine: Vec<AnyWindowHandle> = self.popups.iter().filter(|(id, _)| id == session_id).map(|(_, h)| *h).collect();
        for handle in mine {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.popups.retain(|(id, _)| id != session_id);
    }
}

/// From the top of the Mac's screen to the first window: its menu bar, and a little.
const MENU_BAR: f32 = 42. - INSET;

/// Where the notification in `place` (0 is the first) goes on a screen whose area is `area`. On
/// the Mac they hang from the top right, below the menu bar, the first place at the top. On
/// Windows they stand at the bottom right, above the taskbar, where Windows shows its own; the
/// first place is the corner.
///
/// The window is larger than the card by `INSET` on each side (the card's shadow).
///
/// The card follows the interface's `scale`, as what it holds does (at 130 % its buttons reached
/// past a card of the 100 % size); the room to the screen's edge and the menu bar belong to the
/// system and stay as they are.
///
/// It never leaves the area: on a screen smaller than the card it is as large as the screen, and a
/// place there is no room for (`places`) is the last one.
fn popup_bounds(area: Bounds<Pixels>, place: usize, scale: f32) -> Bounds<Pixels> {
    let size = size(px(WIDTH * scale), px(HEIGHT * scale)).min(&area.size);
    let step = (size.height + px(GAP * scale)) * place as f32;
    let y = if cfg!(windows) { area.bottom() - size.height - px(MARGIN) - step } else { area.top() + px(MENU_BAR) + step };
    let last = point(area.right() - size.width, area.bottom() - size.height);
    Bounds { origin: point(last.x - px(MARGIN), y).min(&last).max(&area.origin), size }
}

/// How many notifications have room over each other in `area`, up to `MAX_SHOWN`.
fn places(area: Bounds<Pixels>, scale: f32) -> usize {
    let room = f32::from(area.size.height) - MARGIN - if cfg!(windows) { MARGIN } else { MENU_BAR };
    let gap = GAP * scale;
    (((room + gap) / (HEIGHT * scale + gap)) as usize).clamp(1, MAX_SHOWN)
}

/// The start of a text, at most `WORDS_MAX` characters, with "…" where it was cut. Only that much
/// of it is read.
pub(crate) fn cut_short(text: &str) -> String {
    let text = text.trim_start();
    match text.char_indices().nth(WORDS_MAX) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.trim_end().to_string(),
    }
}

/// The same on one line: a card has no room for a text's own lines.
fn one_line(text: &str) -> String {
    cut_short(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the message at the foot of a window `window` wide goes: from its right edge, and how wide
/// it may be. `beside` is what stands at that edge (a panel; 0 for none). It goes beside it, or over
/// it when too little would be left, and never past the window's border.
pub(crate) fn toast_place(window: Pixels, beside: Pixels, scale: f32) -> (Pixels, Pixels) {
    let (edge, most) = (px(TOAST_EDGE * scale), px(TOAST_WIDTH * scale));
    let left = window - beside - edge * 2.;
    if beside > px(0.) && left >= px(TOAST_LEAST * scale) { (beside + edge, left.min(most)) } else { (edge, (window - edge * 2.).min(most)) }
}

/// The message in its box at the foot of the window: as wide as its words, on `TOAST_LINES` lines at most.
pub(crate) fn toast_box(message: impl Into<SharedString>) -> Div {
    toast_on(message, TOAST_LINES)
}

fn toast_on(message: impl Into<SharedString>, lines: usize) -> Div {
    div()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::selected())
        .text_color(theme::text())
        .shadow_lg()
        .child(div().overflow_hidden().text_ellipsis().line_clamp(lines).child(message.into()))
}

/// The left edge of what is `wide` and at the height `y` of a window: in the middle, and beside the
/// window's own buttons (`caption`, the corner they take) where it would reach under them.
fn toast_left(wide: Pixels, y: Pixels, window: Size<Pixels>, caption: Size<Pixels>, edge: Pixels) -> Pixels {
    let right = if y < caption.height { window.width - caption.width } else { window.width };
    ((window.width - wide) / 2.).min(right - edge - wide).max(edge)
}

/// Where a message `want` large goes in `window` while a dialog's box is at `card`: over the box, at the
/// top edge of the window, else under it, at the foot. None where neither has the room: then it has fewer
/// lines, and at last is a thin one at the top edge ([`toast_line`]). It never lies on the box, whose title and buttons are at its
/// two ends.
fn toast_off(card: Bounds<Pixels>, want: Size<Pixels>, window: Size<Pixels>, caption: Size<Pixels>, scale: f32) -> Option<Point<Pixels>> {
    let (over, under) = (card.top(), window.height - card.bottom());
    let fits = |room: Pixels| want.height + px(TOAST_NEAR * 2.) <= room;
    // Off the edge as far as the room lets it, and never nearer to the box than to the edge.
    let off = |room: Pixels| ((room - want.height) / 2.).min(px(TOAST_OFF * scale));
    let y = if fits(over) {
        off(over)
    } else if fits(under) {
        window.height - off(under) - want.height
    } else {
        return None;
    };
    Some(point(toast_left(want.width, y, window, caption, px(TOAST_EDGE * scale)), y))
}

/// The line at the top edge of `window`, all of it over the dialog's box at `card`: what is left there
/// of a window that the box fills.
fn toast_line(card: Bounds<Pixels>, window: Size<Pixels>, caption: Size<Pixels>, scale: f32) -> Bounds<Pixels> {
    let edge = px(TOAST_EDGE * scale);
    let height = (card.top() - px(2.)).min(px(TOAST_LINE * scale)).max(px(0.));
    // Clear of the window's own buttons on both sides, so that it is in the middle.
    let wide = (window.width - (caption.width + edge) * 2.).min(px(TOAST_LINE_WIDTH * scale)).max(px(0.));
    let y = ((card.top() - height) / 2.).min(px(TOAST_OFF * scale));
    Bounds { origin: point((window.width - wide) / 2., y), size: size(wide, height) }
}

/// The message while a dialog is open: beside its box, wherever this frame has laid that out. It is
/// drawn after the dialog (`Deferred::with_priority`), so the place is this frame's own.
pub(crate) struct ToastOverDialog {
    message: SharedString,
    card: Rc<Cell<Option<Bounds<Pixels>>>>,
    drawn: Option<AnyElement>,
}

impl ToastOverDialog {
    pub fn new(message: impl Into<SharedString>, card: Rc<Cell<Option<Bounds<Pixels>>>>) -> Self {
        ToastOverDialog { message: message.into(), card, drawn: None }
    }
}

impl IntoElement for ToastOverDialog {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for ToastOverDialog {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// It takes no room of its own: its place comes from the dialog's.
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(Style { position: Position::Absolute, ..Style::default() }, None, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let (view, caption, scale) = (window.viewport_size(), crate::dialog_frame::caption(), theme::scale());
        let edge = px(TOAST_EDGE * scale);
        // No dialog was drawn yet: as over one that takes no room.
        let card = self.card.get().unwrap_or(Bounds { origin: point(px(0.), view.height), size: Size::default() });
        let most = px(TOAST_WIDTH * scale).min(view.width - caption.width - edge * 2.).max(px(0.));
        // With as many of its lines as there is room for.
        let boxed = (1..=TOAST_LINES).rev().find_map(|lines| {
            let mut toast = div().flex().child(toast_on(self.message.clone(), lines).max_w(most)).into_any_element();
            let want = toast.layout_as_root(size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
            toast_off(card, want, view, caption, scale).map(|at| (toast, at))
        });
        let (mut drawn, at) = match boxed {
            Some(boxed) => boxed,
            None => {
                let line = toast_line(card, view, caption, scale);
                let words = div()
                    .min_w_0()
                    .max_w_full()
                    .h(line.size.height)
                    .px(theme::sz(10.))
                    .rounded(theme::sz(6.))
                    .bg(theme::selected())
                    .text_color(theme::text())
                    .text_size((line.size.height * 0.66).min(theme::sz(13.)))
                    .line_height(line.size.height)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.message.replace('\n', " "));
                let mut line_box = div().flex().justify_center().w(line.size.width).h(line.size.height).child(words).into_any_element();
                line_box.layout_as_root(line.size.map(AvailableSpace::Definite), window, cx);
                (line_box, line.origin)
            }
        };
        drawn.prepaint_at(point(at.x.round(), at.y.round()), window, cx);
        self.drawn = Some(drawn);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        if let Some(drawn) = &mut self.drawn {
            drawn.paint(window, cx);
        }
    }
}

/// A notification in a window of its own, which goes by itself at the notification's time.
fn open_popup(view: Entity<Popup>, bounds: Bounds<Pixels>, display: DisplayId, cx: &mut App) -> Option<AnyWindowHandle> {
    let left = view.read(cx).until.saturating_duration_since(Instant::now());
    let opened = cx.open_window(
        WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: false,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: Some(display),
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        |window, cx| {
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(left).await;
                    let _ = cx.update(|window, _| window.remove_window());
                })
                .detach();
            view
        },
    );
    match opened {
        Ok(handle) => Some(handle.into()),
        Err(error) => {
            log::warn!("could not show a notification: {error:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_stand_one_after_the_other_from_the_corner() {
        // A 1920 × 1080 screen with a taskbar of 48 at the bottom (the work area on Windows).
        let area = Bounds { origin: point(px(0.), px(0.)), size: size(px(1920.), px(1032.)) };
        let (first, second) = (popup_bounds(area, 0, 1.), popup_bounds(area, 1, 1.));
        assert_eq!((first.size, second.size), (size(px(WIDTH), px(HEIGHT)), size(px(WIDTH), px(HEIGHT))));
        assert_eq!((first.right(), second.right()), (px(1920. - MARGIN), px(1920. - MARGIN)));
        // The card, inside the window by the inset, is 20 from the edge of the work area, and
        // two cards are 12 apart (16 on the Mac).
        assert_eq!((MARGIN + INSET, GAP + 2. * INSET), (20., if cfg!(windows) { 12. } else { 16. }));
        if cfg!(windows) {
            assert_eq!(first.bottom(), px(1032. - MARGIN), "the first is in the corner, above the taskbar");
            assert_eq!(second.bottom(), first.top() - px(GAP), "the next is above it");
        } else {
            assert_eq!(first.top(), px(MENU_BAR), "the first is under the menu bar");
            assert_eq!(second.top(), first.bottom() + px(GAP), "the next is under it");
        }
        // A second screen to the left, whose work area starts lower (a taskbar at its top).
        let left = Bounds { origin: point(px(-1280.), px(40.)), size: size(px(1280.), px(984.)) };
        let corner = popup_bounds(left, 0, 1.);
        assert_eq!(corner.right(), px(-MARGIN));
        assert!(left.contains(&corner.origin) && corner.bottom() <= left.bottom(), "{corner:?}");
    }

    #[test]
    fn a_notification_grows_with_the_scale_and_keeps_its_corner() {
        let area = Bounds { origin: point(px(0.), px(0.)), size: size(px(1920.), px(1032.)) };
        let (first, second) = (popup_bounds(area, 0, 1.3), popup_bounds(area, 1, 1.3));
        assert_eq!(first.size, size(px(WIDTH * 1.3), px(HEIGHT * 1.3)));
        assert_eq!(first.right(), px(1920. - MARGIN), "the same room to the screen's edge");
        if cfg!(windows) {
            assert_eq!(first.bottom(), px(1032. - MARGIN));
            assert!((f32::from(first.top() - second.bottom()) - GAP * 1.3).abs() < 0.01, "{first:?} {second:?}");
        } else {
            assert_eq!(first.top(), px(MENU_BAR));
            assert!((f32::from(second.top() - first.bottom()) - GAP * 1.3).abs() < 0.01, "{first:?} {second:?}");
        }
    }

    #[test]
    fn every_notification_is_whole_on_its_screen() {
        // In a screen's own points: two of different density beside each other, one to the left
        // and above, a small dense one, and one smaller than the card.
        let areas = [(0., 0., 1706.7, 1018.7), (2048., 0., 2752., 1104.), (-1280., -1024., 1280., 984.), (0., 0., 1097., 569.), (100., 50., 300., 90.)];
        for (x, y, width, height) in areas {
            let area = Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) };
            for scale in [0.9, 1., 1.15, 1.3] {
                let shown = places(area, scale);
                assert!((1..=MAX_SHOWN).contains(&shown));
                let cards: Vec<_> = (0..MAX_SHOWN).map(|place| popup_bounds(area, place, scale)).collect();
                for card in &cards {
                    assert!(card.left() >= area.left() && card.top() >= area.top() && card.right() <= area.right() && card.bottom() <= area.bottom(), "{card:?} is not in {area:?} at {scale}");
                }
                for two in cards[..shown].windows(2) {
                    assert!(!two[0].intersects(&two[1]), "{two:?} in {area:?} at {scale}");
                }
            }
        }
    }

    #[test]
    fn as_many_notifications_as_the_screen_has_room_for() {
        let screen = |height: f32| Bounds { origin: point(px(0.), px(0.)), size: size(px(1920.), px(height)) };
        assert_eq!(places(screen(1032.), 1.), 4, "never more than the most");
        assert_eq!(places(screen(1032.), 1.3), 4);
        assert_eq!(places(screen(569.), 1.3), 3, "a 1080p screen at 175 %");
        assert_eq!(places(screen(100.), 1.), 1, "one is always shown");
    }

    #[test]
    fn a_long_text_is_cut_and_a_short_one_is_kept() {
        assert_eq!(cut_short("  The film is ready.\nPlay it.\n"), "The film is ready.\nPlay it.");
        let edge = "é".repeat(WORDS_MAX);
        assert_eq!(cut_short(&edge), edge);
        let cut = cut_short(&"é".repeat(1_000_000));
        assert_eq!((cut.chars().count(), cut.chars().last()), (WORDS_MAX + 1, Some('…')));
        assert_eq!(cut_short(&format!("{} {}", "a".repeat(WORDS_MAX - 1), "b".repeat(9))), format!("{}…", "a".repeat(WORDS_MAX - 1)), "no space before the mark");
        assert_eq!(one_line(" Two\n\n  lines\tand a tab "), "Two lines and a tab");
    }

    #[test]
    fn a_message_never_leaves_the_window() {
        for scale in [0.9, 1., 1.3] {
            for window in [300., 900., 1440., 3000.] {
                for beside in [0., 330., 428. * scale, 700., 2000.] {
                    let (right, width) = toast_place(px(window), px(beside), scale);
                    assert!(width > px(0.) && width <= px(TOAST_WIDTH * scale), "{width:?}");
                    assert!(right >= px(TOAST_EDGE * scale) && right + width <= px(window - TOAST_EDGE * scale + 0.01), "{window} {beside} {scale}: {right:?} {width:?}");
                }
            }
        }
        // Beside the open chat panel in the smallest window; over a panel that leaves no room.
        assert_eq!(toast_place(px(900.), px(412.), 1.), (px(428.), px(420.)));
        assert_eq!(toast_place(px(900.), px(700.), 1.), (px(16.), px(420.)));
    }

    /// Whatever the dialog, the window and the scale: the message is in the window, off the dialog's
    /// box and off the window's own buttons.
    #[test]
    fn a_message_never_lies_on_a_dialog() {
        use crate::dialog_frame::{Width, room};
        let (mut over, mut under, mut line) = (0, 0, 0);
        for (wide, high) in [(900., 560.), (1024., 700.), (1440., 900.), (1920., 1040.)] {
            let window = size(px(wide), px(high));
            for scale in [0.9, 1., 1.15, 1.3] {
                for caption in [Size::default(), size(px(146. * scale), px(50. * scale))] {
                    for width in [Width::Confirm, Width::Form, Width::Wide, Width::Large] {
                        let room = room(window, width, scale, caption);
                        for part in [0.2, 0.5, 0.8, 1.] {
                            // In the middle of its place, or at its top: both are where a box can be.
                            let height = room.size.height * part;
                            for top in [room.top, room.top + (room.size.height - height) / 2., room.top + room.size.height - height] {
                                let card = Bounds { origin: point((window.width - room.size.width) / 2., top), size: size(room.size.width, height) };
                                for lines in 1..=TOAST_LINES {
                                    let want = size(px(TOAST_WIDTH * scale).min(window.width - caption.width - px(TOAST_EDGE * scale * 2.)), px((26. + 20. * lines as f32) * scale));
                                    let toast = match toast_off(card, want, window, caption, scale) {
                                        Some(origin) if origin.y < card.top() => {
                                            over += 1;
                                            Bounds { origin, size: want }
                                        }
                                        Some(origin) => {
                                            under += 1;
                                            Bounds { origin, size: want }
                                        }
                                        None => {
                                            line += 1;
                                            toast_line(card, window, caption, scale)
                                        }
                                    };
                                    let what = format!("{width:?} at {top:?} of {window:?} at {scale}: {toast:?} and {card:?}");
                                    assert!(toast.bottom() <= card.top() || toast.top() >= card.bottom(), "on the dialog: {what}");
                                    assert!(toast.left() >= px(0.) && toast.top() >= px(0.) && toast.right() <= window.width && toast.bottom() <= window.height, "out of the window: {what}");
                                    assert!(toast.right() <= window.width - caption.width || toast.top() >= caption.height, "under the window's buttons: {what}");
                                    assert!(toast.size.height >= px(14.) && toast.size.width >= px(300.), "too small to read: {what}");
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(over > 0 && under > 0 && line > 0, "{over} {under} {line}");
        // A question in a wide window has it at the top edge, as before; a box at the top has it under it.
        let window = size(px(1440.), px(900.));
        let card = |top: f32, height: f32| Bounds { origin: point(px(500.), px(top)), size: size(px(440.), px(height)) };
        assert_eq!(toast_off(card(350., 200.), size(px(420.), px(46.)), window, Size::default(), 1.), Some(point(px(510.), px(12.))));
        assert_eq!(toast_off(card(24., 500.), size(px(420.), px(46.)), window, Size::default(), 1.), Some(point(px(510.), px(842.))));
        assert_eq!(toast_off(card(24., 852.), size(px(420.), px(46.)), window, Size::default(), 1.), None);
        assert_eq!(toast_line(card(24., 852.), window, Size::default(), 1.), Bounds { origin: point(px(400.), px(1.)), size: size(px(640.), px(22.)) });
        // A window of no size at all is no reason to panic.
        let none = toast_line(card(0., 10.), Size::default(), size(px(146.), px(50.)), 1.);
        assert_eq!(none.size, size(px(0.), px(0.)));
    }
}
