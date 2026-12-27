//! How the Board's toolbar and the rows of its list fit their width: what is in one row and what in
//! two, when the quick filters are one "Filters" menu, and how many labels of a row fold to "+N" so
//! that its title stays.

// All widths here are logical, as at 100 %.

// ----- the toolbar -------------------------------------------------------------------------------

/// Between two groups of the toolbar, and between two controls of a group.
pub const GROUP_GAP: f32 = 10.;
pub const GAP: f32 = 8.;
/// The page's name; the service with its name, and with its mark alone.
const TITLE: f32 = 48.;
const SERVICE: f32 = 106.;
const SERVICE_MARK: f32 = 50.;
/// The repository or team, and the field that searches, at their narrowest: in a page of a usual
/// width, and in the narrowest there is. Then the widest of both.
const PROJECT_MIN: f32 = 100.;
const PROJECT_LEAST: f32 = 62.;
pub const PROJECT_MOST: f32 = 190.;
const SEARCH_MIN: f32 = 110.;
const SEARCH_LEAST: f32 = 56.;
pub const SEARCH_MOST: f32 = 260.;
/// Board or List, and Sync.
const LAYOUT: f32 = 76.;
const SYNC: f32 = 32.;
/// Whose tickets, in the words of each [`ScopeWords`].
const SCOPE_LONG: f32 = 356.;
const SCOPE_SHORT: f32 = 226.;
const SCOPE_BARE: f32 = 170.;
/// "Filters" with the longest name of a filter in it, its icon alone, and the filters as chips.
const FILTERS: f32 = 176.;
const FILTERS_ICON: f32 = 55.;
const CHIPS: f32 = 650.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeWords {
    /// "Assigned to me", with its icon and its count.
    Long,
    /// "Mine", with its count.
    Short,
    /// "Mine" alone.
    Bare,
}

/// What of the toolbar shows, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolbarFit {
    /// All in one row; else whose tickets and the filters have a second one.
    pub one_row: bool,
    /// The quick filters are chips; else a "Filters" menu.
    pub chips: bool,
    /// The service's name beside its mark.
    pub service_name: bool,
    pub scope: ScopeWords,
    /// The narrowest page: the search is in the second row, and the button of the filters is its
    /// icon there.
    pub search_below: bool,
}

impl ToolbarFit {
    /// The least width of the repository or team, and of the field that searches.
    pub fn least(&self) -> (f32, f32) {
        if self.search_below { (PROJECT_LEAST, SEARCH_LEAST) } else { (PROJECT_MIN, SEARCH_MIN) }
    }

    /// The width its first row needs, and its second one's (none in one row).
    fn needs(&self) -> (f32, f32) {
        let (project, search) = self.least();
        let source = TITLE + GROUP_GAP + if self.service_name { SERVICE } else { SERVICE_MARK } + GAP + project;
        let view = GAP + LAYOUT + GAP + SYNC;
        let scope = match self.scope {
            ScopeWords::Long => SCOPE_LONG,
            ScopeWords::Short => SCOPE_SHORT,
            ScopeWords::Bare => SCOPE_BARE,
        };
        let filters = match (self.chips, self.search_below) {
            (true, _) => CHIPS,
            (false, false) => FILTERS,
            (false, true) => FILTERS_ICON,
        };
        let shows = scope + GROUP_GAP + filters;
        match (self.one_row, self.search_below) {
            (true, _) => (source + GROUP_GAP + shows + GROUP_GAP + search + view, 0.),
            (false, false) => (source + GROUP_GAP + search + view, shows),
            (false, true) => (source + view, shows + GROUP_GAP + search),
        }
    }
}

/// The toolbar in `room`: the most of it that fits. One row where there is room, never more than two.
pub fn toolbar(room: f32) -> ToolbarFit {
    let one = |scope, chips| ToolbarFit { one_row: true, chips, service_name: true, scope, search_below: false };
    let two = |service_name| ToolbarFit { one_row: false, chips: false, service_name, scope: ScopeWords::Short, search_below: false };
    let least = ToolbarFit { one_row: false, chips: false, service_name: false, scope: ScopeWords::Bare, search_below: true };
    [one(ScopeWords::Long, true), one(ScopeWords::Short, true), one(ScopeWords::Long, false), one(ScopeWords::Short, false), two(true), two(false)]
        .into_iter()
        .find(|fit| {
            let (first, second) = fit.needs();
            first <= room && second <= room
        })
        .unwrap_or(least)
}

// ----- a row of the list -------------------------------------------------------------------------

/// Between two things of a row.
pub const ROW_GAP: f32 = 10.;
/// The room beside the list's cards and inside a row, on both sides.
const ROW_TAKES: f32 = 2. * 14. + 2. * 12. + 2.;
/// The marks of a row (the source, the priority, the status), and who it is assigned to.
const MARKS: f32 = 13. + 16. + 13.;
pub const WHO: f32 = 20.;
/// The session that works on it, with its name; there from this much room in a row on.
pub const WORK: f32 = 190.;
const WORK_FROM: f32 = 820.;
/// A title keeps this part of its row, if it is that long.
const TITLE_KEEPS: f32 = 0.55;

/// The width of a row's inside in a centre `centre` wide.
pub fn row_room(centre: f32) -> f32 {
    centre - ROW_TAKES
}

