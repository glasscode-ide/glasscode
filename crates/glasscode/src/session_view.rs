//! The centre of the Sessions view: a tab for each session of the worktree on screen, for its Show
//! me how (`video_tab.rs`) and for each file open in it (`file_view.rs`), the Chat and Terminal control, and the session in a column
//! with a short header, over the backdrop. With no session, the empty state.

use gpui::{AnyElement, ClickEvent, Context, Focusable, FontWeight, ScrollHandle, SharedString, Stateful, Window, div, prelude::*};
use glasscode_core::agents::AgentActivity;
use glasscode_core::model::{AgentKind, Session, SessionView};

use crate::backdrop;
use crate::centre_head::{self, SessionHead};
use crate::icons;
use crate::menus;
use crate::shell::CenterTab;
use crate::sidebar;
use crate::theme;
use crate::ui;
use crate::workspace::Workspace;

/// Behind a session the backdrop is dimmer than on Today (U04).
const BACKDROP_STRENGTH: f32 = 0.6;
/// The corners of the column.
const RADIUS: f32 = 14.;
/// The name of a film tab: always the whole name of the feature.
const FILM_TITLE: &str = "Show me how";

// ----- the tabs ------------------------------------------------------------------------------------

/// The tabs of the centre while `active` is on screen: one for each session of its worktree, in
/// the order of `sessions`, then the other tabs of `open` in their order (Show me how, and the
/// files open in that worktree, `FileTabs::paths_in`).
pub fn tab_list(sessions: &[Session], active: &Session, open: &[CenterTab]) -> Vec<CenterTab> {
    sessions
        .iter()
        .filter(|s| s.project_id == active.project_id && s.worktree == active.worktree)
        .map(|s| CenterTab::Session(s.id.clone()))
        .chain(open.iter().filter(|t| !matches!(t, CenterTab::Session(_))).cloned())
        .collect()
}

/// The tab in front: the file or Show me how that was in front while it stays open, else the tab
/// of the session on screen.
pub fn front_tab(tabs: &[CenterTab], was: Option<&CenterTab>, active: &str) -> usize {
    was.filter(|t| !matches!(t, CenterTab::Session(_)))
        .and_then(|was| tabs.iter().position(|t| t == was))
        .or_else(|| tabs.iter().position(|t| matches!(t, CenterTab::Session(id) if id == active)))
        .unwrap_or(0)
}

/// The tab that comes to the front when the tab at `closing` closes: the one after it, else the
/// one before it. None for the only tab.
pub fn neighbour(tabs: &[CenterTab], closing: usize) -> Option<&CenterTab> {
    if closing >= tabs.len() {
        return None;
    }
    tabs.get(closing + 1).or_else(|| closing.checked_sub(1).and_then(|i| tabs.get(i)))
}

/// Whether the tab in front shows a session, with its Chat and its Terminal.
fn shows_a_session(front: Option<&CenterTab>) -> bool {
    !matches!(front, Some(CenterTab::File(_) | CenterTab::Video(_)))
}

/// A button of a header in the centre: its icon, and its words when they fit; else they are its tip.
pub(crate) fn header_button(id: &'static str, glyph: &'static [u8], label: &'static str, words: bool) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(theme::sz(6.))
        .h(theme::sz(26.))
        .min_w(theme::sz(26.))
        .when(words, |d| d.px(theme::sz(8.)))
        .rounded(theme::sz(6.))
        .text_size(theme::sz(12.5))
        .text_color(theme::text_soft())
        .cursor_pointer()
        .hover(|s| s.bg(theme::tint()).text_color(theme::text()))
        .active(|s| s.bg(theme::selected()))
        .child(icons::icon(glyph, theme::sz(15.), theme::sz(15.), theme::text_soft()))
        .map(|d| if words { d.child(label) } else { d.tooltip(ui::tip(label)) })
}

/// The end of a strip that scrolls: the tabs go on under it.
fn strip_edge(left: bool) -> gpui::Div {
    let (ground, mut clear) = (theme::bg(), theme::bg());
    clear.a = 0.;
    let (from, to) = if left { (ground, clear) } else { (clear, ground) };
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(theme::sz(18.))
        .bg(gpui::linear_gradient(90., gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.)))
        .map(|d| if left { d.left_0() } else { d.right_0() })
}

impl Workspace {
    /// The width of the centre, as at 100 %: the window less the sidebars that show.
    pub(crate) fn centre_width(&self) -> f32 {
        self.panels().centre
    }

    /// `Workspace.tabs`, made again from the sessions of the worktree on screen (sessions come
    /// and go in many places), its Show me how and the files open in it. These two stay in front
    /// until a session is shown (`FileTabs::front`, `FilmTabs::front`; `show_session` notes when
    /// in `today.navigated_at`).
    fn sync_tabs(&mut self, active: &Session) {
        let files = self.gh.files.tabs.paths_in(&active.worktree).into_iter().map(CenterTab::File);
        let open: Vec<CenterTab> = self.film_tabs.beside(active).map(CenterTab::Video).into_iter().chain(files).collect();
        self.tabs = tab_list(&self.state.sessions, active, &open);
        let shown = self.today.navigated_at;
        let film = self.film_tabs.front(Some(&active.id), shown).map(CenterTab::Video);
        let front = film.or_else(|| self.gh.files.tabs.front(&active.id, shown).map(CenterTab::File));
        self.tab = front_tab(&self.tabs, front.as_ref(), &active.id);
    }

