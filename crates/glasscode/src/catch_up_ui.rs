//! "Catch me up" (docs/show-me-how-design.md, 6.9): the strip over a session that went on while the
//! person was away. When each session was last on the screen is noted here, once each time that
//! changes ([`Workspace::visit_look`]). What counts as a visit, and what was missed, is settled in
//! the core (`glasscode_core::video::catch_up`); the film it starts is the tab's
//! ([`Workspace::film_catch_up`]).

use std::time::Instant;

use glasscode_core::clock;
use glasscode_core::model::AgentKind;
use glasscode_core::video::catch_up;
use gpui::{AnyElement, AppContext as _, ClickEvent, Context, prelude::*};

use crate::center::Center;
use crate::file_view::FileTabs;
use crate::films_view::{put_away_button, strip_line};
use crate::shell::View;
use crate::video_tab::FilmTabs;
use crate::workspace::Workspace;

/// Whether the session's own tab is in front, and not Show me how or a file. `shown` is when a
/// session was shown last (`TodayUi::navigated_at`).
fn in_sight(session: &str, films: &mut FilmTabs, files: &mut FileTabs, shown: Option<Instant>) -> bool {
    films.front(Some(session), shown).is_none() && files.front(session, shown).is_none()
}

impl Workspace {
    /// Note which session is on the screen now, when it is another than before. The window calls
    /// this for every change of its own, so nothing that shows a session has to think of it.
    pub(crate) fn visit_look(&mut self, cx: &mut Context<Self>) {
        let here = self.window_active && self.view == View::Sessions && self.center == Center::Session;
        let on = self.state.active_session.clone().filter(|id| here && in_sight(id, &mut self.film_tabs, &mut self.gh.files.tabs, self.today.navigated_at));
        if on.as_deref() == self.visits.on() {
            return;
        }
        let back = self.visits.look(on.as_deref(), &mut self.state.last_shown, clock::now_ms());
        let sessions = &self.state.sessions;
        self.visits.keep(&mut self.state.last_shown, |id| sessions.iter().any(|session| session.id == id));
        self.save();
        let Some(back) = back else { return };
        // A film session has nothing to tell but its film, and one on the server is filmed there.
        let tells = |session: &&glasscode_core::model::Session| session.film.is_none() && session.agent != AgentKind::Shell && !self.runs_elsewhere(&session.id);
        let Some(session) = self.state.session(&back.session).filter(tells).cloned() else { return };
        let since_ms = back.since_ms;
        let turns = cx.background_spawn(async move { catch_up::turns_since(&session, since_ms) });
        cx.spawn(async move |this, cx| {
            let turns = turns.await;
            let _ = this.update(cx, |ws, cx| {
                if ws.visits.missed(&back, turns) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The app quits: the session on the screen was seen until now.
    pub(crate) fn visits_end(&mut self) {
        if self.visits.on().is_some() {
            self.visits.look(None, &mut self.state.last_shown, clock::now_ms());
            self.save();
        }
    }

    /// "5 turns since you were last here", with "Catch me up" and ✕. It goes before the strip of a film
    /// that is ready: it is about now, and the film stays on the Films page.
    pub(crate) fn catch_up_strip(&self, session: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missed = self.visits.offer(session)?;
        let (film, away) = (session.to_string(), session.to_string());
        // It makes a film, and plays none: so it has no ▶.
        let make = crate::ui::quiet_button("catch-up-make", Some(crate::icons::FILM), "Catch me up").tooltip(crate::ui::tip("Make a film of what this session did since then."));
        let mark = crate::icons::icon(crate::icons::ACTIVITY, crate::theme::sz(15.), crate::theme::sz(15.), crate::theme::text_soft());
        let strip = strip_line(mark, gpui::div().min_w_0().text_color(crate::theme::text()).child(missed.words()))
            .child(make.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.film_catch_up(&film, window, cx))))
            .child(put_away_button("catch-up-away", "Put it away.").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.visits.put_away(&away);
                cx.notify();
            })));
        Some(strip.into_any_element())
    }
}

#[cfg(debug_assertions)]
impl Workspace {
    /// The strip over the session on screen, as after three days away (`GLASSCODE_DEBUG_OPEN`:
    /// `films:missed` and `video:missed`).
    pub(crate) fn catch_up_hook(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.state.active_session.clone() else { return };
        self.visits.missed(&catch_up::Return { session, since_ms: clock::now_ms().saturating_sub(3 * catch_up::AWAY) }, 5);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Someone who reads a file or looks at a film sees nothing of what the session behind it does.
    #[test]
    fn a_session_behind_another_tab_is_not_seen() {
        let (mut films, mut files) = (FilmTabs::default(), FileTabs::default());
        assert!(in_sight("s-1", &mut films, &mut files, None));
        let (file, _) = files.open(Path::new("/w/shop"), "a.rs");
        files.bring_to_front(file, "s-1");
        assert!(!in_sight("s-1", &mut films, &mut files, None));
        assert!(in_sight("s-1", &mut films, &mut files, Some(Instant::now())), "its own tab was picked since");
        films.bring_to_front(Path::new("/w/shop"), Some("s-1"));
        assert!(!in_sight("s-1", &mut films, &mut files, None));
        assert!(in_sight("s-2", &mut films, &mut files, None), "another session came there");
    }
}
