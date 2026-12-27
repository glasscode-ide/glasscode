//! The menus and lists that hang from a control: where one goes so that all of it is in the window,
//! what closes it, and that no two are open at a time. Also what Esc closes, in which order: the
//! list in a dialog, the dialog, a menu.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Element, ElementId, GlobalElementId, InspectorElementId,
    LayoutId, MouseDownEvent, Pixels, Point, Position, Size, Style, Window, div, point, prelude::*, px, relative, size,
};

use crate::center::Center;
use crate::dialogs::Modal;
use crate::shell::View;
use crate::theme;
use crate::ui::MenuPlace;
use crate::workspace::{RightTab, Workspace};

/// Between a menu and the window's edge, and between a menu and what it hangs from.
const EDGE: f32 = 8.;
const GAP: f32 = 4.;

/// Where a menu goes, and how high it may be there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hangs {
    pub at: Point<Pixels>,
    pub height: Pixels,
    pub up: bool,
}

/// A menu that wants to be `want` large, for its `trigger`, in `window`: under it, over it when there
/// is no room under it (`place.up`: the other way round), and where neither has the room, on the
/// side that has more, cut to it (it scrolls then). It never covers what it hangs from. Sideways it
/// starts at the trigger's edge and moves as far as it must to stay in the window. What is over
/// `top` is not for it, and neither are the last `foot` pixels of the window (the status bar).
pub fn hangs(trigger: Bounds<Pixels>, want: Size<Pixels>, window: Size<Pixels>, place: MenuPlace, top: Pixels, foot: Pixels) -> Hangs {
    let (edge, gap) = (px(EDGE), px(GAP));
    let under = (window.height - foot - trigger.bottom() - gap).max(px(0.));
    // One in the status bar has its menu over the bar.
    let head = trigger.top().min(window.height - foot + gap);
    let over = (head - gap - top).max(px(0.));
    let fits = |room: Pixels| want.height <= room;
    let up = match (fits(under), fits(over)) {
        (true, true) => place.up,
        (true, false) => false,
        (false, true) => true,
        (false, false) => over > under,
    };
    let height = want.height.min(if up { over } else { under });
    let y = if up { head - gap - height } else { trigger.bottom() + gap };
    // The page can scroll its trigger away.
    let y = y.min(window.height - foot - height).max(top);
    let x = if place.right { trigger.right() - want.width } else { trigger.left() };
    let x = x.min(window.width - edge - want.width).max(edge);
    Hangs { at: point(x, y), height, up }
}

/// The most a menu at a point (a right click) is high: the window, less its edges.
pub fn tallest(window: &Window) -> Pixels {
    window.viewport_size().height - px(2. * EDGE)
}

/// `menu` hanging from the box this is put in (which is `relative`). The menu scrolls
/// ([`crate::ui::menu_box`]), so that it can be cut to the room there is. `wide`: as wide as the box.
pub fn hang(menu: AnyElement, place: MenuPlace, wide: bool) -> Hanging {
    // A box around it has the limit, as the menu can have one of its own.
    let menu = div().flex().flex_col().max_h_full().when(wide, |d| d.w_full()).child(menu).into_any_element();
    Hanging { menu, place, wide, top: px(EDGE), foot: px(EDGE) }
}

pub struct Hanging {
    menu: AnyElement,
    place: MenuPlace,
    wide: bool,
    top: Pixels,
    foot: Pixels,
}

impl Hanging {
    /// For a list in a dialog: it stays off the window's own buttons, as the dialog does.
    pub fn under_the_title(mut self) -> Self {
        self.top = self.top.max(crate::dialog_frame::caption().height + px(GAP));
        self
    }

    /// For a menu of the page: it ends over the status bar.
    pub fn over_the_status_bar(mut self) -> Self {
        self.foot = theme::sz(crate::status_bar::BAR_HEIGHT + crate::shell::INSET) + px(GAP);
        self
    }
}

