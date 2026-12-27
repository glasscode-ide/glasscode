//! The rows over what the centre shows: the tab strip, and the header of a session or of a file.
//! Each is one row at any width. What it has no room for goes in this order: words that something
//! else says too, then the buttons, into one "…" menu, then the start of the path.

use gpui::{App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, ShapedLine, SharedString, Style, TextAlign, Window, div, point, prelude::*, px, relative, size};

use crate::theme;
use crate::ui;

// All widths here are logical, as at 100 %.

/// The room around the column of a session or a file, over the backdrop; less in a narrow centre.
pub fn margin(centre: f32) -> f32 {
    if centre >= ROOMY { 12. } else { 8. }
}

/// From this width of the centre on there is room for more than what is needed.
const ROOMY: f32 = 460.;

/// The centre is wide enough for hints beside the controls.
pub fn roomy(centre: f32) -> bool {
    centre >= ROOMY
}

/// The width of the column, and so of its header.
pub fn column(centre: f32) -> f32 {
    centre - 2. * margin(centre)
}

// ----- the tab strip -----------------------------------------------------------------------------

/// The narrowest a tab gets: the one in front, and the others (the mark, the start of the name, and
/// the state's dot or the ×).
pub const TAB_FRONT: f32 = 120.;
pub const TAB_MIN: f32 = 96.;
pub const TAB_GAP: f32 = 4.;
/// The widest a tab gets.
pub const TAB_MOST: f32 = 220.;
/// The padding of the strip; a button of it with the gap before it; the Chat and Terminal control
/// with its gap.
const STRIP: f32 = 2. * 8.;
const STRIP_BUTTON: f32 = 28. + 8.;
const STRIP_CONTROL: f32 = 130. + 8.;

/// The room for the tabs in a centre `centre` wide, beside "+", the Chat and Terminal control
/// (`control`) and the button that lists all tabs (`list`).
pub fn tab_room(centre: f32, control: bool, list: bool) -> f32 {
    centre - STRIP - STRIP_BUTTON - if control { STRIP_CONTROL } else { 0. } - if list { STRIP_BUTTON } else { 0. }
}

/// The tabs do not all fit at their narrowest: the strip scrolls, and a button at its end lists them.
pub fn tabs_overflow(centre: f32, tabs: usize, control: bool) -> bool {
    let others = tabs.saturating_sub(1) as f32;
    TAB_FRONT + others * (TAB_MIN + TAB_GAP) > tab_room(centre, control, false)
}

/// The widest the tab in front gets: all the room that the others leave at their narrowest, so that
/// it is the last to lose the end of its name. It is this wide only if its name is.
pub fn front_most(centre: f32, tabs: usize, control: bool) -> f32 {
    let room = if tabs_overflow(centre, tabs, control) {
        tab_room(centre, control, true)
    } else {
        tab_room(centre, control, false) - tabs.saturating_sub(1) as f32 * (TAB_MIN + TAB_GAP)
    };
    room.clamp(TAB_FRONT, TAB_MOST)
}

// ----- the header --------------------------------------------------------------------------------

/// Under this width the header's buttons are lines of its "…" menu.
const FOLD_BELOW: f32 = 540.;
/// Under this width a file's header has its smallest controls.
const TIGHT_BELOW: f32 = 440.;
/// A path is shown whole up to this before anything else gives way for it.
const PATH: f32 = 260.;
/// The least of a path beside the buttons: with less they fold in a wider header too.
const PATH_MIN: f32 = 150.;

/// The width of `text` at 12.5 px, and in the code font.
fn words(text: &str) -> f32 {
    text.chars().count() as f32 * 6.9
}

fn code(text: &str) -> f32 {
    text.chars().count() as f32 * 7.6
}

