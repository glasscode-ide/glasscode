//! What gives way in a small window. The centre keeps a width to work in; the side panels stand
//! beside it while there is room, and else each is closed, and lies over the centre's edge while it
//! is open: the "drawer", one at a time. The person's own choice of a wide window (`Layout`) is
//! neither used nor changed there, so it is as they left it when the window is wide again.
//!
//! Also where the manager's orb goes: it floats over the bottom right corner where that corner is
//! free, and sits in the status bar where it would lie on what the person works with.

use gpui::{AnyElement, Context, Div, MouseButton, MouseDownEvent, Pixels, Window, div, prelude::*, px};

use crate::center::Center;
use crate::shell::{INSET, RAIL, View};
use crate::theme;
use crate::workspace::{Side, Workspace};

// All widths here are logical, as at 100 %: the window's width divided by the text scale.

/// From this width of the window on, the panel stands beside the centre.
pub const RIGHT_BESIDE: f32 = 1020.;
pub const LEFT_BESIDE: f32 = 900.;
/// The widths of the panels that lie over the centre.
const RIGHT_OVER: f32 = 320.;
const LEFT_OVER: f32 = 300.;
/// What stays in view of the page beside a panel that lies over it.
const BESIDE_DRAWER: f32 = 56.;
/// The corners of a panel that lies over the centre, on the side of the page.
const DRAWER_RADIUS: f32 = 12.;

/// The width the centre keeps: 420, and 360 at 130 %.
pub fn centre_min(scale: f32) -> f32 {
    (420. - 200. * (scale - 1.)).clamp(360., 420.)
}

/// How a side panel shows, with its width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shows {
    #[default]
    Closed,
    /// It takes its width from the centre.
    Beside(f32),
    /// It lies over the centre's edge.
    Over(f32),
}

impl Shows {
    pub fn on_screen(self) -> bool {
        self != Shows::Closed
    }

    fn takes(self) -> f32 {
        if let Shows::Beside(width) = self { width } else { 0. }
    }
}

/// A panel of the view on screen: as the person left it in a wide window, and its narrowest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wants {
    pub open: bool,
    pub width: f32,
    pub min: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Panels {
    pub left: Shows,
    pub right: Shows,
    pub centre: f32,
}

/// The width of all but the rail and its frame, in a window `window` wide.
fn card(window: f32) -> f32 {
    (window - RAIL - INSET).max(0.)
}

/// What shows in a window `window` wide at `scale`. `left` and `right`: the panels the view has.
/// `drawer`: the one that is open over the centre, which counts only where it cannot stand beside it.
pub fn panels(window: f32, scale: f32, left: Option<Wants>, right: Option<Wants>, drawer: Option<Side>) -> Panels {
    let card = card(window);
    let stands = |wants: Option<Wants>, from: f32| wants.filter(|w| w.open && window >= from);
    let (l, r) = fit(card, centre_min(scale), stands(left, LEFT_BESIDE), stands(right, RIGHT_BESIDE));
    let shows = |wants: Option<Wants>, beside: Option<f32>, side: Side, from: f32, over: f32| match beside {
        Some(width) => Shows::Beside(width),
        None if wants.is_some() && window < from && drawer == Some(side) => Shows::Over(over.min(card - BESIDE_DRAWER)),
        None => Shows::Closed,
    };
    let left = shows(left, l, Side::Left, LEFT_BESIDE, LEFT_OVER);
    let right = shows(right, r, Side::Right, RIGHT_BESIDE, RIGHT_OVER);
    Panels { left, right, centre: card - left.takes() - right.takes() }
}

/// The widths of two panels beside a centre that keeps `centre`: the right one narrows first, then
/// the left one, each down to its narrowest.
fn fit(card: f32, centre: f32, left: Option<Wants>, right: Option<Wants>) -> (Option<f32>, Option<f32>) {
    let mut over = left.map_or(0., |l| l.width) + right.map_or(0., |r| r.width) + centre - card;
    let mut narrow = |panel: Option<Wants>| {
        panel.map(|p| {
            let cut = over.clamp(0., (p.width - p.min).max(0.));
            over -= cut;
            p.width - cut
        })
    };
    let right = narrow(right);
    let left = narrow(left);
    (left, right)
}