impl IntoElement for Hanging {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Hanging {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// The box itself: the menu is laid out once the box has its place.
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style { position: Position::Absolute, size: size(relative(1.).into(), relative(1.).into()), ..Style::default() };
        style.inset.left = px(0.).into();
        style.inset.top = px(0.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let width = if self.wide { AvailableSpace::Definite(bounds.size.width) } else { AvailableSpace::MaxContent };
        let within = |height: Pixels| size(width, AvailableSpace::Definite(height));
        let want = self.menu.layout_as_root(within(tallest(window)), window, cx);
        let hangs = hangs(bounds, want, window.viewport_size(), self.place, self.top, self.foot);
        if hangs.height < want.height {
            self.menu.layout_as_root(within(hangs.height), window, cx);
        }
        self.menu.prepaint_at(point(hangs.at.x.round(), hangs.at.y.round()), window, cx);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.menu.paint(window, cx);
    }
}

// ----- which one is open -------------------------------------------------------------------

/// The names of the menus with one button each ([`Workspace::menu_opens`]).
pub const ACCOUNT: &str = "account";
pub const MORE: &str = "more";
pub const FILE_MORE: &str = "file-more";
pub const TABS: &str = "tabs";
pub const USAGE_ACCOUNTS: &str = "usage-accounts";
pub const USAGE_DAYS: &str = "usage-days";
/// What the manager says, at its orb in the status bar.
pub const WORDS: &str = "manager-words";
pub const SETTINGS_SECTIONS: &str = "settings-sections";
pub const SETTINGS_SCOPE: &str = "settings-scope";
pub const SETTINGS_ACCOUNT: &str = "settings-manager-account";

/// The press that closed a menu from outside it, and which one: a click on the button of that very
/// menu starts with this press, and must not open it again.
pub type ShutBy = (String, Point<Pixels>);

/// Whether a click on a menu's button (`name`) opens the menu: not when it is `open` (the click shuts
/// it), and not when the click's own `press` has just shut it.
fn opens(name: &str, open: Option<&str>, shut: Option<&ShutBy>, press: Option<Point<Pixels>>) -> bool {
    open != Some(name) && !shut.is_some_and(|(shut, at)| shut == name && Some(*at) == press)
}

fn press_of(click: &ClickEvent) -> Option<Point<Pixels>> {
    match click {
        ClickEvent::Mouse(click) => Some(click.down.position),
        _ => None,
    }
}

impl Workspace {
    /// The menu that is open, by its name. The lists of the Films page and of a film's tab are their
    /// own (they give the keyboard back as they close).
    fn open_menu(&self) -> Option<String> {
        // One that is no longer on the screen must not take the Esc of a terminal.
        let centre = self.view == View::Sessions;
        let header = centre && self.center == Center::Session;
        if self.menu_open && header {
            return Some(ACCOUNT.into());
        }
        if self.session_more && centre {
            return Some(MORE.into());
        }
        if self.file_more && self.front_file().is_some() {
            return Some(FILE_MORE.into());
        }
        if self.tab_list_open && header {
            return Some(TABS.into());
        }
        if let Some(row) = &self.row_menu {
            return Some(row.name());
        }
        if let Some(path) = self.gh.files.menu.as_ref().filter(|_| self.side_shows(crate::workspace::Side::Right) && self.right_tab == RightTab::Files) {
            return Some(path.clone());
        }
        if let Some(menu) = self.today.menu {
            return Some(menu.name().into());
        }
        if self.manager.words_open && self.words_to_read().is_some() {
            return Some(WORDS.into());
        }
        if self.view == View::Usage && self.usage.menu.is_some() {
            return self.usage.menu.map(String::from);
        }
        if self.view == View::Settings && self.settings.menu.is_some() {
            return self.settings.menu.as_ref().map(ToString::to_string);
        }
        self.tickets.picker.map(String::from)
    }

    /// Close whichever menu is open; whether one was. Whatever opens a menu or a dialog calls it
    /// first, so there is never more than one.
    pub(crate) fn close_menus(&mut self) -> bool {
        let open = self.open_menu().is_some();
        self.menu_open = false;
        self.session_more = false;
        self.file_more = false;
        self.tab_list_open = false;
        self.row_menu = None;
        self.gh.files.menu = None;
        self.today.menu = None;
        self.tickets.picker = None;
        self.usage.menu = None;
        self.settings.menu = None;
        if self.manager.words_open {
            self.words_read();
        }
        open
    }

    /// A press outside the open menu closes it (its `on_mouse_down_out`).
    pub(crate) fn press_beside_menu(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.menu_shut = self.open_menu().map(|name| (name, event.position));
        self.close_menus();
        cx.notify();
    }

    /// A click on the button of the menu `name`: closes what is open, and says whether the menu opens.
    pub(crate) fn menu_opens(&mut self, name: &str, click: &ClickEvent) -> bool {
        let press = press_of(click);
        let opens = opens(name, self.open_menu().as_deref(), self.menu_shut.take().as_ref(), press);
        self.close_menus();
        opens
    }

    /// A click on the control of the list `name` inside a dialog opens or shuts it. One list is open
    /// at a time there too, and Esc closes it before the dialog.
    pub(crate) fn toggle_list(&mut self, name: &'static str, click: &ClickEvent) {
        let press = press_of(click);
        let opens = opens(name, self.dialog.list(), self.menu_shut.take().as_ref(), press);
        self.dialog.set_list(opens.then_some(name));
    }

    /// A press outside the open list of a dialog closes it (its `on_mouse_down_out`).
    pub(crate) fn press_beside_list(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.menu_shut = self.dialog.list().map(|name| (name.to_string(), event.position));
        self.dialog.set_list(None);
        cx.notify();
    }