/// What a session's header has to show.
#[derive(Clone, Copy, Debug, Default)]
pub struct SessionHead<'a> {
    pub place: &'a str,
    /// The account's name, and its name with its plan.
    pub account: Option<(&'a str, &'a str)>,
    pub state: Option<&'a str>,
    /// How many messages wait for the session.
    pub waits: Option<&'a str>,
    /// The ticket, and its status.
    pub ticket: Option<(&'a str, &'a str)>,
    pub review: bool,
    pub browser: bool,
}

/// What of it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionFit {
    /// Browser and Hand off are in the "…" menu.
    pub folded: bool,
    /// Else they are buttons, with their words or with their icons only.
    pub words: bool,
    pub plan: bool,
    /// The state in words; the dot of the tab right above the header has it too.
    pub state: bool,
    pub waits: bool,
    pub ticket_status: bool,
}

impl SessionFit {
    /// The room of what shows, with the gaps, and with the path whole up to `PATH`.
    fn needs(&self, head: &SessionHead) -> f32 {
        const GAP: f32 = 10.;
        let button = |label: &str| if self.words { 15. + 6. + 16. + words(label) } else { 26. };
        let mut parts = vec![24. + code(head.place).min(PATH), 26.];
        if !self.folded {
            parts.push(button("Hand off…"));
            parts.extend(head.browser.then(|| button("Browser")));
        }
        parts.extend(head.account.map(|(name, plan)| (words(if self.plan { plan } else { name }) + 27.).min(self.account())));
        parts.extend(head.state.filter(|_| self.state).map(|state| 13. + words(state)));
        parts.extend(head.waits.filter(|_| self.waits).map(words));
        parts.extend(head.ticket.map(|(id, status)| 18. + words(id) + if self.ticket_status { 6. + words(status) } else { 0. }));
        parts.extend(head.review.then_some(54.));
        2. * 14. + parts.iter().sum::<f32>() + (parts.len() - 1) as f32 * GAP
    }

    /// The widest the account's name shows.
    pub fn account(&self) -> f32 {
        if self.folded { 120. } else { 220. }
    }
}

/// What of `head` shows in a header `width` wide.
pub fn session_fit(width: f32, head: &SessionHead) -> SessionFit {
    let folded = width < FOLD_BELOW;
    let mut fit = SessionFit { folded, words: !folded, plan: !folded, state: true, waits: true, ticket_status: true };
    let gives: [fn(&mut SessionFit); 5] = [|f| f.plan = false, |f| f.words = false, |f| f.ticket_status = false, |f| f.waits = false, |f| f.state = false];
    for give in gives {
        if fit.needs(head) <= width {
            break;
        }
        give(&mut fit);
    }
    fit
}

/// What of a file's header shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFit {
    /// Open in, Copy path and Mention in session are in the "…" menu.
    pub folded: bool,
    /// The smallest controls: git's status as a letter, no icon before the path, tighter switches.
    pub tight: bool,
}

/// What of a file's header shows at `width`: beside its `path` there are its two switches, or in Edit
/// one of them and Save, git's `status`, and the buttons (`open`: the words of the first).
pub fn file_fit(width: f32, path: &str, status: Option<&str>, open: &str) -> FileFit {
    let button = |label: &str| 18. + words(label) + 6.;
    let buttons = 20. + button(open) + button("Copy path") + button("Mention in session");
    let switches = 118. + 8. + 92. + 8.;
    let status = status.map_or(0., |status| words(status) + 20.);
    let path = 23. + code(path).min(PATH_MIN);
    FileFit { folded: width < FOLD_BELOW || 2. * 12. + path + switches + status + buttons > width, tight: width < TIGHT_BELOW }
}

// ----- a path in one line ------------------------------------------------------------------------