    /// A click on a tab: a session tab shows its session, as its row in the sidebar does (a
    /// session change, so it goes on the back list); a file or Show me how comes to the front.
    fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.get(index).cloned() {
            Some(CenterTab::Session(id)) => {
                self.tab = index;
                self.gh.files.tabs.session_to_front();
                self.film_tabs.step_back();
                self.open_session(&id, window, cx);
            }
            Some(CenterTab::File(path)) => {
                self.tab = index;
                // A file in Edit takes the keyboard again.
                let editor = self.gh.files.tabs.get(&path).filter(|t| t.editing).and_then(|t| t.editor.clone());
                self.show_file_tab(path, cx);
                if let Some(editor) = editor {
                    window.focus(&editor.read(cx).focus_handle(cx), cx);
                }
            }
            Some(CenterTab::Video(worktree)) => {
                self.tab = index;
                self.film_tab_to_front(&worktree, cx);
            }
            None => {}
        }
    }

    /// The tab's ×. A session closes as with the sidebar's ×; when it is the one on screen, its
    /// neighbour comes to the front first, as a click on that tab would. A file tab in front
    /// gives the front to its neighbour too.
    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index).cloned() else { return };
        let next = neighbour(&self.tabs, index).cloned();
        match tab.clone() {
            CenterTab::Session(id) => {
                if self.state.active_session.as_deref() == Some(id.as_str()) {
                    // A file next to it leaves the choice to `close_session`.
                    if let Some(CenterTab::Session(next)) = next {
                        self.open_session(&next, window, cx);
                    }
                }
                self.close_session(&id, window, cx);
            }
            CenterTab::File(path) => {
                // Unsaved changes in its editor: "Save the changes?" first (U20); the answer
                // closes it.
                if !self.ask_before_closing_tab(&path, cx) {
                    self.close_file_tab(&path, window, cx);
                }
            }
            // A film goes on being made; the tab has it again when it is opened again.
            CenterTab::Video(worktree) => {
                self.film_tabs.close(&worktree);
                self.tab_closed(&tab, window, cx);
            }
        }
    }

    /// The file tab goes, and its neighbour comes to the front if it was in front.
    pub(crate) fn close_file_tab(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        self.gh.files.tabs.close(path);
        self.tab_closed(&CenterTab::File(path.to_path_buf()), window, cx);
    }

    /// `tab`, a file or Show me how, leaves the strip.
    fn tab_closed(&mut self, tab: &CenterTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t == tab) else {
            return cx.notify();
        };
        let next = neighbour(&self.tabs, index).cloned();
        let in_front = index == self.tab;
        self.tabs.remove(index);
        if in_front {
            self.tab = next.as_ref().and_then(|n| self.tabs.iter().position(|t| t == n)).unwrap_or(0);
            match next {
                Some(CenterTab::File(next)) => self.show_file_tab(next, cx),
                Some(CenterTab::Video(next)) => self.film_tab_to_front(&next, cx),
                Some(CenterTab::Session(next)) if self.state.active_session.as_deref() != Some(next.as_str()) => self.open_session(&next, window, cx),
                // The session on screen comes back: so does the keyboard, which the window
                // held while the file was in front (`keep_keys_on_screen`).
                Some(CenterTab::Session(_)) => self.focus_active_if_watching(window, cx),
                None => {}
            }
        } else if index < self.tab {
            self.tab -= 1;
        }
        cx.notify();
    }

    pub(crate) fn render_center(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active_session().cloned();
        let centre = self.centre_width();
        // The backdrop shows behind sessions unless Appearance says otherwise; without it the
        // column's glass lies on the plain ground.
        let layer = self.state.appearance.backdrop_in_sessions.then(|| self.backdrop_layer(BACKDROP_STRENGTH, window, cx));
        let alone = self.film_tabs.alone(active.as_ref(), self.today.navigated_at);
        let (strip, body) = match (alone, active) {
            // Show me how of a worktree without a session.
            (Some(worktree), active) => {
                (self.tabs, self.tab) = (vec![CenterTab::Video(worktree.clone())], 0);
                if let Some(session) = active {
                    self.keep_keys_on_screen(&session, window, cx);
                }
                self.film_tab_keys(&worktree, window, cx);
                let place = self.film_tabs.get(&worktree).map(|tab| (tab.project().to_string(), worktree.clone()));
                let strip = place.map(|place| self.render_tab_strip(place, None, window, cx));
                (strip, self.render_film_tab(&worktree, window, cx))
            }
            (None, Some(session)) => {
                self.sync_tabs(&session);
                let strip = self.render_tab_strip((session.project_id.clone(), session.worktree.clone()), Some(&session), window, cx);
                let body = match self.tabs.get(self.tab).cloned() {
                    Some(CenterTab::File(path)) => {
                        self.keep_keys_on_screen(&session, window, cx);
                        self.render_file_view(&path, cx)
                    }
                    Some(CenterTab::Video(worktree)) => {
                        self.keep_keys_on_screen(&session, window, cx);
                        self.film_tab_keys(&worktree, window, cx);
                        self.render_film_tab(&worktree, window, cx)
                    }
                    _ => self.render_session(session, window, cx),
                };
                (Some(strip), body)
            }
            (None, None) => (None, self.render_empty_state(cx)),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme::bg())
            .children(strip)
            .child(div().relative().flex().flex_col().flex_1().min_h_0().p(theme::sz(centre_head::margin(centre))).children(layer).child(body))
    }

    /// With a file or Show me how in front, the session's terminal or message box is not drawn, and a key sent
    /// to it would go nowhere (Jump, opening a session, Mention in session give it the keyboard).
    /// The window takes the keyboard, as after a click, so that its keys keep working.
    fn keep_keys_on_screen(&mut self, session: &Session, window: &mut Window, cx: &mut Context<Self>) {
        let terminal = self.terminals.get(&session.id).map(|t| t.read(cx).focus_handle_clone());
        // The same choice as `focus_active`, which made the message box only for the Chat view.
        let composer = (self.session_view(session) == SessionView::Chat && session.agent != AgentKind::Shell).then(|| self.chat_composer(&session.id, window, cx).read(cx).focus_handle_clone());
        if terminal.into_iter().chain(composer).any(|handle| handle.is_focused(window)) {
            window.focus(&self.focus, cx);
        }
    }

    /// The tabs of the worktree at `place` (its project and its folder), "+" for one more session
    /// there, and the Chat and Terminal control of the session on screen, in one row. Tabs that do not
    /// fit at their narrowest scroll sideways, and a button at their end lists them all.
    fn render_tab_strip(&mut self, place: (String, std::path::PathBuf), session: Option<&Session>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // With a file or Show me how in front, the Chat and Terminal control would change a view
        // that is not on screen; it shows again with the session.
        let viewed = session.filter(|session| shows_a_session(self.tabs.get(self.tab)) && session.agent != AgentKind::Shell);
        let centre = self.centre_width();
        let overflow = centre_head::tabs_overflow(centre, self.tabs.len(), viewed.is_some());
        // The tab that comes to the front scrolls into view, and so does the one that is there when
        // the strip gets another width or number of tabs; otherwise the strip stays where the person
        // scrolled it.
        let now = self.tabs.get(self.tab).cloned().map(|front| (front, self.tabs.len(), centre.round() as i32, viewed.is_some()));
        let index = self.tab;
        let kept = window.use_keyed_state("center-tabs", cx, |_, _| (ScrollHandle::new(), None::<(CenterTab, usize, i32, bool)>));
        let (scroll, moved) = kept.update(cx, |(handle, shown), _| {
            let moved = *shown != now;
            if moved {
                *shown = now.clone();
                handle.scroll_to_item(index);
            }
            (handle.clone(), moved)
        });
        if moved {
            // GPUI measures against the width that the strip had in the frame before: a strip that got
            // narrower needs it once more.
            let scroll = scroll.clone();
            window.on_next_frame(move |window, _| {
                scroll.scroll_to_item(index);
                window.refresh();
            });
        }
        let mut tabs: Vec<AnyElement> = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let on = i == self.tab;
            let close = sidebar::row_button(SharedString::from(format!("center-tab-close-{i}")), icons::CLOSE, Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| this.close_tab(i, window, cx))));
            // A session tab has its state's dot, which the × covers while the pointer is on the
            // tab; a file tab has no state, and its × shows.
            let (mark, title, dot, close): (AnyElement, String, AnyElement, Option<AnyElement>) = match tab {
                CenterTab::Session(id) => {
                    let Some(s) = self.state.session(id) else { continue };
                    let dot = match self.row_state(s) {
                        sidebar::RowState::NeedsYou => ui::dot(theme::attention()),
                        sidebar::RowState::Working => ui::dot(theme::added()),
                        sidebar::RowState::Finished => ui::dot(theme::link()),
                        sidebar::RowState::Idle => ui::dot(theme::border_strong()),
                    };
                    (sidebar::agent_icon(s.agent, 14., self.terminals.contains_key(id)).into_any_element(), self.session_title(s), dot.into_any_element(), Some(close))
                }
                // A file with unsaved changes has a dot in the place of its ×, which shows on
                // hover as on a session tab.
                CenterTab::File(path) if self.gh.files.tabs.get(path).is_some_and(|t| t.dirty) => (
                    icons::icon(icons::FILE, theme::sz(14.), theme::sz(14.), theme::muted()).into_any_element(),
                    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    ui::dot(theme::attention()).into_any_element(),
                    Some(close),
                ),
                CenterTab::File(path) => (
                    icons::icon(icons::FILE, theme::sz(14.), theme::sz(14.), theme::muted()).into_any_element(),
                    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    close,
                    None,
                ),
                // Its × shows as a file's, and a dot in its place says that a film is being made, or
                // waits for the person, as on the tab of its session.
                CenterTab::Video(worktree) => {
                    let mark = icons::icon(icons::FILM, theme::sz(14.), theme::sz(14.), theme::muted()).into_any_element();
                    let stage = self.film_stage(worktree);
                    let waits = matches!(stage, glasscode_core::video::tab::Stage::Asks | glasscode_core::video::tab::Stage::YourTurn);
                    match stage.goes_on() {
                        true => (mark, FILM_TITLE.into(), ui::dot(if waits { theme::attention() } else { theme::added() }).into_any_element(), Some(close)),
                        false => (mark, FILM_TITLE.into(), close, None),
                    }
                }
            };
            let group = SharedString::from(format!("center-tab-{i}"));
            tabs.push(
                div()
                    .id(group.clone())
                    .group(group.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .gap(theme::sz(5.))
                    .min_w(theme::sz(if on { centre_head::TAB_FRONT } else { centre_head::TAB_MIN }))
                    .max_w(theme::sz(220.))
                    // The one in front is the last to lose the end of its name; in a strip that scrolls
                    // it keeps it, as far as there is room. Neither number is under 1: once the other
                    // tabs are at their narrowest, the one in front would take only that part of what
                    // is too much, and the last tab would be cut.
                    .flex_shrink(if on { 1. } else { 20. })
                    .when(on && overflow, |d| d.flex_none().max_w(theme::sz(centre_head::tab_room(centre, viewed.is_some(), true).min(220.))))
                    .h(theme::sz(30.))
                    .px(theme::sz(7.))
                    .rounded(theme::sz(7.))
                    .text_size(theme::sz(12.5))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::raised()).text_color(theme::text()).font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.text_color(theme::muted()).hover(|s| s.bg(theme::hover()).text_color(theme::text())).active(|s| s.bg(theme::selected())))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.select_tab(i, window, cx)))
                    .child(mark)
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                    .child(dot)
                    .when_some(close, |d, close| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right(theme::sz(3.))
                                .flex()
                                .items_center()
                                .rounded(theme::sz(5.))
                                .bg(if on { theme::raised() } else { theme::hover() })
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .child(close),
                        )
                    })
                    .into_any_element(),
            );
        }
        // The tabs go on under the ends of the strip while it is not scrolled to them.
        let (at, most) = (-scroll.offset().x, scroll.max_offset().x);
        let (before, after) = (overflow && at > gpui::px(1.), overflow && at < most - gpui::px(1.));
        let list = overflow.then(|| {
            let menu = self.tab_list_open.then(|| self.render_tab_list(cx));
            let button = header_button("center-tab-list-button", icons::CHEVRON_DOWN, "All tabs", false).size(theme::sz(28.)).when(self.tab_list_open, |d| d.bg(theme::hover())).on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                this.tab_list_open = this.menu_opens(menus::TABS, click);
                cx.notify();
            }));
            ui::below(button, menu, ui::MenuPlace { right: true, up: false }).flex_none()
        });
        let (project, worktree) = place;
        let add = div()
            .id("center-tab-add")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::sz(28.))
            .rounded(theme::sz(6.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover()))
            .active(|s| s.bg(theme::selected()))
            .tooltip(ui::tip("New session in this worktree"))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_new_session(Some(project.clone()), Some(worktree.clone()), window, cx)))
            .child(icons::icon(icons::PLUS, theme::sz(15.), theme::sz(15.), theme::text_soft()));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(8.))
            .h(theme::sz(42.))
            .px(theme::sz(8.))
            .bg(theme::bg())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("center-tab-list")
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(theme::sz(centre_head::TAB_GAP))
                            .overflow_x_scroll()
                            .track_scroll(&scroll)
                            .children(tabs),
                    )
                    .when(before, |d| d.child(strip_edge(true)))
                    .when(after, |d| d.child(strip_edge(false))),
            )
            // Outside the tabs' scroll, so that they show however many tabs there are.
            .children(list)
            .child(add)
            .children(viewed.map(|session| self.view_control(session, cx)))
            .into_any_element()
    }

    /// The list of all tabs, with what waits for the person in each.
    fn render_tab_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.tabs.iter().enumerate().filter_map(|(i, tab)| {
            let (name, note) = match tab {
                CenterTab::Session(id) => {
                    let session = self.state.session(id)?;
                    let note = match self.row_state(session) {
                        sidebar::RowState::NeedsYou => Some("Needs you"),
                        sidebar::RowState::Working => Some("Working"),
                        sidebar::RowState::Finished => Some("Finished"),
                        sidebar::RowState::Idle => None,
                    };
                    (self.session_title(session), note)
                }
                CenterTab::File(path) => {
                    let dirty = self.gh.files.tabs.get(path).is_some_and(|tab| tab.dirty);
                    (path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), dirty.then_some("Not saved"))
                }
                CenterTab::Video(_) => (FILM_TITLE.to_string(), None),
            };
            Some(ui::menu_row(("tab-list", i), name, note.map(SharedString::from), i == self.tab, true).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.tab_list_open = false;
                this.select_tab(i, window, cx);
                cx.notify();
            })))
        });
        let rows: Vec<_> = rows.collect();
        ui::menu("tab-list-menu", 280.).on_mouse_down_out(cx.listener(Self::press_beside_menu)).children(rows).into_any_element()
    }

    /// Read a Claude or Codex session as a chat, or see its own terminal.
    fn view_control(&self, session: &Session, cx: &mut Context<Self>) -> AnyElement {
        let view = self.session_view(session);
        let (chat_id, term_id) = (session.id.clone(), session.id.clone());
        ui::segmented()
            .flex_none()
            .child(ui::segment("view-chat", view == SessionView::Chat, "Chat").h(theme::sz(24.)).px_2p5().on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.set_session_view(&chat_id, SessionView::Chat, window, cx)
            })))
            .child(ui::segment("view-terminal", view == SessionView::Terminal, "Terminal").h(theme::sz(24.)).px_2p5().on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.set_session_view(&term_id, SessionView::Terminal, window, cx)
            })))
            .into_any_element()
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_projects = !self.state.projects.is_empty();
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(theme::sz(16.))
            .child(
                backdrop::glass_strong(theme::sz(RADIUS))
                    .when(theme::is_light(), |d| d.shadow_md())
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .w_full()
                    .max_w(theme::sz(460.))
                    .p(theme::sz(24.))
                    .child(
                        div()
                            .text_size(theme::sz(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(if has_projects { "No open sessions" } else { "Welcome to Glasscode" }),
                    )
                    .child(div().text_color(theme::card_soft_text()).child(if has_projects {
                        "Start a session on any project. New sessions open Claude with your default account."
                    } else {
                        "Add a git repository. Each session gets its own worktree, agent and account."
                    }))
                    .child(if has_projects {
                        ui::primary_button("empty-new", "New session").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_new_session(None, None, window, cx)))
                    } else {
                        ui::primary_button("empty-add", "Add project…").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.prompt_add_project(window, cx)))
                    }),
            )
            .into_any_element()
    }

    /// The session's column: its header, then the chat, the terminal, or the way to resume it.
    fn render_session(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut top = vec![self.render_session_header(&session, cx)];
        if session.lineage.len() > 1 {
            top.push(
                div()
                    .px(theme::sz(14.))
                    .py(theme::sz(6.))
                    .border_b_1()
                    .border_color(theme::border())
                    .text_size(theme::sz(11.5))
                    .text_color(theme::card_soft_text())
                    .child(format!("Session history: {}", session.lineage.join("  →  ")))
                    .into_any_element(),
            );
        }
        // One strip at a time.
        top.extend(self.catch_up_strip(&session.id, cx).or_else(|| self.film_strip(&session.id, cx)));
        let column = || backdrop::glass_strong(theme::sz(RADIUS)).when(theme::is_light(), |d| d.shadow_md()).flex().flex_col().flex_1().min_h_0();
        // A new worktree's setup script: its question or its run in place of the agent, or a line.
        if let Some(setup) = self.render_setup(&session, &mut top, cx) {
            return setup;
        }
        if !self.terminals.contains_key(&session.id) && session.worktree.is_dir() {
            // A restored session that has not been resumed yet, or (a debug switch) one whose
            // agent may not start.
            let id = session.id.clone();
            let refused = !crate::workspace::may_start(session.agent, crate::workspace::no_agents());
            return column()
                .children(top)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .p(theme::sz(16.))
                        .text_center()
                        .child(div().text_size(theme::sz(16.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child(session.title.clone()))
                        .child(div().text_color(theme::card_soft_text()).child(match &session.agent_session_id {
                            Some(conversation) => format!(
                                "Saved {} conversation {}. Resume it with the same account.",
                                session.agent.name(),
                                &conversation[..8.min(conversation.len())]
                            ),
                            None => format!("{} session in {}", session.agent.name(), session.branch),
                        }))
                        .when(refused, |d| {
                            d.child(div().text_color(theme::text()).child(format!(
                                "{} does not start in this test copy: GLASSCODE_DEBUG_NO_AGENTS is set.",
                                session.agent.name()
                            )))
                        })
                        .when(!refused, |d| {
                            d.child(ui::primary_button("resume", "Resume session").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.restart_session(&id, window, cx))))
                        }),
                )
                .into_any_element();
        }
        let terminal = self.terminals.get(&session.id).cloned();
        let exited = terminal
            .as_ref()
            .and_then(|t| t.read(cx).exit_code)
            .map(|code| code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into()));
        let ended = exited.map(|code| {
            let (restart_id, close_id) = (session.id.clone(), session.id.clone());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .px(theme::sz(14.))
                .py(theme::sz(8.))
                .border_t_1()
                .border_color(theme::border())
                .child(div().flex_1().min_w(theme::sz(120.)).text_color(theme::card_soft_text()).child(format!("{} exited ({code}).", session.agent.name())))
                .child(ui::primary_button("restart", "Resume").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.restart_session(&restart_id, window, cx))))
                .child(ui::button("close-ended", "Close tab").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.close_session(&close_id, window, cx))))
                .into_any_element()
        });
        // Claude and Codex read as a chat, or show their terminal (the Chat and Terminal control).
        if self.session_view(&session) == SessionView::Chat {
            let top = div().flex().flex_col().flex_none().children(top).into_any_element();
            return self.render_chat(&session, top, ended, window, cx);
        }
        // The terminal keeps its own opaque ground, inside the column with a margin.
        let asks: Vec<AnyElement> = self.control.pending_for(&session.id).into_iter().map(|a| crate::today_ui::render_approval(a, true, self.control.expanded.contains(&a.id), cx)).collect();
        column()
            .children(top)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(theme::sz(80.))
                    .m(theme::sz(8.))
                    .p(theme::sz(6.))
                    .rounded(theme::sz(10.))
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::c(theme::term().background))
                    .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().when_some(terminal, |d, t| d.child(t))),
            )
            // In the Terminal view, what the agent asks Glasscode to do shows under it, in at most
            // half the column: in a small window the terminal keeps its room.
            .when(!asks.is_empty(), |d| {
                d.child(div().id("terminal-asks").flex().flex_none().flex_col().gap_2().max_h(gpui::relative(0.5)).overflow_y_scroll().px(theme::sz(8.)).pb(theme::sz(8.)).children(asks))
            })
            .children(ended)
            .into_any_element()
    }

    /// The column's short header: the agent, the project and branch, the account (its menu), the
    /// state, the ticket and review tags; then Browser, Hand off and "⋯" at the right end. It is one
    /// row: `centre_head::session_fit` says what of it shows, and the path takes what is left.
    fn render_session_header(&self, session: &Session, cx: &mut Context<Self>) -> AnyElement {
        let project = self.state.project(&session.project_id).map(|p| p.name.clone()).unwrap_or_default();
        let place = format!("{project} / {}", session.branch);
        let account = session.account_id.as_deref().and_then(|id| self.state.account(id)).map(|account| (account.label.clone(), account.display()));
        let status = self.activity.get(&session.id).map(|status| match status {
            AgentActivity::Working => (theme::added(), "working"),
            AgentActivity::NeedsInput => (theme::attention(), "needs your input"),
            AgentActivity::Idle => (theme::border_strong(), "idle"),
        });
        // Messages queued for it (M31), and until when they wait.
        let waits = self.ci_fix.deliveries.header(&session.id);
        let ticket = self.ticket_for_session(session).map(|t| (t.identifier.clone(), t.status.name.clone()));
        // The session's tab in the Glasscode Browser, brought to the front for the person.
        let browser = self.browser.session_tabs.contains_key(&session.id);
        let width = centre_head::column(self.centre_width());
        let fit = centre_head::session_fit(
            width,
            &SessionHead {
                place: &place,
                account: account.as_ref().map(|(name, plan)| (name.as_str(), plan.as_str())),
                state: status.map(|(_, word)| word),
                waits: waits.as_deref(),
                ticket: ticket.as_ref().map(|(id, status)| (id.as_str(), status.as_str())),
                review: session.review.is_some(),
                browser,
            },
        );
        let menu = (self.menu_open && account.is_some()).then(|| self.render_account_menu(session, cx));
        let more = self.session_more.then(|| self.render_session_more(session, fit.folded, cx));
        let other = session.agent.other();
        let (browser_id, folded) = (session.id.clone(), fit.folded);
        let actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(if fit.words { 4. } else { 2. }))
            .when(browser && !folded, |d| d.child(header_button("session-browser", icons::OPEN_OUTSIDE, "Browser", fit.words).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_session_tab(&browser_id, cx)))))
            .when(!folded, |d| d.child(header_button("handoff", icons::HANDOFF, "Hand off…", fit.words).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_handoff(Some(other), None, window, cx)))))
            .child(
                ui::below(
                    header_button("session-more", icons::MORE, "More", false).when(self.session_more, |d| d.bg(theme::tint())).on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                        this.session_more = this.menu_opens(menus::MORE, click);
                        cx.notify();
                    })),
                    more,
                    ui::MenuPlace { right: true, up: false },
                )
                .flex_none(),
            );
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(10.))
            .h(theme::sz(42.))
            .px(theme::sz(if folded { 12. } else { 14. }))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .flex_shrink(1.)
                    .min_w_0()
                    .items_center()
                    .gap(theme::sz(8.))
                    .child(div().flex_none().child(icons::brand(icons::agent_brand(session.agent), 16.)))
                    .child(centre_head::path("session-place", place)),
            )
            .when_some(account, |d, (name, plan)| {
                d.child(
                    ui::below(
                        div()
                            .id("account-menu")
                            .flex()
                            .items_center()
                            .gap(theme::sz(4.))
                            .max_w(theme::sz(fit.account()))
                            .h(theme::sz(24.))
                            .px(theme::sz(6.))
                            .rounded(theme::sz(6.))
                            .text_size(theme::sz(12.5))
                            .text_color(theme::text_soft())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::tint()).text_color(theme::text()))
                            .active(|s| s.bg(theme::selected()))
                            .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                                this.menu_open = this.menu_opens(menus::ACCOUNT, click);
                                cx.notify();
                            }))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(if fit.plan { plan } else { name }))
                            .child(icons::icon(icons::CHEVRON_DOWN, theme::sz(11.), theme::sz(11.), theme::card_soft_text())),
                        menu,
                        ui::MenuPlace::default(),
                    )
                    .flex_none(),
                )
            })
            .when_some(status.filter(|_| fit.state), |d, (color, word)| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(theme::sz(6.))
                        .whitespace_nowrap()
                        .text_size(theme::sz(12.))
                        .text_color(theme::card_soft_text())
                        .child(ui::dot(color))
                        .child(word),
                )
            })
            .when_some(waits.filter(|_| fit.waits), |d, waits| {
                d.child(div().flex_none().whitespace_nowrap().text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(waits))
            })
            // The Linear ticket this session works on: opens it on the Board.
            .when_some(ticket, |d, (id, status)| {
                let key = crate::tickets_ui::Key::Ticket(id.clone());
                d.child(
                    div()
                        .id("session-ticket")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .h(theme::sz(24.))
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::border_strong())
                        .whitespace_nowrap()
                        .text_size(theme::sz(12.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::tint()))
                        .active(|s| s.bg(theme::selected()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_ticket(key.clone(), cx)))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child(id))
                        .map(|d| if fit.ticket_status { d.child(div().text_color(theme::card_soft_text()).child(status)) } else { d.tooltip(ui::tip(status)) }),
                )
            })
            .when(session.review.is_some(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded(theme::sz(5.))
                        .bg(theme::tag_bg())
                        .text_size(theme::sz(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_soft())
                        .child("Review"),
                )
            })
            .child(actions.ml_auto())
            // The menus hang from the header and keep inside its width: in a narrow centre one
            // that reached over the left sidebar did not get the clicks on that part.
            .into_any_element()
    }

    /// The header's ⋯ menu: what is done with a session less often, and first the header's buttons
    /// where they have no room in it (`folded`).
    fn render_session_more(&self, session: &Session, folded: bool, cx: &mut Context<Self>) -> AnyElement {
        let item = |id: &'static str, label: String| ui::menu_row(id, label, None, false, true);
        let (move_id, close_id, browser_id, other) = (session.id.clone(), session.id.clone(), session.id.clone(), session.agent.other());
        let (film_project, film_worktree, film_id) = (session.project_id.clone(), session.worktree.clone(), session.id.clone());
        let conversation = session.agent_session_id.clone();
        ui::menu("session-more-menu", 240.)
                .on_mouse_down_out(cx.listener(Self::press_beside_menu))
                .when(folded && self.browser.session_tabs.contains_key(&session.id), |d| {
                    d.child(item("more-browser", "Browser".to_string()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.session_more = false;
                        this.show_session_tab(&browser_id, cx)
                    })))
                })
                .when(folded, |d| {
                    d.child(item("more-handoff", "Hand off…".to_string()).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.session_more = false;
                        this.open_handoff(Some(other), None, window, cx)
                    })))
                })
                .when(self.server.connected(), |d| {
                    d.child(item("more-move", format!("⇡ Move to {}", self.server.name())).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.session_more = false;
                        this.move_one(crate::switch_ui::Direction::ToServer, move_id.clone(), cx)
                    })))
                })
                .child(item("more-editor", format!("Open in {}", self.preferred_editor().map(|(name, _)| name).unwrap_or(crate::platform::file_manager()))).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.session_more = false;
                    this.open_in_editor(None, cx)
                })))
                .child(item("more-film", "Show me how…".to_string()).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.session_more = false;
                    this.open_film_tab(film_project.clone(), film_worktree.clone(), Some(film_id.clone()), window, cx)
                })))
                .when_some(conversation, |d, id| {
                    let label = format!("Copy conversation id ({})", &id[..8.min(id.len())]);
                    d.child(item("more-copy-id", label).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.session_more = false;
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(id.clone()));
                        this.show_toast("Conversation id copied".to_string(), cx);
                    })))
                })
                .child(ui::menu_line())
                .child(item("more-close", "Close session…".to_string()).text_color(theme::removed()).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.session_more = false;
                    this.close_session(&close_id, window, cx)
                })))
        .into_any_element()
    }

    fn render_account_menu(&self, session: &Session, cx: &mut Context<Self>) -> AnyElement {
        let mut items: Vec<AnyElement> = Vec::new();
        for agent in [AgentKind::Claude, AgentKind::Codex] {
            items.push(ui::menu_title(format!("{} accounts", agent.name())).into_any_element());
            let accounts: Vec<_> = self.state.accounts_for(agent).cloned().collect();
            if accounts.is_empty() {
                items.push(ui::menu_row(("menu-none", agent as usize), "None yet", None, false, false).into_any_element());
            }
            for account in accounts {
                let current = session.account_id.as_deref() == Some(account.id.as_str());
                let same_agent = agent == session.agent;
                // The tick says which one it is now.
                let does = match (current, same_agent) {
                    (true, _) => None,
                    (_, true) => Some("Switch".to_string()),
                    _ => Some("Hand off".to_string()),
                };
                let note = account.plan.clone().filter(|plan| !plan.is_empty()).into_iter().chain(does).collect::<Vec<_>>().join(" · ");
                let account_id = account.id.clone();
                items.push(
                    ui::menu_row(SharedString::from(format!("menu-{}", account.id)), account.label.clone(), (!note.is_empty()).then(|| note.into()), current, true)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.menu_open = false;
                            if current {
                                cx.notify();
                            } else if same_agent {
                                this.switch_account(&account_id, window, cx);
                            } else {
                                this.open_handoff(Some(agent), Some(account_id.clone()), window, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
        }
        items.push(ui::menu_line().into_any_element());
        items.push(
            ui::menu_row("menu-manage", "Manage accounts…", None, false, true)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.menu_open = false;
                    this.open_accounts(window, cx)
                }))
                .into_any_element(),
        );
        ui::menu("account-menu-popover", 320.).on_mouse_down_out(cx.listener(Self::press_beside_menu)).children(items).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn session(id: &str, project: &str, worktree: &str) -> Session {
        Session {
            id: id.into(),
            project_id: project.into(),
            worktree: PathBuf::from(worktree),
            branch: "main".into(),
            title: format!("title {id}"),
            agent: AgentKind::Shell,
            account_id: None,
            agent_session_id: None,
            transcript_path: None,
            lineage: Vec::new(),
            initial_prompt: None,
            team_task: None,
            review: None,
            film: None,
            model: None,
            mode: None,
            created_at: 0,
        }
    }

    fn tab(id: &str) -> CenterTab {
        CenterTab::Session(id.into())
    }

    fn file(path: &str) -> CenterTab {
        CenterTab::File(PathBuf::from(path))
    }

    /// Sessions in other worktrees and other projects get no tab, also those that share a folder
    /// name with this worktree in another project.
    #[test]
    fn a_worktree_with_one_session_has_one_tab() {
        let sessions = [session("a", "p", "/w/app"), session("b", "p", "/w/app-login"), session("c", "q", "/w/app")];
        assert_eq!(tab_list(&sessions, &sessions[0], &[]), vec![tab("a")]);
        assert_eq!(front_tab(&tab_list(&sessions, &sessions[0], &[]), None, "a"), 0);
    }

    #[test]
    fn a_worktree_with_four_sessions_has_four_tabs_in_order() {
        let sessions = [
            session("a", "p", "/w/app"),
            session("x", "p", "/w/other"),
            session("b", "p", "/w/app"),
            session("c", "p", "/w/app"),
            session("d", "p", "/w/app"),
        ];
        let tabs = tab_list(&sessions, &sessions[3], &[]);
        assert_eq!(tabs, vec![tab("a"), tab("b"), tab("c"), tab("d")]);
        assert_eq!(front_tab(&tabs, None, "c"), 2);
        // A session that closed elsewhere leaves the strip the next time it is made.
        let left = [sessions[0].clone(), sessions[2].clone(), sessions[4].clone()];
        assert_eq!(tab_list(&left, &left[0], &tabs), vec![tab("a"), tab("b"), tab("d")]);
    }

    /// Show me how is a tab as a file is: it stays in front while it is open, its neighbour takes
    /// the front when it closes, and while it is in front there is no Chat and Terminal control.
    #[test]
    fn a_film_tab_is_listed_selected_and_closed_like_a_file_tab() {
        let film = CenterTab::Video(PathBuf::from("/w/app"));
        let sessions = [session("a", "p", "/w/app"), session("b", "p", "/w/app")];
        let tabs = tab_list(&sessions, &sessions[0], &[film.clone(), file("/w/app/src/main.rs")]);
        assert_eq!(tabs, vec![tab("a"), tab("b"), film.clone(), file("/w/app/src/main.rs")]);
        assert_eq!(front_tab(&tabs, Some(&film), "a"), 2);
        assert_eq!((neighbour(&tabs, 2), neighbour(&tabs, 3)), (Some(&file("/w/app/src/main.rs")), Some(&film)));
        // Closed: the session on screen is in front again.
        assert_eq!(front_tab(&tab_list(&sessions, &sessions[0], &[]), Some(&film), "a"), 0);
        assert!(!shows_a_session(Some(&film)) && !shows_a_session(Some(&file("/w/app/src/main.rs"))) && shows_a_session(Some(&tab("a"))));
    }

    /// File tabs (U13) stay after the session tabs, and stay in front while open.
    #[test]
    fn file_tabs_are_kept_after_the_sessions() {
        let sessions = [session("a", "p", "/w/app"), session("b", "p", "/w/app")];
        let open = [tab("old"), file("/w/app/src/main.rs"), file("/w/app/README.md")];
        let tabs = tab_list(&sessions, &sessions[1], &open);
        assert_eq!(tabs, vec![tab("a"), tab("b"), file("/w/app/src/main.rs"), file("/w/app/README.md")]);
        assert_eq!(front_tab(&tabs, Some(&file("/w/app/README.md")), "b"), 3, "the file stays in front");
        assert_eq!(front_tab(&tabs, Some(&file("/w/app/gone.rs")), "b"), 1, "a closed file gives way to the session");
        assert_eq!(front_tab(&tabs, Some(&tab("a")), "b"), 1, "a session tab follows the active session");
    }

    #[test]
    fn closing_a_tab_brings_its_neighbour_to_the_front() {
        let tabs = vec![tab("a"), tab("b"), tab("c"), file("/w/app/x.rs")];
        assert_eq!(neighbour(&tabs, 1), Some(&tab("c")), "the next one");
        assert_eq!(neighbour(&tabs, 0), Some(&tab("b")));
        assert_eq!(neighbour(&tabs, 2), Some(&file("/w/app/x.rs")), "a file tab is a neighbour too");
        assert_eq!(neighbour(&tabs, 3), Some(&tab("c")), "the last one: the one before");
        assert_eq!(neighbour(&[tab("a")], 0), None, "the only tab");
        assert_eq!(neighbour(&tabs, 9), None);
        // Between file tabs: the next file, else the one before.
        let tabs = vec![tab("a"), file("/w/app/x.rs"), file("/w/app/y.rs"), file("/w/app/z.rs")];
        assert_eq!(neighbour(&tabs, 2), Some(&file("/w/app/z.rs")));
        assert_eq!(neighbour(&tabs, 3), Some(&file("/w/app/y.rs")));
    }

    /// The tab model with the files of `file_view`: the files of each worktree in its own strip;
    /// the same file again selects its tab; closing the file in front brings its neighbour.
    #[test]
    fn file_tabs_open_select_and_close_in_their_worktree() {
        use crate::file_view::FileTabs;
        let sessions = [session("a", "p", "/w/app"), session("b", "p", "/w/app"), session("c", "p", "/w/app-login")];
        let (app, login) = (std::path::Path::new("/w/app"), std::path::Path::new("/w/app-login"));
        let strip = |files: &mut FileTabs, active: &Session| {
            let open: Vec<CenterTab> = files.paths_in(&active.worktree).into_iter().map(CenterTab::File).collect();
            let tabs = tab_list(&sessions, active, &open);
            let front = files.front(&active.id, None).map(CenterTab::File);
            let index = front_tab(&tabs, front.as_ref(), &active.id);
            (tabs, index)
        };
        let mut files = FileTabs::default();
        let (main_rs, _) = files.open(app, "src/main.rs");
        let (readme, _) = files.open(app, "README.md");
        files.open(login, "src/login.rs");
        files.bring_to_front(readme.clone(), "b");
        let (tabs, index) = strip(&mut files, &sessions[1]);
        assert_eq!(tabs, vec![tab("a"), tab("b"), CenterTab::File(main_rs.clone()), CenterTab::File(readme.clone())]);
        assert_eq!(index, 3, "the file opened last is in front");
        // The same file again: no second tab, and it comes to the front.
        assert_eq!(files.open(app, "src/main.rs"), (main_rs.clone(), false));
        files.bring_to_front(main_rs.clone(), "b");
        assert_eq!(strip(&mut files, &sessions[1]).1, 2);
        // The file in front closes: its neighbour (the one before, as it was last) comes forward.
        files.bring_to_front(readme.clone(), "b");
        let (tabs, _) = strip(&mut files, &sessions[1]);
        let next = neighbour(&tabs, 3).cloned();
        assert_eq!(next, Some(CenterTab::File(main_rs.clone())));
        files.close(&readme);
        files.bring_to_front(main_rs.clone(), "b");
        let (tabs, index) = strip(&mut files, &sessions[1]);
        assert_eq!((tabs.len(), index), (3, 2));
        // Another worktree's strip has only its own file; back in this worktree, the files are
        // there, and the session that is on screen is in front.
        let (tabs, index) = strip(&mut files, &sessions[2]);
        assert_eq!(tabs, vec![tab("c"), file("/w/app-login/src/login.rs")]);
        assert_eq!(index, 0);
        let (tabs, index) = strip(&mut files, &sessions[1]);
        assert_eq!(tabs, vec![tab("a"), tab("b"), CenterTab::File(main_rs)]);
        assert_eq!(index, 1, "the session on screen, not the file of before");
    }
}