/// The session's name shows in a column of its own; else only the marks of the agents. `any`: a
/// ticket of the list has a session or a worktree (a column with nothing in it is only a gap).
pub fn work_shows(room: f32, any: bool) -> bool {
    any && room >= WORK_FROM
}

/// The width of a ticket's ID in a row, and of a pull request's.
pub fn id_width(room: f32, pull_request: bool) -> f32 {
    match (pull_request, room >= WORK_FROM) {
        (true, true) => 132.,
        (true, false) => 88.,
        _ => 72.,
    }
}

/// The width of a chip that says `text`, with its dot.
pub fn chip_width(text: &str) -> f32 {
    2. * 7. + 7. + 5. + text.chars().count() as f32 * 6.2
}

/// The reader's head is one line. These are its parts: the margins and the gaps, the mark and the
/// ID, the least of the branch that still says which one it is, "Open on GitHub", and the two icon
/// buttons at its end.
const READER_HEAD: [f32; 5] = [24. + 5. * 8., 18. + 72., 90., 140., 2. * 28.];

/// The button that opens a ticket where it is has its words in a reader `width` wide; in a narrower
/// one it is its icon, and the branch keeps its least.
pub fn open_has_words(width: f32) -> bool {
    width >= READER_HEAD.iter().sum::<f32>()
}

/// The width of "+2".
const MORE: f32 = 30.;

/// How many of a row's labels show; the others are in "+N". `labels`: their widths, the ones to keep
/// longest first. `title`: the title's length in letters; `beside`: what else the row must show at
/// its end (its due date, its session or the marks of its agents), each with a gap before it.
pub fn labels_shown(room: f32, id: f32, title: usize, beside: f32, labels: &[f32]) -> usize {
    let title = (title as f32 * 7.2).min(room * TITLE_KEEPS);
    let left = room - MARKS - id - WHO - 5. * ROW_GAP - title - beside;
    let takes = |shown: usize| labels[..shown].iter().map(|label| label + ROW_GAP).sum::<f32>() + if shown < labels.len() { MORE + ROW_GAP } else { 0. };
    (0..=labels.len()).rev().find(|&shown| takes(shown) <= left).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The room of the toolbar at each window size the design names: 1440, 1440 at 130 %, 1100, 900 at
    /// 130 %, 900 (`panels::panels` gives the centre; 56 of it are margins).
    #[test]
    fn the_toolbar_is_one_row_at_1440_and_never_more_than_two() {
        assert_eq!(toolbar(1022.), ToolbarFit { one_row: true, chips: false, service_name: true, scope: ScopeWords::Short, search_below: false });
        for room in [689., 682., 574.] {
            assert_eq!(toolbar(room), ToolbarFit { one_row: false, chips: false, service_name: true, scope: ScopeWords::Short, search_below: false }, "{room}");
        }
        assert_eq!(toolbar(482.), ToolbarFit { one_row: false, chips: false, service_name: false, scope: ScopeWords::Short, search_below: false });
    }

    #[test]
    fn a_wide_page_has_the_filters_as_chips() {
        // 1920 with the sidebar, and a wider one.
        let fit = toolbar(1502.);
        assert!(fit.one_row && fit.chips, "{fit:?}");
        assert_eq!(toolbar(1700.).scope, ScopeWords::Long);
    }

    /// Both rows fit in every page, down to the narrowest centre there is (360).
    #[test]
    fn both_rows_fit_at_every_width() {
        for room in 304..1800 {
            let fit = toolbar(room as f32);
            let (first, second) = fit.needs();
            assert!(first <= room as f32 && second <= room as f32, "{room}: {first} and {second} of {fit:?}");
        }
        assert!(toolbar(304.).search_below);
    }

    const SMALL: f32 = 484.;

    #[test]
    fn a_long_title_folds_the_labels_in_a_narrow_list() {
        let labels = [chip_width("bug"), chip_width("list")];
        assert_eq!(labels_shown(SMALL, 72., 46, 0., &labels), 0, "the title keeps its part of the row");
        assert_eq!(labels_shown(SMALL, 72., 14, 0., &labels), 2, "a short one leaves the room for them");
        let three = [chip_width("design"), chip_width("board"), chip_width("polish")];
        assert_eq!(labels_shown(SMALL, 72., 20, 0., &three), 1, "and the other two are +2");
    }

    #[test]
    fn a_wide_list_shows_the_labels_and_the_session() {
        let room = row_room(1078.);
        assert!(work_shows(room, true) && !work_shows(row_room(738.), true));
        assert!(!work_shows(room, false), "no session anywhere: no empty column");
        let labels = [chip_width("design"), chip_width("board"), chip_width("polish")];
        let beside = chip_width("Due Dec 4") + ROW_GAP + WORK + ROW_GAP;
        assert_eq!(labels_shown(room, 72., 24, beside, &labels), 3);
        assert!(labels_shown(room, 72., 90, beside, &labels) < 3);
    }

    /// The reader is 540 wide, 482 in a window 900 wide, and as narrow as 320 when dragged.
    #[test]
    fn the_readers_link_is_an_icon_only_in_a_narrow_reader() {
        assert!(open_has_words(540.) && open_has_words(482.));
        assert!(!open_has_words(411.) && !open_has_words(320.));
    }

    #[test]
    fn a_row_with_no_label_folds_none() {
        assert_eq!(labels_shown(SMALL, 72., 200, 300., &[]), 0);
    }
}
