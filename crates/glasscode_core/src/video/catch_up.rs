//! "Catch me up" (docs/show-me-how-design.md, 6.9): what the person has not seen of a session. The
//! app says which session is on the screen each time that changes, and this keeps when each was last
//! there (`State::last_shown`). Someone who comes back after a day or more to a session that went on
//! without them is offered a film of what they missed.
//!
//! - **Only what the person does counts.** A session is on the screen while it is at the front of the
//!   window and the window is the one in use. A tick of the app, a session that is made ready in the
//!   background and a window behind another program's are no visit.
//! - **The moment before a visit is kept while the offer stands.** Coming back writes a new moment
//!   over it, and the film needs the old one, also when the person looked away and came again.
//!
//! [`turns_since`] reads the journal's files: call it from a background task.

use std::collections::{BTreeMap, HashMap};

use super::digest;
use crate::clock;
use crate::journal::{Event, kinds};
use crate::model::Session;
use crate::turns;

/// How long a person must have been away for a session to offer a film of what they missed.
pub const AWAY: u64 = 24 * 60 * 60 * 1000;

/// What a session did while the person was away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Missed {
    /// When they last saw it, in milliseconds since 1970.
    pub since_ms: u64,
    /// The turns it finished since.
    pub turns: usize,
}

impl Missed {
    /// "5 turns since you were last here".
    pub fn words(self) -> String {
        format!("{} {} since you were last here", self.turns, if self.turns == 1 { "turn" } else { "turns" })
    }
}

/// A session the person came back to after [`AWAY`]: whoever hears it counts its turns, and says so
/// with [`Visits::missed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Return {
    pub session: String,
    pub since_ms: u64,
}

/// Which session is on the screen, and what the person missed of those they came back to.
#[derive(Debug, Default)]
pub struct Visits {
    on: Option<String>,
    /// When the one on the screen was last there before this visit.
    before: Option<u64>,
    /// What was missed, by session, until it is caught up with or a later visit finds something else.
    missed: HashMap<String, Missed>,
    /// Those whose offer the person put away. The moment is still known.
    put_away: Vec<String>,
}

impl Visits {
    /// The session that is on the screen, as it was last said.
    pub fn on(&self) -> Option<&str> {
        self.on.as_deref()
    }

    /// `on` is on the screen now. A session that comes there or leaves is written into `last_shown`;
    /// one that is there still is not. The answer is a session the person was long away from.
    pub fn look(&mut self, on: Option<&str>, last_shown: &mut BTreeMap<String, u64>, now_ms: u64) -> Option<Return> {
        if self.on.as_deref() == on {
            return None;
        }
        if let Some(left) = self.on.take() {
            last_shown.insert(left, now_ms);
        }
        let on = on?.to_string();
        self.before = last_shown.insert(on.clone(), now_ms);
        self.on = Some(on.clone());
        let since_ms = self.before.filter(|before| now_ms.saturating_sub(*before) >= AWAY)?;
        // What was offered at the last visit is old now.
        self.forget(&on);
        Some(Return { session: on, since_ms })
    }

    /// The session finished so many `turns` since: with none there is nothing to offer.
    pub fn missed(&mut self, back: &Return, turns: usize) -> bool {
        if turns > 0 {
            self.missed.insert(back.session.clone(), Missed { since_ms: back.since_ms, turns });
        }
        turns > 0
    }

    /// What the person missed of the session, also once they put the offer away.
    pub fn missed_of(&self, session: &str) -> Option<Missed> {
        self.missed.get(session).copied()
    }

    /// What to offer over the session.
    pub fn offer(&self, session: &str) -> Option<Missed> {
        self.missed_of(session).filter(|_| !self.put_away.iter().any(|id| id == session))
    }

    /// The person put the offer away, or took it.
    pub fn put_away(&mut self, session: &str) {
        if self.missed.contains_key(session) && !self.put_away.iter().any(|id| id == session) {
            self.put_away.push(session.to_string());
        }
    }

    /// When the person last saw the session: before what they missed, else before this visit.
    /// `--since last-seen` starts there. None when that was never noted.
    pub fn last_seen(&self, session: &str, last_shown: &BTreeMap<String, u64>) -> Option<u64> {
        if let Some(missed) = self.missed.get(session) {
            return Some(missed.since_ms);
        }
        if self.on.as_deref() == Some(session) { self.before } else { last_shown.get(session).copied() }
    }

    fn forget(&mut self, session: &str) {
        self.missed.remove(session);
        self.put_away.retain(|id| id != session);
    }

    /// Only the sessions that are `there` are still known.
    pub fn keep(&mut self, last_shown: &mut BTreeMap<String, u64>, there: impl Fn(&str) -> bool) {
        last_shown.retain(|id, _| there(id));
        self.missed.retain(|id, _| there(id));
        self.put_away.retain(|id| there(id));
    }
}

/// How many turns the session finished after `since_ms`.
pub fn turns_since(session: &Session, since_ms: u64) -> usize {
    finished(&digest::events_of(session), since_ms)
}

/// One that an agent's prompt began counts too: the person has not seen it either.
fn finished(events: &[Event], since_ms: u64) -> usize {
    events.iter().filter(|event| event.kind == kinds::TURN_ENDED).filter_map(turns::report_of).filter(|report| report.ended_ms > since_ms).count()
}

