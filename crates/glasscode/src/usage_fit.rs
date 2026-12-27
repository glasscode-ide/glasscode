//! How the Usage page fits its width: what its head shows, and when the table of the tokens is wider
//! than its card and scrolls sideways in it.

use crate::heads;
use crate::ui;

// All widths here are logical, as at 100 %.

/// The page's column at its widest, and the room beside it.
pub const MAX_WIDTH: f32 = 1200.;
pub const MARGIN: f32 = 20.;
/// The padding of a card at each side.
pub const CARD_PAD: f32 = 16.;

/// Which accounts and how many days, as segments, and each as the button of a menu ("All accounts",
/// "30 days").
const SEGMENTS: f32 = 250. + heads::HEAD_GAP + 218.;
const MENUS: f32 = 108. + heads::HEAD_GAP + 80.;
/// "Updated 59 min ago".
const UPDATED: f32 = 130.;

/// What the head of the page shows. It is one row at any width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeadFit {
    /// The accounts and the days are menus; else segments.
    pub menus: bool,
    /// When the numbers were read, in words; else the refresh button's tip alone says it.
    pub updated: bool,
}

impl HeadFit {
    /// The width of the head's controls, with the gaps between them.
    pub fn controls(&self) -> f32 {
        let updated = if self.updated { UPDATED + heads::HEAD_GAP } else { 0. };
        updated + if self.menus { MENUS } else { SEGMENTS } + heads::HEAD_GAP + ui::COMPACT
    }
}

/// The width inside the cards' margins in a `centre` this wide.
pub fn column(centre: f32) -> f32 {
    centre.min(MAX_WIDTH) - 2. * MARGIN
}

/// The head in a `centre` this wide, and the room its controls leave for its name and the line about
/// the page ([`heads::line_shows`]).
pub fn head(centre: f32) -> (HeadFit, f32) {
    let room = column(centre) - 2. * heads::BAR_PAD;
    let fit = |menus, updated| HeadFit { menus, updated };
    let fit = [fit(false, true), fit(false, false), fit(true, true)]
        .into_iter()
        .find(|fit| heads::title_width("Usage") + heads::HEAD_GAP + fit.controls() <= room)
        .unwrap_or(fit(true, false));
    (fit, room - fit.controls() - heads::HEAD_GAP)
}

/// The columns of the table: the day, an account at its narrowest, and the total.
pub const DAY: f32 = 70.;
pub const ACCOUNT_MIN: f32 = 112.;
pub const TOTAL: f32 = 80.;

/// The least width of the table with this many `accounts`. In a narrower card it scrolls sideways.
pub fn table(accounts: usize) -> f32 {
    DAY + accounts as f32 * ACCOUNT_MIN + TOTAL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_head_is_one_row_at_every_width() {
        let mut last = head(1400.).0;
        assert_eq!(last, HeadFit { menus: false, updated: true });
        // A page is never narrower than `panels::centre_min` (360 at 130 %).
        for centre in (360..=1400).rev() {
            let (fit, free) = head(centre as f32);
            assert!(free >= heads::title_width("Usage"), "{centre}: {fit:?} leaves {free}");
            // What went does not come back in a narrower page, but for the time, which the menus make
            // room for again.
            assert!(fit.menus >= last.menus, "{centre}");
            last = fit;
        }
        assert_eq!(last, HeadFit { menus: true, updated: false });
    }

    #[test]
    fn the_page_at_the_smallest_window_has_the_menus() {
        // 900 px with the sidebar at its narrowest, and 130 % in it with none.
        for centre in [556., 630.] {
            assert!(head(centre).0.menus, "{centre}");
        }
    }

    #[test]
    fn the_table_scrolls_only_in_a_card_it_does_not_fit() {
        let card = |centre: f32| column(centre) - 2. * CARD_PAD;
        assert!(table(5) > card(556.));
        assert!(table(2) <= card(556.));
        assert!(table(5) <= card(1000.));
    }
}