    /// Esc or a press beside the dialog closes what is open in it first. Whether something was.
    fn close_dialog_list(&mut self) -> bool {
        let asked = matches!(self.modal, Some(Modal::Browser)) && std::mem::take(&mut self.browser.confirm_reset);
        self.dialog.set_list(None) || asked
    }

    /// The person goes to a page while a dialog is open: the page would show behind it, so the
    /// dialog closes first. Also for a control of a dialog that leads to Settings.
    pub(crate) fn leave_modal(&mut self) {
        self.dialog.set_list(None);
        self.new_session_waits = None;
        self.modal = None;
    }

    /// A dialog that has closed takes its keyboard with it: the window has it again, so that its keys
    /// work and a terminal can be typed in.
    pub(crate) fn keyboard_from_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = |keeps: &crate::dialog_frame::Keeps, open: bool| !open && keeps.has_keyboard(window);
        if left(&self.unsaved_dialog, self.gh.files.tabs.ask.is_some()) && self.modal.is_some() {
            window.focus(&self.dialog.focus, cx);
        } else if left(&self.unsaved_dialog, self.gh.files.tabs.ask.is_some()) || left(&self.dialog, self.modal.is_some()) {
            self.keyboard_back(window, cx);
        }
    }

    /// The keyboard goes to the session on the screen, and on another page to the window: what is
    /// not on the screen must not have it, or the keys of the window do nothing.
    pub(crate) fn keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == View::Sessions && self.center == Center::Session {
            self.focus_active(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    /// Show a dialog, from its top and with the keyboard in it, over nothing that is still open.
    pub(crate) fn open_modal(&mut self, modal: Modal, cx: &mut Context<Self>) {
        self.close_menus();
        self.popover = None;
        self.new_session_waits = None;
        self.modal = Some(modal);
        self.dialog.opens();
        cx.notify();
    }

    /// Esc, before the field, the terminal or the page that has the keyboard feels it: closes the
    /// topmost thing that is open. Whether it did; if not, the key goes on its way.
    pub(crate) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Over all else, and no key goes behind it.
        if self.gh.files.tabs.ask.is_some() {
            self.unsaved_escape(window, cx);
            return true;
        }
        // Jump closes itself.
        if self.palette.is_some() {
            return false;
        }
        if let Some(modal) = &self.modal {
            // A CLI's own sign-in in the dialog: Esc is for the CLI.
            if modal.terminal_has_keys(window, cx) {
                return false;
            }
            let stays = modal.busy();
            if !self.close_dialog_list() && !stays {
                self.close_modal(window, cx);
            }
            cx.notify();
            return true;
        }
        let closed = self.close_menus();
        if !closed && self.close_drawer() {
            self.keyboard_back(window, cx);
            cx.notify();
            return true;
        }
        if closed {
            cx.notify();
        }
        closed
    }

    /// A press beside the dialog: as Esc, but a dialog with words in it stays.
    pub(crate) fn press_beside_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // This press has just closed the list that was open: one thing at a time.
        let shut = self.menu_shut.take().is_some_and(|(_, at)| at == window.mouse_position());
        let Some(modal) = &self.modal else { return };
        let closes = modal.closes_beside(self, cx) && !modal.busy();
        if !shut && !self.close_dialog_list() && closes {
            self.close_modal(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    const WINDOW: Size<Pixels> = Size { width: px(900.), height: px(560.) };
    const LEFT: MenuPlace = MenuPlace { right: false, up: false };

    /// The whole menu is in the window, and off its trigger.
    fn check(trigger: Bounds<Pixels>, want: Size<Pixels>, place: MenuPlace) -> Hangs {
        let hangs = hangs(trigger, want, WINDOW, place, px(EDGE), px(EDGE));
        assert!(hangs.at.x >= px(EDGE) && hangs.at.x + want.width <= WINDOW.width - px(EDGE), "{hangs:?}");
        assert!(hangs.at.y >= px(EDGE) && hangs.at.y + hangs.height <= WINDOW.height - px(EDGE), "{hangs:?}");
        assert!(hangs.at.y >= trigger.bottom() || hangs.at.y + hangs.height <= trigger.top(), "it covers its trigger: {hangs:?}");
        hangs
    }

    #[test]
    fn a_menu_hangs_under_its_trigger_where_there_is_room() {
        let menu = check(at(100., 50., 80., 28.), size(px(200.), px(300.)), LEFT);
        assert_eq!(menu, Hangs { at: point(px(100.), px(82.)), height: px(300.), up: false });
        // From its right edge.
        let menu = check(at(500., 50., 80., 28.), size(px(200.), px(300.)), MenuPlace { right: true, up: false });
        assert_eq!(menu.at.x, px(380.));
        // Over it when asked, and when that has the room.
        assert!(check(at(100., 400., 80., 28.), size(px(200.), px(90.)), MenuPlace { right: false, up: true }).up);
        assert!(!check(at(100., 50., 80., 28.), size(px(200.), px(90.)), MenuPlace { right: false, up: true }).up);
    }

    #[test]
    fn a_menu_near_the_foot_of_the_window_opens_over_its_trigger() {
        let menu = check(at(100., 480., 80., 38.), size(px(200.), px(170.)), LEFT);
        assert!(menu.up);
        assert_eq!((menu.at.y, menu.height), (px(306.), px(170.)));
    }

    #[test]
    fn a_menu_stays_in_the_window_when_its_trigger_is_scrolled_away() {
        for top in [-300., 700.] {
            let menu = hangs(at(100., top, 80., 28.), size(px(200.), px(170.)), WINDOW, LEFT, px(EDGE), px(EDGE));
            assert!(menu.at.y >= px(EDGE) && menu.at.y + menu.height <= WINDOW.height - px(EDGE), "{menu:?}");
            assert_eq!(menu.height, px(170.));
        }
    }

    #[test]
    fn a_menu_higher_than_both_sides_is_cut_to_the_larger_one() {
        let menu = check(at(100., 200., 80., 38.), size(px(200.), px(900.)), LEFT);
        assert_eq!((menu.up, menu.height), (false, px(310.)));
        let menu = check(at(100., 320., 80., 38.), size(px(200.), px(900.)), LEFT);
        assert_eq!((menu.up, menu.height, menu.at.y), (true, px(308.), px(8.)));
        // In a dialog it ends under the title bar.
        let list = hangs(at(100., 320., 80., 38.), size(px(200.), px(900.)), WINDOW, LEFT, px(54.), px(EDGE));
        assert_eq!((list.up, list.height, list.at.y), (true, px(262.), px(54.)));
    }

    /// A menu of the page (Today's start box, which is near the foot of a small window).
    #[test]
    fn a_menu_of_the_page_ends_over_the_status_bar() {
        let foot = px(36.);
        for top in [40., 220., 300., 420.] {
            for height in [120., 300., 900.] {
                let menu = hangs(at(100., top, 80., 28.), size(px(260.), px(height)), WINDOW, LEFT, px(EDGE), foot);
                assert!(menu.at.y + menu.height <= WINDOW.height - foot, "{menu:?} at {top}");
            }
        }
        // What had its room only with the bar's own opens over its trigger.
        let trigger = at(100., 360., 80., 28.);
        let want = size(px(200.), px(150.));
        assert!(!hangs(trigger, want, WINDOW, LEFT, px(EDGE), px(EDGE)).up);
        assert!(hangs(trigger, want, WINDOW, LEFT, px(EDGE), foot).up);
    }

    /// What hangs from the manager's orb, which is in the status bar itself, at its right end.
    #[test]
    fn what_hangs_from_the_status_bar_is_over_it() {
        let foot = px(38.);
        for height in [90., 240., 900.] {
            let orb = at(846., 528., 40., 22.);
            let words = hangs(orb, size(px(280.), px(height)), WINDOW, MenuPlace { right: true, up: true }, px(EDGE), foot);
            assert!(words.up && words.at.y >= px(EDGE) && words.at.y + words.height <= WINDOW.height - foot, "{words:?}");
            assert_eq!(words.at.x + px(280.), px(886.), "it ends where the orb does");
        }
    }

    #[test]
    fn a_menu_past_an_edge_moves_in() {
        assert_eq!(check(at(860., 50., 30., 28.), size(px(200.), px(100.)), LEFT).at.x, px(692.));
        assert_eq!(check(at(20., 50., 30., 28.), size(px(200.), px(100.)), MenuPlace { right: true, up: false }).at.x, px(8.));
        // Wider than the window: from its left edge.
        assert_eq!(hangs(at(20., 50., 30., 28.), size(px(2000.), px(100.)), WINDOW, LEFT, px(EDGE), px(EDGE)).at.x, px(8.));
    }

    #[test]
    fn a_click_on_the_button_of_an_open_menu_shuts_it() {
        let (press, elsewhere) = (point(px(10.), px(10.)), point(px(90.), px(10.)));
        assert!(opens(MORE, None, None, Some(press)));
        assert!(!opens(MORE, Some(MORE), None, None), "with the keyboard: it is open");
        // The press of the click has closed it, as it was outside the menu.
        let shut = (MORE.to_string(), press);
        assert!(!opens(MORE, None, Some(&shut), Some(press)));
        assert!(opens(MORE, None, Some(&shut), Some(elsewhere)), "that was another press");
        assert!(opens(ACCOUNT, None, Some(&shut), Some(press)), "that was another menu");
    }
}