/// The widest an edge can be dragged to: the centre keeps its width. The left panel pushes the
/// right one down to its narrowest (`right`: that width, while it stands there); the right panel
/// stops at the left one (`left`: the width it shows at).
pub fn widest(side: Side, window: f32, scale: f32, left: f32, right: f32) -> f32 {
    let other = if side == Side::Left { right } else { left };
    card(window) - centre_min(scale) - other
}

/// What a page `room` wide leaves at the right of its column, which is in the middle, at most `most`
/// wide with its `margin`s.
fn column_free(room: f32, most: f32, margin: f32) -> f32 {
    (room - most).max(0.) / 2. + margin
}

/// Where the manager's orb is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbPlace {
    /// Over the bottom right corner; what is there keeps [`ORB_ROOM`] free.
    Floats,
    /// At the right end of the status bar.
    InBar,
}

/// The room a page or a panel leaves at its foot for the orb that floats there: the orb, its count
/// and the space under it.
pub const ORB_ROOM: f32 = 60.;
/// The room beside a row at the foot of a panel, for the orb at its right.
pub const ORB_BESIDE: f32 = 58.;

/// The orb floats while its corner is free of what the person works with: over a side panel, which
/// leaves it room, and on a page of a window that is not small. A session's terminal, its message
/// box or its file reaches into the corner, and so does a page of a small window: there the orb is
/// in the status bar, where it is over nothing. `reads`: a ticket is open over the Board's edge.
/// `free`: what a page whose column is in its middle leaves at the right of it, where the orb must fit
/// beside the column's controls (Pull requests, Usage and Settings).
pub fn orb_place(window: f32, view: View, right_beside: bool, reads: bool, free: Option<f32>) -> OrbPlace {
    match view {
        _ if window < RIGHT_BESIDE || reads => OrbPlace::InBar,
        _ if free.is_some_and(|free| free < ORB_BESIDE) => OrbPlace::InBar,
        View::Sessions if !right_beside => OrbPlace::InBar,
        _ => OrbPlace::Floats,
    }
}

/// Whether what the manager says opens over the page by itself. It does beside the orb that floats: its
/// corner is free. With the orb in the status bar the words would lie on what the person works with:
/// there the orb's count tells of them, and a press of it shows them. A walk (`walks`) speaks in both,
/// as the person asked for it and it changes the page by itself: without its words nobody knows why.
pub fn words_open_themselves(orb: OrbPlace, walks: bool) -> bool {
    orb == OrbPlace::Floats || walks
}

/// What a press of the orb opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbOpens {
    /// What the manager said, hanging from the orb.
    Words,
    /// The chat over the window (on Today: its tab).
    Chat,
}

/// `unread`: it said something that the person has not read. Where the words are on the screen by
/// themselves, and where there are none, the press opens the chat.
pub fn orb_opens(orb: OrbPlace, walks: bool, unread: bool) -> OrbOpens {
    if unread && !words_open_themselves(orb, walks) { OrbOpens::Words } else { OrbOpens::Chat }
}

/// The size of the first window: `wanted`, no larger than the work area of its screen (a small
/// laptop has less), and no smaller than the smallest the window gets.
pub fn start_size(wanted: (f32, f32), work: Option<(f32, f32)>, smallest: (f32, f32)) -> (f32, f32) {
    let (width, height) = work.unwrap_or(wanted);
    (wanted.0.min(width).max(smallest.0), wanted.1.min(height).max(smallest.1))
}

impl Workspace {
    /// The width of the window, as at 100 %.
    pub(crate) fn window_logical(&self) -> f32 {
        self.window_width / theme::scale() + RAIL + INSET
    }

    /// The left sidebar shows in every view but Settings (it has its own list) and the first run.
    pub(crate) fn view_has_left(&self) -> bool {
        !matches!(self.view, View::Settings | View::FirstRun)
    }

    /// The view has a right panel to show: the session's, or Today's (the manager, Inbox and
    /// Activity). With no session there is nothing in the session's. The ticket being read on the
    /// Board is a panel over the Board (`tickets_view.rs`), not this one: it takes no width from the
    /// page, and nothing of the window moves when it opens.
    pub(crate) fn view_has_right(&self) -> bool {
        match self.view {
            View::Today => true,
            View::Sessions => matches!(self.center, Center::Server(_)) || self.active_session().is_some(),
            _ => false,
        }
    }