/// The moment that "last-seen" and other words for one name: `2h`, `3d`, milliseconds since 1970.
/// `last_seen` is asked only for that word.
pub fn moment(word: &str, last_seen: impl FnOnce() -> Option<u64>) -> Result<u64, String> {
    if word.trim().eq_ignore_ascii_case(LAST_SEEN) {
        return last_seen().ok_or_else(|| "Glasscode has not noted yet when you last looked at that session. Say how long ago instead, such as --since 2h or --since 3d.".into());
    }
    crate::ops::core_reads::since_ms(word, clock::now_ms()).ok_or_else(|| format!("--since takes a time such as 2h, 3d or {LAST_SEEN} (not {word})."))
}

pub const LAST_SEEN: &str = "last-seen";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Source;
    use crate::turns::{Closed, Gathered, OpenTurn, TurnEnd};

    const DAY: u64 = AWAY;

    #[test]
    fn a_session_is_noted_when_it_comes_to_the_screen_and_when_it_leaves() {
        let (mut visits, mut last) = (Visits::default(), BTreeMap::new());
        assert_eq!(visits.look(Some("a"), &mut last, 1_000), None);
        assert_eq!(last, BTreeMap::from([("a".to_string(), 1_000)]));
        // The app's ticks ask again and again: nothing is written while it stays.
        for tick in 2..50 {
            assert_eq!(visits.look(Some("a"), &mut last, tick * 1_000), None);
        }
        assert_eq!(last["a"], 1_000);
        // Another one, then no session at all: Today, or another program's window.
        visits.look(Some("b"), &mut last, 60_000);
        assert_eq!((last["a"], last["b"]), (60_000, 60_000));
        visits.look(None, &mut last, 90_000);
        visits.look(None, &mut last, 95_000);
        assert_eq!((last["a"], last["b"]), (60_000, 90_000));
    }

    #[test]
    fn a_return_after_a_day_is_offered_a_film_when_turns_were_finished() {
        let (mut visits, mut last) = (Visits::default(), BTreeMap::from([("a".to_string(), 5_000), ("b".to_string(), DAY)]));
        assert_eq!(visits.look(Some("b"), &mut last, DAY + 5_000), None, "they were here a moment ago");
        let back = visits.look(Some("a"), &mut last, DAY + 5_000).unwrap();
        assert_eq!(back, Return { session: "a".into(), since_ms: 5_000 });
        assert!(!visits.missed(&back, 0) && visits.offer("a").is_none(), "it did nothing meanwhile");
        assert!(visits.missed(&back, 5));
        assert_eq!(visits.offer("a").map(Missed::words).as_deref(), Some("5 turns since you were last here"));
        assert_eq!(Missed { since_ms: 0, turns: 1 }.words(), "1 turn since you were last here");
        // They look at another program and come again: it is still offered, from the same moment.
        visits.look(None, &mut last, DAY + 60_000);
        assert_eq!(visits.look(Some("a"), &mut last, DAY + 90_000), None);
        assert_eq!(visits.offer("a"), Some(Missed { since_ms: 5_000, turns: 5 }));
        visits.put_away("a");
        assert!(visits.offer("a").is_none() && visits.missed_of("a").is_some());
        assert_eq!(visits.last_seen("a", &last), Some(5_000), "the command still knows the moment");
        // A later return finds what is new then, and an old offer does not outlive it.
        visits.look(None, &mut last, 2 * DAY);
        let back = visits.look(Some("a"), &mut last, 4 * DAY).unwrap();
        assert!(back.since_ms == 2 * DAY && visits.offer("a").is_none());
        visits.missed(&back, 1);
        assert!(visits.offer("a").is_some(), "what was put away was the earlier one");
        // Its session is closed.
        visits.keep(&mut last, |id| id == "b");
        assert!(visits.offer("a").is_none() && last.keys().eq(["b"]));
    }

    #[test]
    fn the_last_look_is_the_one_before_this_visit() {
        let (mut visits, mut last) = (Visits::default(), BTreeMap::from([("a".to_string(), 7_000), ("b".to_string(), 8_000)]));
        visits.look(Some("a"), &mut last, 20_000);
        assert_eq!((visits.last_seen("a", &last), visits.last_seen("b", &last), visits.last_seen("c", &last)), (Some(7_000), Some(8_000), None));
        visits.look(Some("c"), &mut last, 30_000);
        assert_eq!(visits.last_seen("c", &last), None, "this is the first time");
        let never = moment("last-seen", || visits.last_seen("c", &last)).unwrap_err();
        assert!(never.contains("--since 2h"), "{never}");
        assert_eq!(moment(" Last-Seen ", || Some(7)), Ok(7));
        assert_eq!(moment("1766700000000", || panic!("not asked for")), Ok(1_766_700_000_000));
        assert_eq!(moment("soon", || None).unwrap_err(), "--since takes a time such as 2h, 3d or last-seen (not soon).");
    }

    #[test]
    fn only_turns_that_ended_since_count() {
        let ended = |at: u64| {
            let closed = Closed { turn: OpenTurn { id: format!("t{at}"), started_ms: at - 10, ..OpenTurn::default() }, end: TurnEnd::Completed, ended_ms: at, reply: None, background: Vec::new() };
            turns::ended_event(None, &turns::report("s", &closed, &Gathered::default()))
        };
        let events = [Event::new(kinds::TURN_STARTED, Source::App, "a turn"), ended(1_000), ended(2_000), ended(3_000)];
        assert_eq!((finished(&events, 0), finished(&events, 2_000), finished(&events, 3_000)), (3, 1, 0));
    }
}
