//! The two heads the pages share, so that each page names itself and its parts in one way. A page's
//! head is one row: its name at the left, one quiet line about it while there is room, and its
//! controls at the right. A card's head (a column's, a list's, a group's) is a quiet label in
//! sentence case, never in capitals, with how many it holds beside it.

use gpui::{AnyElement, Div, FontWeight, Hsla, SharedString, div, prelude::*};

use crate::backdrop;
use crate::icons;
use crate::theme;

/// The gap between the things of a page's head.
pub const HEAD_GAP: f32 = 10.;
/// The padding of a [`page_bar`] at each side.
pub const BAR_PAD: f32 = 14.;

/// The width of `title` in a page's head, as at 100 %.
pub fn title_width(title: &str) -> f32 {
    title.chars().count() as f32 * 8.4
}

/// Whether a page's head has room for the whole line about the page: a line cut short tells less than
/// none. `free`: the head's width inside its padding, less what its controls take with the gaps
/// between them, as at 100 %.
pub fn line_shows(free: f32, title: &str, line: &str) -> bool {
    free - title_width(title) - HEAD_GAP >= line.chars().count() as f32 * 6.3
}

/// The head of a page. Its controls are its next children. `line` is what it says about the page and
/// the `free` room of [`line_shows`]; it goes when that is too little for it. With no line the room
/// between is the caller's.
pub fn page_head(mark: Option<AnyElement>, title: impl Into<SharedString>, line: Option<(SharedString, f32)>) -> Div {
    let title = title.into();
    let line = line.map(|(line, free)| (line_shows(free, &title, &line), line));
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(theme::sz(HEAD_GAP))
        .children(mark)
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(theme::sz(15.))
                .line_height(theme::sz(22.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(title),
        )
        .children(line.map(|(shows, line)| div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::sz(12.5)).text_color(theme::card_soft_text()).when(shows, |d| d.child(line))))
}

/// The bar a page's head lies on, over the backdrop: one glass row, as the Board's. A second row (what
/// did not fit) is its next child.
pub fn page_bar(head: Div) -> Div {
    backdrop::glass(theme::sz(12.))
        .flex()
        .flex_none()
        .flex_col()
        .min_w_0()
        .gap(theme::sz(10.))
        .px(theme::sz(BAR_PAD))
        .py(theme::sz(12.))
        .when(theme::is_light(), |d| d.shadow_md())
        .child(head.min_h(theme::sz(32.)))
}

/// The label of a card or of a group: 12, semibold, quiet. In sentence case.
pub fn label(words: impl Into<SharedString>) -> Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(theme::sz(12.)).line_height(theme::sz(18.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::card_soft_text()).child(words.into())
}

/// The head of a card or of a group: its mark, its [`label`], and how many it holds. A control of
/// the card comes after it (`.child(div().flex_1())` first, to have it at the right end).
pub fn card_head(mark: Option<AnyElement>, words: impl Into<SharedString>, count: Option<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(theme::sz(8.))
        .children(mark)
        .child(label(words))
        .children(count.map(|count| div().flex_none().text_size(theme::sz(12.)).line_height(theme::sz(18.)).text_color(theme::card_soft_text()).child(count)))
}

/// An icon as the mark of a [`card_head`].
pub fn mark(glyph: &'static [u8], color: Hsla) -> AnyElement {
    icons::icon(glyph, theme::sz(14.), theme::sz(14.), color).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_about_a_page_shows_whole_or_not_at_all() {
        let line = "Yours that are open";
        let least = title_width("Pull requests") + HEAD_GAP + line.len() as f32 * 6.3 + 0.1;
        assert!(line_shows(least, "Pull requests", line));
        assert!(!line_shows(least - 1., "Pull requests", line));
        assert!(line_shows(least - 1., "Usage", line), "a shorter name leaves more");
        assert!(!line_shows(0., "Usage", line));
    }
}