/// `path` as long as it fits: whole, else its start gives way at a "/" ("…/feat/cache"), or at a "\\"
/// in a path as Windows writes it, and in the narrowest place the start of its last part too.
fn shortened(path: &str, mut fits: impl FnMut(&str) -> bool) -> String {
    if fits(path) {
        return path.to_string();
    }
    let cut = if path.contains('\\') { "\\" } else { "/" };
    let parts: Vec<&str> = path.split(cut).map(str::trim).filter(|part| !part.is_empty()).collect();
    for from in 1..parts.len() {
        let form = format!("…{cut}{}", parts[from..].join(cut));
        if fits(&form) {
            return form;
        }
    }
    let last = parts.last().copied().unwrap_or(path);
    last.char_indices().skip(1).map(|(at, _)| format!("…{}", &last[at..])).find(|form| fits(form)).unwrap_or_else(|| "…".to_string())
}

/// A path (of a file, or a project and its branch) in one line of the code font that takes the room
/// there is, with its start cut where it is too long. The tip has all of it.
pub fn path(id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    path_in(id, text, 12.5, theme::text())
}

/// [`path`] of another `size` and colour.
pub fn path_in(id: impl Into<ElementId>, text: impl Into<SharedString>, size: f32, color: Hsla) -> impl IntoElement {
    let text: SharedString = text.into();
    div()
        .id(id)
        .flex_shrink(1.)
        .min_w_0()
        .overflow_hidden()
        .font_family(theme::MONO_FONT)
        .text_size(theme::sz(size))
        .line_height(theme::sz(18.))
        .text_color(color)
        .tooltip(ui::tip(text.clone()))
        .child(PathLine(text))
}

struct PathLine(SharedString);

/// `text` as the element around it writes text.
fn shape(text: &str, window: &mut Window) -> ShapedLine {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    window.text_system().shape_line(SharedString::from(text.to_string()), font_size, &[style.to_run(text.len())], None)
}