    /// How the side panels show now, and the width of the centre.
    pub(crate) fn panels(&self) -> Panels {
        let wants = |side: Side, open: bool| Wants { open, width: self.saved_width(side), min: crate::sessions_ui::edge_limits(side).0 };
        let left = self.view_has_left().then(|| wants(Side::Left, !self.state.layout.left_hidden));
        let right = self.view_has_right().then(|| wants(Side::Right, self.show_right));
        panels(self.window_logical(), theme::scale(), left, right, self.drawer)
    }

    fn side_now(&self, side: Side) -> Shows {
        let panels = self.panels();
        if side == Side::Left { panels.left } else { panels.right }
    }

    /// The panel is on the screen, beside the centre or over it.
    pub(crate) fn side_shows(&self, side: Side) -> bool {
        self.side_now(side).on_screen()
    }

    /// The window is too small for the panel to stand beside the centre.
    pub(crate) fn side_lies_over(&self, side: Side) -> bool {
        self.window_logical() < if side == Side::Left { LEFT_BESIDE } else { RIGHT_BESIDE }
    }

    /// The width a panel shows at, in pixels on the screen. One that does not show has the width it
    /// was left at. Scaled already: `px(self.sidebar_width())`, never `sz`.
    pub(crate) fn shown_width(&self, side: Side) -> f32 {
        let shown = match if side == Side::Tickets { Shows::Closed } else { self.side_now(side) } {
            Shows::Beside(width) | Shows::Over(width) => width,
            Shows::Closed => self.saved_width(side),
        };
        shown * theme::scale()
    }

    /// Show or close a panel: over the centre in a small window, and else beside it, for as long as
    /// the app runs (`set_hidden` keeps it).
    pub(crate) fn show_side(&mut self, side: Side, show: bool) {
        if side != Side::Tickets && self.side_lies_over(side) {
            if show {
                self.close_menus();
                self.popover = None;
                self.drawer = Some(side);
                self.drawer_fades = false;
            } else if self.drawer == Some(side) {
                self.drawer = None;
            }
            return;
        }
        match side {
            Side::Left => self.state.layout.left_hidden = !show,
            Side::Right | Side::Tickets => self.show_right = show,
        }
    }

    /// Hide or show a sidebar (the right panel and the Board's reader are one), and keep it so. In a
    /// small window there is nothing to keep: what the person chose for a wide one stays.
    pub(crate) fn set_hidden(&mut self, side: Side, hidden: bool) {
        self.show_side(side, !hidden);
        if side != Side::Left && !self.side_lies_over(side) {
            self.state.layout.right_hidden = hidden;
        }
    }

    pub fn toggle_left(&mut self, cx: &mut Context<Self>) {
        if self.view_has_left() {
            self.toggle_side(Side::Left, false, cx);
        }
    }

    pub fn toggle_right(&mut self, cx: &mut Context<Self>) {
        if self.view_has_right() {
            self.toggle_side(Side::Right, false, cx);
        }
    }

    /// The panel's button (`by_pointer`: a panel over the centre fades in then) or its key.
    pub(crate) fn toggle_side(&mut self, side: Side, by_pointer: bool, cx: &mut Context<Self>) {
        self.set_hidden(side, self.side_shows(side));
        self.drawer_fades = by_pointer;
        self.save();
        cx.notify();
    }

    /// Close the panel that lies over the centre. Whether one did. What the person opens from it or
    /// beside it (a page, a session, a file, a popover) calls it, or they would not see it come. A
    /// dialog and Jump lie over the panel too, and leave it as it is.
    pub(crate) fn close_drawer(&mut self) -> bool {
        self.drawer.take().is_some()
    }

    /// Before a frame: no panel lies over the centre where it can stand beside it, or in a view that
    /// has none. The keyboard that was in a panel that closed goes back to the page.
    pub(crate) fn drawer_settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stands = self.drawer.is_some_and(|side| !self.side_lies_over(side));
        if stands || self.drawer.is_some_and(|side| !self.side_shows(side)) {
            self.drawer = None;
        }
        if self.drawer.is_none() && !stands && self.modal.is_none() && self.palette.is_none() && self.drawer_focus.contains_focused(window, cx) {
            self.keyboard_back(window, cx);
        }
    }

    /// The box of a side panel, at the width it shows at.
    pub(crate) fn side_frame(&self, side: Side) -> Div {
        let left = side == Side::Left;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.shown_width(side)))
            .h_full()
            .bg(theme::panel())
            .border_color(theme::border())
            .map(|d| if left { d.border_r_1() } else { d.border_l_1() })
            .when(matches!(self.side_now(side), Shows::Over(_)), |d| {
                let d = d.border_color(theme::border_strong()).shadow_lg();
                if left { d.rounded_r(theme::sz(DRAWER_RADIUS)) } else { d.rounded_l(theme::sz(DRAWER_RADIUS)) }
            })
    }

    /// The panel that lies over the centre, and under it a layer over the page: a press there closes
    /// the panel and does nothing else.
    pub(crate) fn render_drawer(&self, side: Side, panel: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let away = |this: &mut Self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
            this.close_drawer();
            this.keyboard_back(window, cx);
            cx.stop_propagation();
            cx.notify();
        };
        let mut ground = theme::overlay();
        ground.a *= 0.55;
        let ground = div().size_full().bg(ground);
        let panel = div().absolute().top_0().bottom_0().map(|d| if side == Side::Left { d.left_0() } else { d.right_0() }).occlude().track_focus(&self.drawer_focus).child(panel);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .id("panel-away")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(away))
                    .on_mouse_down(MouseButton::Right, cx.listener(away))
                    .map(|d| if self.drawer_fades { d.child(crate::motion::fade_in("panel-away-in", ground)) } else { d.child(ground) }),
            )
            .map(|d| if self.drawer_fades { d.child(crate::motion::fade_in(("panel-over", side as usize), panel)) } else { d.child(panel) })
            .into_any_element()
    }

    // ----- the orb's corner --------------------------------------------------------------------

    pub(crate) fn orb_place(&self) -> OrbPlace {
        let beside = matches!(self.side_now(Side::Right), Shows::Beside(_));
        let centre = self.panels().centre;
        let free = match self.view {
            View::PullRequests => Some(column_free(centre, crate::prs_view::MAX_WIDTH, crate::prs_view::MARGIN)),
            View::Usage => Some(column_free(centre, crate::usage_fit::MAX_WIDTH, crate::usage_fit::MARGIN)),
            View::Settings => Some(column_free(self.settings_room(), crate::settings_ui::MAX_WIDTH, crate::settings_ui::MARGIN)),
            _ => None,
        };
        orb_place(self.window_logical(), self.view, beside, self.view == View::Board && self.tickets.selected.is_some(), free)
    }

    pub(crate) fn orb_floats(&self) -> bool {
        self.orb_shows() && self.orb_place() == OrbPlace::Floats
    }

    pub(crate) fn orb_in_bar(&self) -> bool {
        self.orb_shows() && self.orb_place() == OrbPlace::InBar
    }

    /// The space at the foot of a page or a panel that reaches into the orb's corner: `usual`, and
    /// enough for its last line to be scrolled out from under the orb.
    pub(crate) fn foot(&self, usual: f32) -> Pixels {
        theme::sz(if self.orb_floats() { usual.max(ORB_ROOM) } else { usual })
    }

    /// The space at the right of a row that stays at the foot of the right panel.
    pub(crate) fn beside_orb(&self, usual: f32) -> Pixels {
        theme::sz(if self.orb_floats() { usual.max(ORB_BESIDE) } else { usual })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scales of `Appearance.scale`, and the window's smallest width on the screen (main.rs).
    const SCALES: [f32; 4] = [0.9, 1., 1.15, 1.3];
    const NARROWEST: f32 = 900.;

    fn wants(width: f32, min: f32, open: bool) -> Option<Wants> {
        Some(Wants { open, width, min })
    }

    fn left() -> Option<Wants> {
        wants(300., 220., true)
    }

    fn right() -> Option<Wants> {
        wants(420., 300., true)
    }

    #[test]
    fn the_panels_give_way_to_the_centre() {
        let at = |window: f32, scale: f32| panels(window / scale, scale, left(), right(), None);
        assert_eq!(at(1440., 1.), Panels { left: Shows::Beside(300.), right: Shows::Beside(420.), centre: 658. }, "a wide window: as the person left them");
        // The right one narrows first, then the left one.
        assert_eq!(at(1100., 1.), Panels { left: Shows::Beside(300.), right: Shows::Beside(318.), centre: 420. });
        assert_eq!(at(1020., 1.), Panels { left: Shows::Beside(238.), right: Shows::Beside(300.), centre: 420. });
        // Then the right one closes, and the left one stands as it was.
        assert_eq!(at(1000., 1.), Panels { left: Shows::Beside(300.), right: Shows::Closed, centre: 638. });
        assert_eq!(at(900., 1.), Panels { left: Shows::Beside(300.), right: Shows::Closed, centre: 538. });
        // 900 px at 130 % is 692: the centre has all of it.
        let small = at(900., 1.3);
        assert_eq!((small.left, small.right), (Shows::Closed, Shows::Closed));
        assert!((small.centre - 630.3).abs() < 0.1, "{small:?}");
        // 1440 px at 130 % is 1107: both stand, and the centre has its 360.
        assert!((at(1440., 1.3).centre - 360.).abs() < 0.1);
    }

    /// At any size the window can have, at each scale and with the panels at any width a drag
    /// leaves, the centre keeps its width and all of it is in the window.
    #[test]
    fn the_centre_never_goes_under_its_width() {
        let (left_min, left_max) = crate::sessions_ui::edge_limits(Side::Left);
        let (right_min, right_max) = crate::sessions_ui::edge_limits(Side::Right);
        for scale in SCALES {
            for window in (NARROWEST as usize..=2600).step_by(7).map(|w| w as f32 / scale) {
                for (l, r) in [(left_min, right_min), (300., 420.), (left_max, right_max)] {
                    for (left_open, right_open) in [(true, true), (true, false), (false, true), (false, false)] {
                        for drawer in [None, Some(Side::Left), Some(Side::Right)] {
                            let got = panels(window, scale, wants(l, left_min, left_open), wants(r, right_min, right_open), drawer);
                            assert!(got.centre >= centre_min(scale) - 0.01, "{got:?} in {window} at {scale}");
                            assert!((got.centre + got.left.takes() + got.right.takes() - card(window)).abs() < 0.01);
                            assert!(!matches!((got.left, got.right), (Shows::Over(_), Shows::Over(_))), "one at a time");
                            for (shows, narrowest) in [(got.left, left_min), (got.right, right_min)] {
                                if let Shows::Beside(width) = shows {
                                    assert!(width >= narrowest - 0.01, "never under its narrowest: {got:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!((centre_min(0.9), centre_min(1.), centre_min(1.15)), (420., 420., 390.));
        assert!((centre_min(1.3) - 360.).abs() < 0.01);
    }

    /// What the person chose for a wide window has no say in a small one, and the other way round.
    #[test]
    fn a_small_window_has_its_own_open_panel() {
        let small = |drawer| panels(1000., 1., left(), right(), drawer);
        assert_eq!(small(None).right, Shows::Closed, "open in a wide window, closed by itself here");
        assert_eq!(small(Some(Side::Right)).right, Shows::Over(320.));
        assert_eq!(small(Some(Side::Right)).centre, small(None).centre, "it takes no width");
        assert_eq!(panels(1000., 1., left(), wants(420., 300., false), Some(Side::Right)).right, Shows::Over(320.), "hidden in a wide window, and opened here");
        assert_eq!(small(Some(Side::Left)).left, Shows::Beside(300.), "the left one still stands at 1000");
        let smaller = |drawer| panels(692., 1.3, left(), right(), drawer);
        assert_eq!((smaller(Some(Side::Left)).left, smaller(Some(Side::Left)).right), (Shows::Over(300.), Shows::Closed));
        assert_eq!((smaller(Some(Side::Right)).left, smaller(Some(Side::Right)).right), (Shows::Closed, Shows::Over(320.)));
        // A drawer that was left open does not lie over a wide window.
        assert_eq!(panels(1440., 1., left(), wants(420., 300., false), Some(Side::Right)).right, Shows::Closed);
        // A view without a right panel (the Board, a workspace with no session) shows none.
        assert_eq!(panels(1000., 1., left(), None, Some(Side::Right)).right, Shows::Closed);
        assert_eq!(panels(1440., 1., left(), None, None).centre, 1078.);
    }

    #[test]
    fn a_drag_stops_where_the_centre_has_its_width() {
        // 1440: 1378 for all, 420 for the centre.
        assert_eq!(widest(Side::Left, 1440., 1., 300., 300.), 658., "it pushes the right one to its narrowest");
        assert_eq!(widest(Side::Left, 1440., 1., 300., 0.), 958., "no panel at the right");
        assert_eq!(widest(Side::Right, 1440., 1., 300., 300.), 658.);
        for (side, l, r) in [(Side::Left, 658., 300.), (Side::Right, 300., 658.)] {
            let got = panels(1440., 1., wants(l, 220., true), wants(r, 300., true), None);
            assert_eq!(got.centre, 420., "{side:?}");
            assert_eq!((got.left, got.right), (Shows::Beside(l), Shows::Beside(r)), "it shows at the width it was dragged to");
        }
    }

    #[test]
    fn the_orb_is_over_nothing_the_person_works_with() {
        use OrbPlace::*;
        let at = |window: f32, view: View, right: bool| orb_place(window, view, right, false, None);
        assert_eq!(at(1440., View::Sessions, true), Floats, "over the panel, which leaves it room");
        assert_eq!(at(1440., View::Sessions, false), InBar, "the terminal reaches into the corner");
        assert_eq!(at(1440., View::Settings, false), Floats);
        for view in [View::Sessions, View::Today, View::Board, View::PullRequests, View::Films, View::Usage, View::Settings] {
            assert_eq!((at(900., view, false), at(692., view, false)), (InBar, InBar), "{view:?} in a small window");
        }
        assert_eq!(orb_place(1440., View::Board, false, true, None), InBar, "a ticket is read there");
        // A page whose column is in its middle: the orb floats only beside it.
        let beside = |room: f32| orb_place(1440., View::Settings, false, false, Some(column_free(room, 800., 20.)));
        assert_eq!((beside(1100.), beside(876.), beside(875.), beside(700.)), (Floats, Floats, InBar, InBar));
    }

    /// What the manager says never opens by itself over a page of a small window: the orb is in the
    /// status bar, and a press of it shows the words once, then the chat.
    #[test]
    fn the_words_wait_for_a_press_where_the_orb_is_in_the_bar() {
        for view in [View::Sessions, View::Today, View::Board, View::PullRequests, View::Films, View::Usage, View::Settings] {
            for window in [692., 900., 1019.] {
                let orb = orb_place(window, view, false, false, None);
                assert!(!words_open_themselves(orb, false), "{view:?} at {window}");
                assert_eq!((orb_opens(orb, false, true), orb_opens(orb, false, false)), (OrbOpens::Words, OrbOpens::Chat), "{view:?} at {window}");
                // A walk speaks at each of its stops, and the press leads to the chat.
                assert!(words_open_themselves(orb, true));
                assert_eq!(orb_opens(orb, true, true), OrbOpens::Chat);
            }
        }
        // In a wide window too where the orb is in the bar: a terminal that reaches into the corner.
        assert!(!words_open_themselves(orb_place(1440., View::Sessions, false, false, None), false));
        // Over a free corner: as it was.
        let floats = orb_place(1440., View::Today, false, false, None);
        assert!(words_open_themselves(floats, false));
        assert_eq!(orb_opens(floats, false, true), OrbOpens::Chat);
    }

    #[test]
    fn the_first_window_fits_its_screen() {
        let start = |work| start_size((1440., 900.), work, (900., 560.));
        assert_eq!(start(Some((2560., 1400.))), (1440., 900.));
        assert_eq!(start(Some((1366., 728.))), (1366., 728.), "a small laptop, less its task bar");
        assert_eq!(start(Some((1707., 860.))), (1440., 860.));
        assert_eq!(start(Some((800., 500.))), (900., 560.), "never under the smallest window");
        assert_eq!(start(None), (1440., 900.));
    }
}