impl IntoElement for PathLine {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for PathLine {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style { max_size: size(relative(1.).into(), gpui::Length::Auto), flex_shrink: 1., ..Style::default() };
        // A pixel more, so that rounding does not cut a path that fits.
        style.size = size((shape(&self.0, window).width().ceil() + px(1.)).into(), window.line_height().into());
        style.min_size.width = px(0.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let line = shortened(&self.0, |form| shape(form, window).width() <= bounds.size.width);
        let _ = shape(&line, window).paint(point(bounds.left(), bounds.top()), window.line_height(), TextAlign::Left, None, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{Panels, Wants, centre_min, panels};

    /// The centre in a window `window` px wide on the screen at `scale`, with both panels as they
    /// are at first.
    fn centre(window: f32, scale: f32) -> f32 {
        let wants = |width: f32, min: f32| Some(Wants { open: true, width, min });
        let Panels { centre, .. } = panels(window / scale, scale, wants(300., 220.), wants(420., 300.), None);
        centre
    }

    #[test]
    fn the_tabs_overflow_when_they_are_at_their_narrowest() {
        // 1440 px: four tabs beside "+" and the Chat and Terminal control.
        let wide = centre(1440., 1.);
        assert!(!tabs_overflow(wide, 1, true) && !tabs_overflow(wide, 4, true) && tabs_overflow(wide, 5, true));
        assert!(!tabs_overflow(wide, 5, false), "a file in front: no such control, more room");
        // The narrowest centre: the strip scrolls from the second tab on.
        for scale in [1., 1.15, 1.3] {
            let least = centre_min(scale);
            assert!(!tabs_overflow(least, 1, true), "one tab fits at {scale}");
            assert!(tabs_overflow(least, 3, true));
            assert!(tab_room(least, true, true) >= TAB_FRONT, "the tab in front has its width beside all that is at the strip's end, at {scale}");
        }
    }

    #[test]
    fn the_tab_in_front_takes_what_the_others_leave() {
        // Beside one tab at its narrowest, with the gap, it fills the strip and no more.
        let centre = STRIP + STRIP_BUTTON + STRIP_CONTROL + 130. + TAB_GAP + TAB_MIN;
        assert_eq!(front_most(centre, 2, true), 130.);
        assert_eq!(front_most(centre + 300., 2, true), TAB_MOST);
        // In a strip that scrolls it has the whole of it, up to its widest, and never under its least.
        assert!(tabs_overflow(centre, 9, true));
        assert_eq!(front_most(centre, 9, true), tab_room(centre, true, true));
        assert_eq!(front_most(0., 9, true), TAB_FRONT);
    }

    const HEAD: SessionHead = SessionHead { place: "shop / feat/cache", account: Some(("Work", "Work · Max 20x")), state: Some("needs your input"), waits: None, ticket: None, review: false, browser: false };

    #[test]
    fn a_sessions_actions_fold_under_540() {
        assert!(session_fit(539., &HEAD).folded && !session_fit(540., &HEAD).folded);
        // 1440 px: all of it, with the words of its buttons.
        let wide = session_fit(column(centre(1440., 1.)), &HEAD);
        assert_eq!(wide, SessionFit { folded: false, words: true, plan: true, state: true, waits: true, ticket_status: true });
        // The narrowest centre has the path whole, the account and the "…" menu.
        let least = column(centre_min(1.3));
        let fit = session_fit(least, &HEAD);
        assert!(fit.folded && !fit.state && !fit.plan);
        assert!(fit.needs(&HEAD) <= least, "{} in {least}", fit.needs(&HEAD));
    }

    /// The words that something else says too go before a button loses its own.
    #[test]
    fn a_sessions_header_gives_way_in_order() {
        let head = SessionHead { ticket: Some(("SHOP-12", "In progress")), waits: Some("2 messages wait"), browser: true, ..HEAD };
        let mut last = SessionFit { folded: false, words: true, plan: true, state: true, waits: true, ticket_status: true };
        assert_eq!(session_fit(1200., &head), last);
        for width in (FOLD_BELOW as usize..1200).rev() {
            let fit = session_fit(width as f32, &head);
            // One thing after the other, and none comes back in a narrower header.
            let order = |f: &SessionFit| [f.plan, f.words, f.ticket_status, f.waits, f.state];
            let (now, was) = (order(&fit), order(&last));
            assert!(now.iter().zip(was).all(|(now, was)| !*now || was), "{width}: {fit:?} after {last:?}");
            assert!(now.windows(2).all(|pair| !pair[0] || pair[1]), "{width}: {fit:?}");
            last = fit;
        }
    }

    #[test]
    fn a_files_actions_fold_when_its_path_has_no_room() {
        let fit = |width: f32| file_fit(width, "src/cache.py", Some("Modified"), "Open in VS Code");
        assert_eq!(fit(900.), FileFit { folded: false, tight: false });
        assert_eq!(fit(539.), FileFit { folded: true, tight: false });
        assert!(fit(600.).folded, "over 540 too, or nothing would be left for the path");
        assert_eq!(fit(column(centre_min(1.3))), FileFit { folded: true, tight: true });
    }

    #[test]
    fn a_path_is_cut_from_its_start() {
        let within = |path: &str, most: usize| shortened(path, |form| form.chars().count() <= most);
        assert_eq!(within("shop / feat/cache", 17), "shop / feat/cache");
        assert_eq!(within("shop / feat/cache", 16), "…/feat/cache");
        assert_eq!(within("shop / feat/cache", 11), "…/cache");
        assert_eq!(within("shop / feat/cache", 5), "…ache", "the end of a name tells it from others");
        assert_eq!(within("src/api/handlers/orders.rs", 20), "…/handlers/orders.rs");
        assert_eq!(within("README.md", 4), "….md");
        assert_eq!(within(r"~\work\shop\worktrees", 17), r"…\shop\worktrees");
        assert_eq!(within(r"~\work\shop\worktrees", 11), r"…\worktrees");
        assert_eq!(within("naïve/größe.txt", 6), "…e.txt", "letters of more than one byte");
        assert_eq!(within("x", 0), "…");
    }
}
